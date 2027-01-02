//! What a device needs to talk to its calendar providers (Google, Outlook):
//! stored keys and logins, the configured backend (mock or real), and the full
//! sync run. Shared by the CLI and the app.
//!
//! Per device and account (meta keys `login.*.<account>`): the login's e-mail
//! address, which of its calendars stands for the account (`login.calendar`,
//! `"primary"` = the default one, empty = none chosen yet) and its name. The
//! refresh token sits in `.kaboome/dev-token-<account>`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use jiff::{SignedDuration, Timestamp};
use kaboome_core::accounts::Provider;
use kaboome_core::crypto::{AwsLc, IvSequence, MasterKeys};
use kaboome_core::google::{ApiError, Cal, CalendarApi, CalendarChoice, MockGoogle, Page, RemoteEvent, Router};
use kaboome_core::keystore::{DevFileKeystore, Keystore};
use kaboome_core::model::Account;
use kaboome_core::schedule::Plan;
use kaboome_core::sync::{Report, Syncer};
use kaboome_core::vault::{Change, Vault};
use zeroize::Zeroizing;

use crate::msoauth::MsClient;
use crate::outlook::OutlookCalendar;
use crate::{Client, GoogleCalendar, Session};
use kaboome_core::t;

pub type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

// TODO(M4): OS keystore (Keychain with user presence, StrongBox) instead of files.
pub fn keystore(v: &Vault) -> DevFileKeystore {
    DevFileKeystore(v.state_dir().join("dev-keys"))
}

pub fn token_path(v: &Vault, a: Account) -> PathBuf {
    v.token_path(a)
}

/// The Outlook adapter's own bookkeeping (id map, see `outlook.rs`).
fn outlook_state_path(v: &Vault, a: Account) -> PathBuf {
    v.state_dir().join(format!("outlook-{a}.state"))
}

pub fn read_secret(path: &Path) -> Res<Zeroizing<String>> {
    Ok(Zeroizing::new(std::fs::read_to_string(path)?.trim().to_owned()))
}

pub fn write_secret(path: &Path, secret: &str) -> Res<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(path)?;
    f.write_all(secret.as_bytes())?;
    f.sync_all()?;
    Ok(())
}

/// The Google client built into an app (`client_secret_….json` content), used when
/// the folder names no client file of its own.
static BUILTIN_CLIENT: OnceLock<&'static str> = OnceLock::new();
/// The Microsoft app registration built into an app (`{"client_id": …}`).
static BUILTIN_OUTLOOK: OnceLock<&'static str> = OnceLock::new();
/// Further folders to look for client files in (set by the app: e.g. the
/// folder it is installed in), after the Kaboome folder itself.
static CLIENT_DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();

pub fn set_builtin_client(json: &'static str) {
    let _ = BUILTIN_CLIENT.set(json);
}

pub fn set_builtin_outlook_client(json: &'static str) {
    if !json.trim().is_empty() {
        let _ = BUILTIN_OUTLOOK.set(json);
    }
}

pub fn set_client_dirs(dirs: Vec<PathBuf>) {
    let _ = CLIENT_DIRS.set(dirs);
}

/// File names of a Google client file (as downloaded from the Cloud Console).
const GOOGLE_PREFIXES: &[&str] = &["client_secret", "google_client"];
/// File names of a Microsoft app registration file.
const OUTLOOK_PREFIXES: &[&str] = &["outlook_client"];

/// Where client files are looked for, in this order: `.kaboome/` (where the
/// app puts an imported file), the Kaboome folder, then the app's folders.
pub fn client_dirs(v: &Vault) -> Vec<PathBuf> {
    let state = v.state_dir();
    let mut dirs = vec![state.clone()];
    dirs.extend(state.parent().map(Path::to_path_buf));
    for d in CLIENT_DIRS.get().into_iter().flatten() {
        if !dirs.contains(d) {
            dirs.push(d.clone());
        }
    }
    dirs
}

/// The first `<prefix>….json` in the client folders (sorted by name, so the
/// choice does not depend on the file system).
fn find_client_file(v: &Vault, prefixes: &[&str]) -> Option<PathBuf> {
    client_dirs(v).into_iter().find_map(|dir| {
        let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                        let n = n.to_ascii_lowercase();
                        n.ends_with(".json") && prefixes.iter().any(|pre| n.starts_with(pre))
                    })
            })
            .collect();
        found.sort();
        found.into_iter().next()
    })
}

fn dirs_list(v: &Vault) -> String {
    client_dirs(v).iter().skip(1).map(|d| d.display().to_string()).collect::<Vec<_>>().join(" | ")
}

/// Marks a folder that uses the built-in client.
pub const BUILTIN: &str = "oauth:builtin";

/// The Google OAuth client: the file from `kb google setup`, else a
/// `client_secret_….json` in the client folders, else the built-in one, else
/// `$KABOOME_GOOGLE_CLIENT`.
pub fn client(v: &Vault) -> Res<Client> {
    let cfg = v.meta("google")?.map(String::from_utf8).transpose()?;
    match cfg.as_deref() {
        Some(c) if c.starts_with("mock:") => Err(t!("device.mockNoLogin").into()),
        Some(c) if c != BUILTIN => {
            let path = c.strip_prefix("oauth:").ok_or_else(|| t!("device.unknownConfig", cfg = format!("{c:?}")))?;
            Ok(Client::load(Path::new(path))?)
        }
        _ => {
            if let Some(path) = find_client_file(v, GOOGLE_PREFIXES) {
                return Ok(Client::load(&path)?);
            }
            match (BUILTIN_CLIENT.get(), std::env::var_os("KABOOME_GOOGLE_CLIENT")) {
                (Some(json), _) if !json.trim().is_empty() => Ok(Client::from_json(json)?),
                // The CLI has no client built in; it can be pointed at the same file.
                (_, Some(path)) => Ok(Client::load(Path::new(&path))?),
                _ => Err(t!("device.noClient", dirs = dirs_list(v)).into()),
            }
        }
    }
}

/// The Microsoft app registration: an `outlook_client….json` in the client
/// folders, else the built-in one, else `$KABOOME_OUTLOOK_CLIENT` (a JSON file
/// `{"client_id": …, "tenant": …}` or just the client ID).
pub fn outlook_client(v: &Vault) -> Res<MsClient> {
    if v.meta("google")?.is_some_and(|c| c.starts_with(b"mock:")) {
        return Err(t!("device.mockNoLogin").into());
    }
    if let Some(path) = find_client_file(v, OUTLOOK_PREFIXES) {
        return Ok(MsClient::from_json(&std::fs::read_to_string(path)?)?);
    }
    if let Some(json) = BUILTIN_OUTLOOK.get() {
        return Ok(MsClient::from_json(json)?);
    }
    let Some(cfg) = std::env::var_os("KABOOME_OUTLOOK_CLIENT") else {
        return Err(t!("device.noOutlookClient", dirs = dirs_list(v)).into());
    };
    let cfg = cfg.to_string_lossy().into_owned();
    let path = Path::new(&cfg);
    if path.is_file() {
        return Ok(MsClient::from_json(&std::fs::read_to_string(path)?)?);
    }
    Ok(MsClient::from_json(&serde_json::json!({ "client_id": cfg.trim() }).to_string())?)
}

/// Whether sign-in with this provider has a client to use.
pub fn has_client(v: &Vault, p: Provider) -> bool {
    match p {
        Provider::Google => client(v).is_ok(),
        Provider::Outlook => outlook_client(v).is_ok(),
    }
}

/// Takes a client file the user picked in the app: checks it and keeps a copy
/// in `.kaboome/`, where `client` and `outlook_client` find it first.
pub fn import_client(v: &Vault, p: Provider, json: &str) -> Res<()> {
    let name = match p {
        Provider::Google => {
            Client::from_json(json)?;
            "client_secret_imported.json"
        }
        Provider::Outlook => {
            MsClient::from_json(json)?;
            "outlook_client_imported.json"
        }
    };
    std::fs::create_dir_all(v.state_dir())?;
    write_secret(&v.state_dir().join(name), json)
}

/// A new folder with a new key. Returns the recovery code, to be shown once.
pub fn create(dir: &Path) -> Res<(Vault, Zeroizing<String>)> {
    let keys = MasterKeys::generate(&AwsLc)?;
    let v = Vault::init(dir)?;
    v.set_meta("google", BUILTIN.as_bytes())?;
    keystore(&v).store(&AwsLc, &keys)?;
    let code = keys.recovery_code(&AwsLc);
    Ok((v, code))
}

/// A new folder for another device, with the key from an existing one. `code`: the
/// recovery code, or the content of the QR code (see `pairing`).
pub fn join(dir: &Path, code: &str) -> Res<Vault> {
    join_with(dir, code, BUILTIN_CLIENT.get().copied())
}

/// `builtin`: the Google client built into this app, if any.
pub(crate) fn join_with(dir: &Path, code: &str, builtin: Option<&str>) -> Res<Vault> {
    // Check the code first, so a typo does not leave a half-initialized folder.
    let pairing = crate::pairing::parse(code)?;
    let keys = MasterKeys::from_recovery_code(&AwsLc, &pairing.code)?;
    let v = Vault::init(dir)?;
    v.set_meta("google", BUILTIN.as_bytes())?;
    keystore(&v).store(&AwsLc, &keys)?;
    // The client this app has anyway is not stored: the copy would hide the one of
    // every later update.
    let id = |json: &str| Client::from_json(json).ok().map(|c| c.client_id);
    let known = builtin.and_then(id);
    if let Some(json) = pairing.client.filter(|json| known.is_none() || id(json) != known) {
        // The device is set up already. If this fails, signing in asks for the file.
        let _ = import_client(&v, Provider::Google, &json);
    }
    Ok(v)
}

/// The recovery code of this device's key, e.g. to set up another device.
pub fn recovery_code(v: &Vault) -> Res<Zeroizing<String>> {
    Ok(keystore(v).load(&AwsLc)?.recovery_code(&AwsLc))
}

fn meta_str(v: &Vault, key: &str) -> Res<Option<String>> {
    Ok(v.meta(key)?.map(String::from_utf8).transpose()?)
}

fn key(what: &str, a: Account) -> String {
    format!("login.{what}.{a}")
}

/// Which provider backs the account (from the synced account list).
pub fn provider(v: &Vault, a: Account) -> Res<Provider> {
    Ok(v.account_list()?.get(a).map(|i| i.provider).unwrap_or_default())
}

/// The e-mail address of the account's login on this device, if signed in.
pub fn email(v: &Vault, a: Account) -> Res<Option<String>> {
    if !token_path(v, a).exists() {
        return Ok(None);
    }
    meta_str(v, &key("email", a))
}

/// The provider's calendar behind a Kaboome calendar: `None` = the default one,
/// `Some("")` = none chosen yet.
pub fn calendar(v: &Vault, account: Account) -> Res<Option<String>> {
    Ok(meta_str(v, &key("calendar", account))?.filter(|c| c != "primary"))
}

/// Display name of that calendar.
pub fn calendar_name(v: &Vault, account: Account) -> Res<Option<String>> {
    meta_str(v, &key("calendar_name", account))
}

/// (provider, login, calendar) — what must differ between two Kaboome calendars.
fn binding(v: &Vault, account: Account) -> Res<Option<(Provider, String, String)>> {
    let Some(email) = email(v, account)? else { return Ok(None) };
    let cal = calendar(v, account)?.unwrap_or_else(|| email.clone());
    Ok(Some((provider(v, account)?, email, cal)))
}

/// Another account of this device already bound to the same calendar.
fn taken_by(v: &Vault, account: Account, wanted: &(Provider, String, String)) -> Res<Option<Account>> {
    for other in v.accounts()?.into_iter().map(|i| i.id).filter(|o| *o != account) {
        if binding(v, other)?.as_ref() == Some(wanted) {
            return Ok(Some(other));
        }
    }
    Ok(None)
}

fn set_binding(v: &Vault, account: Account, calendar: &str, name: &str) -> Res<()> {
    v.set_meta(&key("calendar", account), calendar.as_bytes())?;
    v.set_meta(&key("calendar_name", account), name.as_bytes())?;
    Ok(())
}

/// The client to sign an account in with, for its provider.
pub enum LoginClient {
    Google(Client),
    Outlook(MsClient),
}

pub fn login_client(v: &Vault, account: Account) -> Res<LoginClient> {
    if v.account_list()?.get(account).is_none() {
        return Err(t!("app.unknownAccount").into());
    }
    Ok(match provider(v, account)? {
        Provider::Google => LoginClient::Google(client(v)?),
        Provider::Outlook => LoginClient::Outlook(outlook_client(v)?),
    })
}

/// The consent page in the browser; returns the refresh token and which of the
/// optional scopes in `extra` were granted. Needs no folder, so the app can keep
/// it unlocked meanwhile.
pub fn browser_login(
    c: &LoginClient,
    hint: Option<&str>,
    extra: &[String],
    open: &dyn Fn(&str) -> bool,
) -> Res<crate::oauth::Grant> {
    let agent = crate::http::agent();
    Ok(match c {
        LoginClient::Google(c) => crate::oauth::login(&agent, c, &AwsLc, hint, extra, open)?,
        LoginClient::Outlook(c) => {
            crate::msoauth::login(&crate::http::agent_microsoft(), c, &AwsLc, hint, extra, open)?
        }
    })
}

/// The optional scopes that let Kaboome suggest people from the provider's
/// address book (see `people`): Google contacts, Microsoft people.
pub fn contact_scopes(p: Provider) -> Vec<String> {
    match p {
        Provider::Google => crate::oauth::CONTACT_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
        Provider::Outlook => vec![crate::msoauth::PEOPLE_SCOPE.to_owned()],
    }
}

/// The optional scopes granted to this device's login of `account`. A new
/// sign-in asks for them again, so they survive it.
pub fn login_extras(v: &Vault, account: Account) -> Res<Vec<String>> {
    Ok(meta_str(v, &key("extra", account))?.unwrap_or_default().split_whitespace().map(str::to_owned).collect())
}

/// Whether the user turned on suggestions from this account's address book
/// (and the provider granted it).
pub fn contacts_enabled(v: &Vault, account: Account) -> Res<bool> {
    let have = login_extras(v, account)?;
    Ok(token_path(v, account).exists() && contact_scopes(provider(v, account)?).iter().all(|s| have.contains(s)))
}

/// What to ask for when turning address book suggestions on: what the login has
/// plus the contact scopes.
pub fn extras_with_contacts(v: &Vault, account: Account) -> Res<Vec<String>> {
    let mut extra = login_extras(v, account)?;
    for s in contact_scopes(provider(v, account)?) {
        if !extra.contains(&s) {
            extra.push(s);
        }
    }
    Ok(extra)
}

/// Turns address book suggestions off: forgets the cached entries and stops
/// fetching. The provider keeps the permission until the user removes it in the
/// account's security settings (docs/GOOGLE_SETUP.md, OUTLOOK_SETUP.md).
pub fn disable_contacts(v: &mut Vault, account: Account) -> Res<()> {
    let scopes = contact_scopes(provider(v, account)?);
    let rest: Vec<String> = login_extras(v, account)?.into_iter().filter(|s| !scopes.contains(s)).collect();
    v.set_meta(&key("extra", account), rest.join(" ").as_bytes())?;
    v.save_contacts(account, &[])?;
    Ok(())
}

/// What to ask for when the user lets Kaboome look up when guests are free: what the login
/// has plus the scope for it. Outlook needs none beyond the calendar's.
pub fn extras_with_free_busy(v: &Vault, account: Account) -> Res<Vec<String>> {
    let mut extra = login_extras(v, account)?;
    if matches!(provider(v, account)?, Provider::Google) && !extra.iter().any(|s| s == crate::oauth::FREEBUSY_SCOPE) {
        extra.push(crate::oauth::FREEBUSY_SCOPE.to_owned());
    }
    Ok(extra)
}

/// Somebody else signed in for the account: what was chosen for the login before is not for
/// this one, neither its calendar nor asking its provider when guests are free.
fn other_login(v: &Vault, account: Account) -> Res<()> {
    set_binding(v, account, "primary", "")?;
    Ok(v.ask_when_guests_are_free(account, false)?)
}

/// Notes what a sign-in was granted.
fn set_login_extras(v: &Vault, account: Account, extra: &[String]) -> Res<()> {
    v.set_meta(&key("extra", account), extra.join(" ").as_bytes())?;
    // Not granted, or no longer: asking when guests are free would only be refused.
    if extras_with_free_busy(v, account)? != extra {
        v.ask_when_guests_are_free(account, false)?;
    }
    Ok(())
}

/// Turns looking up when guests are free on. `false`: the permission for it is missing.
pub fn enable_free_busy(v: &Vault, account: Account) -> Res<bool> {
    let granted = extras_with_free_busy(v, account)? == login_extras(v, account)?;
    v.ask_when_guests_are_free(account, granted)?;
    Ok(granted)
}

/// Whether guests' free times are looked up: the user wants it, and the permission is there.
pub fn free_busy_enabled(v: &Vault, account: Account) -> Res<bool> {
    Ok(v.asks_when_guests_are_free(account)?
        && token_path(v, account).exists()
        && extras_with_free_busy(v, account)? == login_extras(v, account)?)
}

/// How often the address books are fetched again.
const CONTACTS_EVERY: jiff::SignedDuration = jiff::SignedDuration::from_hours(24);

/// Fetches the address books of the accounts that have it turned on, if the last
/// time is long enough ago (`force`: now). Returns what failed, per account.
pub fn refresh_contacts(v: &mut Vault, now: Timestamp, force: bool) -> Res<Vec<String>> {
    if v.meta("google")?.is_some_and(|c| c.starts_with(b"mock:")) {
        return Ok(Vec::new());
    }
    let last = meta_str(v, "contacts.fetched")?.and_then(|t| t.parse::<Timestamp>().ok());
    if !force && last.is_some_and(|t| now.duration_since(t) < CONTACTS_EVERY) {
        return Ok(Vec::new());
    }
    let mut problems = Vec::new();
    for account in v.accounts()?.into_iter().map(|i| i.id) {
        if !contacts_enabled(v, account)? {
            continue;
        }
        let Some(mut api) = account_api(v, account)? else { continue };
        match api.contacts(account) {
            Ok(list) => v.save_contacts(account, &list)?,
            Err(e) => problems.push(t!("device.contactsFailed", account = v.account_label(account), error = e)),
        }
    }
    v.set_meta("contacts.fetched", now.to_string().as_bytes())?;
    Ok(problems)
}

/// The e-mail addresses of this device's logins: the user's, or a partner's whose
/// calendar is connected here.
pub fn own_addresses(v: &Vault) -> Res<Vec<String>> {
    let mut out = Vec::new();
    for account in v.accounts()?.into_iter().map(|i| i.id) {
        if let Some(e) = email(v, account)?.and_then(|e| kaboome_core::people::normalize_email(&e)) {
            out.push(e);
        }
    }
    Ok(out)
}

/// After the browser login: checks the account, stores the login and, for the
/// private account, finds or creates the data calendar. Returns the e-mail address.
///
/// Two Kaboome calendars may use the same login (e.g. two calendars of one
/// account); they are still separate calendars. If another one already uses this
/// login's default calendar, this one starts without a calendar and the user picks one.
pub fn finish_login(v: &Vault, client: LoginClient, account: Account, grant: crate::oauth::Grant) -> Res<String> {
    let crate::oauth::Grant { token, extra } = grant;
    let path = token_path(v, account);
    let (email, data) = match client {
        LoginClient::Google(c) => {
            let mut g = GoogleCalendar::new(c, account, Some(Session::new(token.clone())), v.tz().clone());
            let email = g.whoami()?;
            let data = if account.is_private() { Some(g.ensure_data_calendar()?) } else { None };
            (email, data)
        }
        LoginClient::Outlook(c) => {
            // A fresh adapter state: ids from an earlier login may belong to another mailbox.
            let _ = std::fs::remove_file(outlook_state_path(v, account));
            // Stored first: Microsoft rotates refresh tokens, the adapter writes the new one there.
            write_secret(&path, &token)?;
            let mut o = OutlookCalendar::new(
                c,
                account,
                token.clone(),
                path.clone(),
                None,
                None,
                outlook_state_path(v, account),
                v.tz().clone(),
            );
            let checked = o.whoami().and_then(|e| {
                let data = if account.is_private() { Some(o.ensure_data_calendar()?) } else { None };
                Ok((e, data))
            });
            if checked.is_err() {
                let _ = std::fs::remove_file(&path);
            }
            checked?
        }
    };
    if let Some(id) = data {
        v.set_meta("login.data_calendar", id.as_bytes())?;
    }
    let previous = meta_str(v, &key("email", account))?;
    if matches!(provider(v, account)?, Provider::Google) {
        write_secret(&path, &token)?;
    }
    v.set_meta(&key("email", account), email.as_bytes())?;
    set_login_extras(v, account, &extra)?;
    let _ = std::fs::remove_file(crate::oauth::expired_marker(&path));
    if previous.as_deref() != Some(email.as_str()) {
        other_login(v, account)?;
    }
    if let Some(mine) = binding(v, account)?
        && taken_by(v, account, &mine)?.is_some()
    {
        set_binding(v, account, "", "")?;
    }
    Ok(email)
}

/// The provider for one account on this device, if signed in.
pub(crate) fn account_api(v: &Vault, account: Account) -> Res<Option<Box<dyn CalendarApi>>> {
    let Ok(token) = read_secret(&token_path(v, account)) else { return Ok(None) };
    let chosen = calendar(v, account)?;
    let data = if account.is_private() { meta_str(v, "login.data_calendar")? } else { None };
    Ok(Some(match provider(v, account)? {
        Provider::Google => {
            let mut g = GoogleCalendar::new(client(v)?, account, Some(Session::new(token)), v.tz().clone());
            g.set_token_path(token_path(v, account));
            if let Some(c) = chosen {
                g.bind(c);
            }
            if let Some(d) = data {
                g.set_data_calendar(d);
            }
            Box::new(g)
        }
        Provider::Outlook => Box::new(OutlookCalendar::new(
            outlook_client(v)?,
            account,
            token,
            token_path(v, account),
            chosen,
            data,
            outlook_state_path(v, account),
            v.tz().clone(),
        )),
    }))
}

/// Signed in, but the provider rejected the stored login (expired or revoked):
/// a new sign-in is due. Signing in again keeps the calendar and its entries.
pub fn login_expired(v: &Vault, account: Account) -> bool {
    crate::oauth::expired_marker(&token_path(v, account)).exists()
}

/// Calendars of the account to choose from.
pub fn calendars(v: &Vault, account: Account) -> Res<Vec<CalendarChoice>> {
    if v.meta("google")?.is_some_and(|c| c.starts_with(b"mock:")) {
        return Ok(Vec::new());
    }
    let mut api =
        account_api(v, account)?.ok_or_else(|| t!("google.notSignedIn", account = v.account_label(account)))?;
    Ok(api.calendars(account)?)
}

/// Uses another calendar for `account`. Kaboome's entries in the previous one are
/// removed first; its events disappear here and those of the new one come in on
/// the next sync. If the provider refuses access to the previous one, the answer
/// says why entries are left there.
pub fn set_calendar(v: &mut Vault, account: Account, choice: &CalendarChoice) -> Res<Option<String>> {
    let id = if choice.primary { "primary" } else { choice.id.as_str() };
    let email = meta_str(v, &key("email", account))?.unwrap_or_default();
    let resolved = if choice.primary { email.clone() } else { choice.id.clone() };
    if let Some(other) = taken_by(v, account, &(provider(v, account)?, email, resolved))? {
        return Err(t!("device.calendarTaken", account = v.account_label(other)).into());
    }
    let mut left = None;
    if calendar(v, account)?.as_deref() != Some("") {
        left = forget(v, account, true, false)?;
    }
    set_binding(v, account, id, &choice.name)?;
    Ok(left)
}

/// Signs `account` out on this device. Kaboome's "Blocked" entries in its calendar
/// are removed if the provider is reachable (plaintext copies and native events
/// stay); if not, that is reported and the login is forgotten anyway. The provider
/// keeps the grant itself until the user revokes it in the account settings.
pub fn logout(v: &mut Vault, account: Account) -> Res<Option<String>> {
    let warning = match forget(v, account, true, true) {
        Ok(left) => left,
        Err(e) => {
            forget(v, account, false, true)?;
            Some(e.to_string())
        }
    };
    match std::fs::remove_file(token_path(v, account)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let _ = std::fs::remove_file(outlook_state_path(v, account));
    let _ = std::fs::remove_file(crate::oauth::expired_marker(&token_path(v, account)));
    // The address book belongs to the login.
    v.save_contacts(account, &[])?;
    Ok(warning)
}

/// Adds a Kaboome calendar (not signed in yet). Returns its id.
pub fn add_account(v: &Vault, name: &str, provider: Provider) -> Res<Account> {
    Ok(v.add_account(name, provider)?)
}

/// Changes the provider of an account. Only while it is not signed in here.
pub fn set_provider(v: &Vault, account: Account, provider: Provider) -> Res<()> {
    if token_path(v, account).exists() {
        return Err(t!("vault.accountStillSignedIn").into());
    }
    Ok(v.update_account(account, None, Some(provider))?)
}

/// What the user should know after `remove_account`.
#[derive(Debug, Default, serde::Serialize)]
pub struct Removed {
    /// The provider could not be reached for the clean-up (like `logout`).
    pub warning: Option<String>,
    /// Invitations sent from that calendar are no longer Kaboome's to change.
    pub notice: Option<String>,
}

/// Removes a Kaboome calendar: signs it out (removing Kaboome's entries there and
/// the mirrors of its events), forgets its events here, and moves Kaboome's own
/// items in it to the private calendar.
pub fn remove_account(v: &mut Vault, account: Account) -> Res<Removed> {
    if account.is_private() {
        return Err(t!("vault.privateRequired").into());
    }
    if !v.own_review()?.is_empty() {
        return Err(t!("device.pendingReview").into());
    }
    // Remove the blockers too, not just as on sign-out: nothing will replace them.
    let warning = if token_path(v, account).exists() {
        let w = forget(v, account, true, false).unwrap_or_else(|e| Some(e.to_string()));
        logout(v, account)?;
        w
    } else {
        forget(v, account, false, true)?;
        None
    };
    for what in ["email", "calendar", "calendar_name", "extra"] {
        v.set_meta(&key(what, account), b"")?;
    }
    v.save_contacts(account, &[])?;
    v.ask_when_guests_are_free(account, false)?;
    let name = v.account_label(account);
    let notice = match v.remove_account(account)? {
        0 => None,
        n => Some(t!("vault.invitationsKept", n = n, account = name)),
    };
    Ok(Removed { warning, notice })
}

fn forget(v: &mut Vault, account: Account, remote: bool, keep_plain: bool) -> Res<Option<String>> {
    let keys = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    let mut api: Box<dyn CalendarApi> = match backend_with(v, Some(account)) {
        Ok(api) => api,
        Err(_) if !remote => Box::new(Offline),
        Err(e) => return Err(e),
    };
    let mut s = Syncer { vault: v, api: api.as_mut(), provider: &AwsLc, keys: &keys, ivs: &ivs };
    let left = s.leave_calendar(account, remote, keep_plain)?;
    Ok(left.then(|| t!("device.calendarRefuses")))
}

/// For cleaning up local state only: reaches nothing.
struct Offline;

impl CalendarApi for Offline {
    fn connected(&self, _: Account) -> bool {
        false
    }
    fn list(&mut self, _: Cal, _: Option<&str>) -> Result<Page, ApiError> {
        Err(offline())
    }
    fn get(&mut self, _: Cal, _: &str) -> Result<RemoteEvent, ApiError> {
        Err(offline())
    }
    fn insert(&mut self, _: Cal, _: &RemoteEvent) -> Result<RemoteEvent, ApiError> {
        Err(offline())
    }
    fn update(&mut self, _: Cal, _: &RemoteEvent, _: &str) -> Result<RemoteEvent, ApiError> {
        Err(offline())
    }
    fn delete(&mut self, _: Cal, _: &str, _: &str) -> Result<(), ApiError> {
        Err(offline())
    }
}

fn offline() -> ApiError {
    ApiError::Other("offline".into())
}

pub fn mock(v: &Vault) -> Res<MockGoogle> {
    let cfg = String::from_utf8(v.meta("google")?.ok_or_else(|| t!("device.noGoogle"))?)?;
    let path = cfg.strip_prefix("mock:").ok_or_else(|| t!("device.noMock", cfg = format!("{cfg:?}")))?;
    Ok(MockGoogle::open(Path::new(path))?)
}

/// Whether a sync can run at all: the mock, or the private account signed in
/// (it holds the data calendar). Before that, `backend` fails.
pub fn ready(v: &Vault) -> bool {
    if v.meta("google").ok().flatten().is_some_and(|c| c.starts_with(b"mock:")) {
        return true;
    }
    token_path(v, Account::PRIVATE).exists() && v.meta("login.data_calendar").ok().flatten().is_some()
}

/// The configured providers: the mock, or one real provider per signed-in
/// account. Accounts without a login are skipped (`connected` returns false).
/// The private account must be signed in: it holds the data calendar.
pub fn backend(v: &Vault) -> Res<Box<dyn CalendarApi>> {
    backend_with(v, None)
}

/// Like `backend`, also reaching `extra` (an account being removed, which is no
/// longer in the list but still has entries to clean up).
fn backend_with(v: &Vault, extra: Option<Account>) -> Res<Box<dyn CalendarApi>> {
    if v.meta("google")?.is_some_and(|c| c.starts_with(b"mock:")) {
        return Ok(Box::new(mock(v)?));
    }
    if !token_path(v, Account::PRIVATE).exists() {
        return Err(t!("device.privatNotSignedIn").into());
    }
    if v.meta("login.data_calendar")?.is_none() {
        return Err(t!("device.noDataCalendar").into());
    }
    let mut router = Router::default();
    for id in v.accounts()?.into_iter().map(|i| i.id).chain(extra) {
        if let Some(api) = account_api(v, id)? {
            router.accounts.insert(id, api);
            if let Some(binding) = v.calendar_binding(id)? {
                router.bindings.insert(id, binding);
            }
        }
    }
    Ok(Box::new(router))
}

/// Syncs with what waits in the review left alone, in both directions, until the user
/// decides. On a computer only authenticated mail proposals and what guests of a group
/// event suggest may wait: other changes come from the data folder, where anything can have happened. A phone has no such
/// folder; there it is what the assistant proposed.
pub fn sync(v: &mut Vault, now: Timestamp) -> Res<(Report, Plan)> {
    sync_past(v, now, cfg!(target_os = "android"))
}

/// See `Syncer::push_taken_back`.
fn push_taken_back(v: &mut Vault, now: Timestamp, report: &mut Report) -> Res<()> {
    let keys = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    let mut api = backend(v)?;
    Ok(Syncer { vault: v, api: api.as_mut(), provider: &AwsLc, keys: &keys, ivs: &ivs }.push_taken_back(now, report)?)
}

/// `proposals`: every readable change may wait. A broken file always ends the sync.
fn sync_past(v: &mut Vault, now: Timestamp, proposals: bool) -> Res<(Report, Plan)> {
    let began = std::time::Instant::now();
    let mut report = Report::default();
    {
        // An invitation from a mail is a file and what authenticates it: both or none.
        let gate = v.exclusive();
        let mut held_up = false;
        for change in v.review()? {
            let readable = !matches!(change, Change::Invalid { .. });
            // A guest's suggestion holds nothing up, its event keeps syncing (see `suggest`).
            if v.suggestion_of(&change)?.is_some() {
                continue;
            }
            if !readable {
                return Err(t!("device.pendingReview").into());
            }
            held_up |= !proposals && !crate::mail::widget::is_proposal(v, &change)?;
            report.protected.insert(change.key().to_owned());
        }
        drop(gate);
        if held_up {
            // What the user hid does not wait for that. If it fails, the next sync tries it
            // again; the review comes first either way.
            let _ = push_taken_back(v, now, &mut report);
            return Err(t!("device.pendingReview").into());
        }
    }
    v.reload_settings()?;
    // Event details (attendees, video link …) came with schema 2, invitations
    // (declined ones left out) with schema 3, iCalendar identities with schema 4, guests'
    // suggestions with schema 5, events others wrote into this calendar with schema 6, which
    // invitations the user accepted with schema 7: list everything once more.
    if v.meta("sync.schema")?.as_deref() != Some(b"7") {
        v.reset_sync_tokens()?;
        v.set_meta("sync.schema", b"7")?;
    }
    let keys = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    let mut api = backend(v)?;
    Syncer { vault: v, api: api.as_mut(), provider: &AwsLc, keys: &keys, ivs: &ivs }.pull(&mut report)?;
    let (plan, _) = {
        let _gate = v.exclusive();
        v.replan(now)?
    };
    Syncer { vault: v, api: api.as_mut(), provider: &AwsLc, keys: &keys, ivs: &ivs }
        .push(now + SignedDuration::try_from(began.elapsed()).unwrap_or_default(), &mut report)?;
    report.skipped.extend(clean_up_removed(v)?);
    // Address books for suggestions (opt-in), about once a day. A failure here
    // never fails the sync.
    match refresh_contacts(v, now, false) {
        Ok(problems) => report.skipped.extend(problems),
        Err(e) => report.skipped.push(e.to_string()),
    }
    Ok((report, plan))
}

/// Accounts removed on another device: signed out here too, their events
/// forgotten, Kaboome's own items moved to the private calendar. Returns warnings.
fn clean_up_removed(v: &mut Vault) -> Res<Vec<String>> {
    let removed: Vec<Account> = v.account_list()?.0.values().filter(|i| i.removed).map(|i| i.id).collect();
    let mut warnings = Vec::new();
    for id in removed {
        let in_use = token_path(v, id).exists() || v.snapshot_shared()?.values().any(|i| i.account() == id);
        if in_use {
            let done = remove_account(v, id)?;
            warnings.extend(done.warning.into_iter().chain(done.notice));
        }
    }
    Ok(warnings)
}

/// Groups (see `kaboome_core::group`): makes `account`, a Google calendar
/// shared with others, a group with a new key. Its tasks are then synced
/// through that calendar. Then invite the others with `group_invite`.
pub fn make_group(v: &Vault, account: Account) -> Res<()> {
    check_group_account(v, account)?;
    if v.is_group(account)? {
        return Err(t!("device.alreadyGroup").into());
    }
    let own = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    let key = MasterKeys::generate(&AwsLc)?;
    v.set_group_key(account, Some(kaboome_core::group::seal_key(&AwsLc, &own, &ivs, account, &key)?))?;
    Ok(())
}

fn check_group_account(v: &Vault, account: Account) -> Res<()> {
    if account.is_private() {
        return Err(t!("device.groupNotPrivate").into());
    }
    if provider(v, account)? != Provider::Google {
        return Err(t!("device.groupGoogleOnly").into());
    }
    Ok(())
}

/// The group key of `account`, opened with this device's key.
fn group_key(v: &Vault, account: Account) -> Res<MasterKeys> {
    let sealed =
        v.account_list()?.get(account).and_then(|i| i.group_key.clone()).ok_or_else(|| t!("device.notGroup"))?;
    let own = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    Ok(kaboome_core::group::open_key(&AwsLc, &own, &ivs, account, &sealed)?)
}

/// An invitation to the group: the code to show as QR code (valid five
/// minutes) and the check code both sides compare.
pub fn group_invite(v: &Vault, account: Account, now: Timestamp) -> Res<(Zeroizing<String>, String)> {
    let key = group_key(v, account)?;
    let cal = match calendar(v, account)? {
        Some(c) if !c.is_empty() => c,
        Some(_) => return Err(t!("device.chooseCalendarFirst").into()),
        // The login's own calendar: its id is the e-mail address.
        None => email(v, account)?.ok_or_else(|| t!("google.notSignedIn", account = v.account_label(account)))?,
    };
    let inv = kaboome_core::group::invite(&AwsLc, &key, &cal, now)?;
    let mut api = backend(v)?;
    api.insert(Cal::Primary(account), &inv.event)?;
    Ok((inv.code, inv.check))
}

/// What `group_join` tells the user.
#[derive(Debug, serde::Serialize)]
pub struct Joined {
    /// The code to compare with the inviter's.
    pub check: String,
    /// Why entries are left in the calendar used before (see `set_calendar`).
    pub left: Option<String>,
}

/// Joins a group with an invitation code, as `account` (a Google calendar of
/// this device). If the account does not use the shared calendar yet, it is
/// switched to it.
pub fn group_join(v: &mut Vault, account: Account, code: &str, now: Timestamp) -> Res<Joined> {
    check_group_account(v, account)?;
    let (t, cal) = kaboome_core::group::parse_code(code)?;
    let mut left = None;
    if calendar(v, account)?.as_deref() != Some(cal.as_str()) {
        let choice = calendars(v, account)?
            .into_iter()
            .find(|c| c.id == cal)
            .ok_or_else(|| t!("device.sharedCalendarMissing", calendar = cal.clone()))?;
        left = set_calendar(v, account, &choice)?;
    }
    let mut api = backend(v)?;
    let id = kaboome_core::group::invite_id(&AwsLc, &t);
    let ev = match api.get(Cal::Primary(account), &id) {
        Ok(ev) if !ev.cancelled => ev,
        Ok(_) | Err(ApiError::NotFound) => return Err(t!("device.inviteMissing").into()),
        Err(e) => return Err(e.into()),
    };
    let key = kaboome_core::group::accept(&AwsLc, &t, &ev, now)?;
    let own = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    v.set_group_key(account, Some(kaboome_core::group::seal_key(&AwsLc, &own, &ivs, account, &key)?))?;
    let _ = api.delete(Cal::Primary(account), &id, &ev.etag);
    // Read the whole calendar again: what was unreadable before is readable now.
    Syncer { vault: v, api: api.as_mut(), provider: &AwsLc, keys: &own, ivs: &ivs }.reseal(Cal::Primary(account))?;
    Ok(Joined { check: kaboome_core::group::check_code(&AwsLc, &t), left })
}

/// A new key for the group: whatever is written from now on is unreadable with
/// the old one (someone left, a device was lost). The other members need a new
/// invitation.
pub fn rotate_group_key(v: &mut Vault, account: Account) -> Res<()> {
    let rotated = group_key(v, account)?.rotated(&AwsLc)?;
    let own = keystore(v).load(&AwsLc)?.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    v.set_group_key(account, Some(kaboome_core::group::seal_key(&AwsLc, &own, &ivs, account, &rotated)?))?;
    let mut api = backend(v)?;
    Syncer { vault: v, api: api.as_mut(), provider: &AwsLc, keys: &own, ivs: &ivs }.reseal(Cal::Primary(account))?;
    Ok(())
}

/// A new personal key (the IDs at Google stay): everything is sealed anew on
/// the next sync. The user's other devices then need the new recovery code
/// (`rekey`), which is returned to be shown once.
pub fn rotate_own_key(v: &mut Vault) -> Res<Zeroizing<String>> {
    let old = keystore(v).load(&AwsLc)?;
    let new = old.rotated(&AwsLc)?;
    let _gate = v.exclusive();
    crate::mail::reseal(v, &old, &new)?;
    let old_keys = old.derive(&AwsLc)?;
    reseal_group_keys(v, &old, &new)?;
    keystore(v).replace(&AwsLc, &new)?;
    drop(_gate);
    let keys = new.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    let mut api = backend(v)?;
    Syncer { vault: v, api: api.as_mut(), provider: &AwsLc, keys: &keys, ivs: &ivs }.reseal_own(&old_keys)?;
    Ok(new.recovery_code(&AwsLc))
}

/// The key was rotated on another device: takes over its recovery code.
pub fn rekey(v: &mut Vault, recovery_code: &str) -> Res<()> {
    let old = keystore(v).load(&AwsLc)?;
    let new = MasterKeys::from_recovery_code(&AwsLc, recovery_code)?;
    if *new.to_bytes() == *old.to_bytes() {
        return Ok(());
    }
    if new.derive(&AwsLc)?.opaque_id(&AwsLc, "member", &["v1"])
        != old.derive(&AwsLc)?.opaque_id(&AwsLc, "member", &["v1"])
    {
        return Err(t!("device.otherKey").into());
    }
    let _gate = v.exclusive();
    crate::mail::reseal(v, &old, &new)?;
    let old_keys = old.derive(&AwsLc)?;
    reseal_group_keys(v, &old, &new)?;
    keystore(v).replace(&AwsLc, &new)?;
    drop(_gate);
    let keys = new.derive(&AwsLc)?;
    let ivs = IvSequence::new(&AwsLc)?;
    let mut api = backend(v)?;
    Syncer { vault: v, api: api.as_mut(), provider: &AwsLc, keys: &keys, ivs: &ivs }.reseal_own(&old_keys)?;
    Ok(())
}

/// Group keys are kept sealed with the own key: sealed anew after a rotation.
fn reseal_group_keys(v: &Vault, old: &MasterKeys, new: &MasterKeys) -> Res<()> {
    let ivs = IvSequence::new(&AwsLc)?;
    let (o, n) = (old.derive(&AwsLc)?, new.derive(&AwsLc)?);
    for info in v.account_list()?.live() {
        if let Some(sealed) = &info.group_key {
            let key = match kaboome_core::group::open_key(&AwsLc, &o, &ivs, info.id, sealed) {
                Ok(k) => k,
                // Already sealed with the new key (synced from the device that rotated).
                Err(_) => kaboome_core::group::open_key(&AwsLc, &n, &ivs, info.id, sealed)?,
            };
            v.set_group_key(info.id, Some(kaboome_core::group::seal_key(&AwsLc, &n, &ivs, info.id, &key)?))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kaboome_core::model::{Item, Task};

    const GUID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    const GOOGLE: &str = r#"{"installed": {"client_id": "id.apps.googleusercontent.com", "client_secret": "s",
        "auth_uri": "https://accounts.google.com/o/oauth2/auth", "token_uri": "https://oauth2.googleapis.com/token"}}"#;

    fn vault(name: &str) -> (PathBuf, Vault) {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("kaboome-device-{name}-{}-{nanos}", std::process::id()));
        let v = Vault::init(&dir).unwrap();
        v.set_meta("google", BUILTIN.as_bytes()).unwrap();
        (dir, v)
    }

    #[test]
    fn client_files_in_the_folder_are_found() {
        let (dir, v) = vault("found");
        if std::env::var_os("KABOOME_GOOGLE_CLIENT").is_none() {
            let e = client(&v).unwrap_err().to_string();
            assert!(e.contains(&dir.display().to_string()), "names the folder: {e}");
        }
        std::fs::write(dir.join("client_secret_123.apps.googleusercontent.com.json"), GOOGLE).unwrap();
        std::fs::write(dir.join("outlook_client.json"), format!(r#"{{"client_id": "{GUID}"}}"#)).unwrap();
        assert_eq!(client(&v).unwrap().client_id, "id.apps.googleusercontent.com");
        assert_eq!(outlook_client(&v).unwrap().client_id, GUID);
        assert!(has_client(&v, Provider::Google) && has_client(&v, Provider::Outlook));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn free_busy_ends_with_a_sign_in_that_does_not_grant_it() {
        let (dir, v) = vault("freebusy");
        let work = Account::WORK;
        let wanted = extras_with_free_busy(&v, work).unwrap();
        assert_eq!(wanted, [crate::oauth::FREEBUSY_SCOPE]);
        v.ask_when_guests_are_free(work, true).unwrap();
        set_login_extras(&v, work, &wanted).unwrap();
        assert!(v.asks_when_guests_are_free(work).unwrap());
        set_login_extras(&v, work, &contact_scopes(Provider::Google)).unwrap();
        assert!(!v.asks_when_guests_are_free(work).unwrap());
        // Another login that has the permission as well has not been asked.
        v.ask_when_guests_are_free(work, true).unwrap();
        set_login_extras(&v, work, &wanted).unwrap();
        other_login(&v, work).unwrap();
        assert!(!v.asks_when_guests_are_free(work).unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn imported_files_are_checked_and_kept() {
        let (dir, v) = vault("import");
        assert!(import_client(&v, Provider::Google, r#"{"client_id": "x"}"#).is_err());
        assert!(import_client(&v, Provider::Outlook, r#"{"client_id": "not-a-guid"}"#).is_err());
        import_client(&v, Provider::Google, GOOGLE).unwrap();
        import_client(&v, Provider::Outlook, &format!(r#"{{"client_id": "{GUID}"}}"#)).unwrap();
        assert!(v.state_dir().join("client_secret_imported.json").is_file());
        assert_eq!(client(&v).unwrap().client_id, "id.apps.googleusercontent.com");
        assert_eq!(outlook_client(&v).unwrap().client_id, GUID);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Each of them takes away what the account's calendar showed: undo must not bring it back.
    #[test]
    fn signing_out_another_calendar_and_removing_the_account_end_undo() {
        type Leave = fn(&mut Vault, Account) -> Res<()>;
        let ways: [(&str, Leave); 3] = [
            ("sign out", |v, a| logout(v, a).map(drop)),
            ("another calendar", |v, a| {
                let choice = CalendarChoice { id: "other".into(), name: "Other".into(), primary: false };
                set_calendar(v, a, &choice).map(drop)
            }),
            ("remove", |v, a| remove_account(v, a).map(drop)),
        ];
        for (way, leave) in ways {
            let [(da, mut a), (db, _)] = pair();
            let work = Account::WORK;
            a.update_account(work, Some("Work"), None).unwrap();
            let Item::Task(t) = task("Report") else { unreachable!() };
            let uid = t.uid.clone();
            a.save_user_item(&Item::Task(Task { account: work, ..t }), false).unwrap();
            let now = Timestamp::now();
            let before = a.undo_begin(now).unwrap();
            a.delete_user_item(&uid).unwrap();
            let undo = a.undo_note(before, now).unwrap().unwrap();
            leave(&mut a, work).unwrap();
            assert!(a.undo(&undo, now).is_err(), "{way}");
            assert!(!a.snapshot().unwrap().contains_key(&uid), "{way}");
            for d in [da, db] {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    /// Two devices with the same key on one mock calendar.
    fn pair() -> [(PathBuf, Vault); 2] {
        let both = [vault("phone"), vault("desktop")];
        let mock = format!("mock:{}", both[0].0.join("mock.json").display());
        let key = MasterKeys::generate(&AwsLc).unwrap();
        for (_, v) in &both {
            v.set_meta("google", mock.as_bytes()).unwrap();
            let _ = std::fs::remove_dir_all(v.state_dir().join("dev-keys"));
            keystore(v).store(&AwsLc, &key).unwrap();
        }
        both
    }

    fn task(title: &str) -> Item {
        Item::Task(Task {
            uid: Vault::new_uid(&AwsLc).unwrap(),
            account: Account::PRIVATE,
            summary: title.into(),
            description: String::new(),
            priority: 0,
            duration: jiff::SignedDuration::from_mins(30),
            earliest: None,
            due: None,
            day: None,
            block: None,
            category: String::new(),
            by: None,
            done: false,
            encrypt: true,
            rrule: None,
            goal: None,
            done_at: vec![],
            moved: vec![],
            ticks: vec![],
        })
    }

    fn titles(v: &Vault) -> Vec<String> {
        let mut t: Vec<String> = v.snapshot().unwrap().values().map(|i| i.summary().to_owned()).collect();
        t.sort();
        t
    }

    fn add(v: &mut Vault, item: &Item) {
        v.propose(item).unwrap();
        v.approve(&[item.uid().to_owned()], false).unwrap();
    }

    #[test]
    fn sync_goes_on_while_a_proposal_of_the_assistant_waits() {
        let now = Timestamp::now();
        let [(da, mut phone), (db, mut desktop)] = pair();
        let (kept, changed, deleted) = (task("Kept"), task("Changed"), task("Deleted"));
        for t in [&kept, &changed, &deleted] {
            add(&mut phone, t);
        }
        sync_past(&mut phone, now, true).unwrap();
        sync_past(&mut desktop, now, false).unwrap();
        assert_eq!(titles(&desktop), ["Changed", "Deleted", "Kept"]);

        // What an assistant can propose: a new task, a change, a deletion.
        let new = task("Proposed");
        phone.propose(&new).unwrap();
        let Item::Task(mut t) = changed.clone() else { unreachable!() };
        t.summary = "Changed by the assistant".into();
        phone.propose_update(&Item::Task(t)).unwrap();
        phone.propose_delete(deleted.uid()).unwrap();
        assert_eq!(phone.review().unwrap().len(), 3);
        assert!(sync_past(&mut phone, now, false).is_err(), "a computer waits for the review");

        // Meanwhile both sides go on.
        add(&mut desktop, &task("From the desktop"));
        sync_past(&mut desktop, now, false).unwrap();
        sync_past(&mut phone, now, true).unwrap();
        sync_past(&mut desktop, now, false).unwrap();
        assert!(titles(&phone).contains(&"From the desktop".to_owned()));
        assert_eq!(titles(&desktop), ["Changed", "Deleted", "From the desktop", "Kept"], "no proposal got out");
        assert_eq!(phone.review().unwrap().len(), 3, "they still wait");

        // Once approved, they go out as usual.
        let keys: Vec<String> = phone.review().unwrap().iter().map(|c| c.key().to_owned()).collect();
        phone.approve(&keys, false).unwrap();
        sync_past(&mut phone, now, true).unwrap();
        sync_past(&mut desktop, now, false).unwrap();
        assert_eq!(titles(&desktop), ["Changed by the assistant", "From the desktop", "Kept", "Proposed"]);
        for d in [da, db] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// What may wait without stopping the sync: a proposal of the assistant on the phone,
    /// an invitation's new version from a mail. Details the user took back on the other
    /// device stay away from every calendar, after every single sync.
    #[test]
    fn details_taken_back_stay_away_while_a_proposal_waits() {
        use kaboome_core::model::{Event, Visibility};
        let start = Timestamp::from_second(Timestamp::now().as_second() + 86_400).unwrap();
        let details = ["Surprise party", "Rooftop bar", "Bring the cake"];
        for from_mail in [false, true] {
            let now = Timestamp::now();
            let [(da, mut phone), (db, mut desktop)] = pair();
            for v in [&phone, &desktop] {
                v.update_account(Account::WORK, Some("Work"), None).unwrap();
            }
            let ics = format!(
                "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:invite-party\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{}\r\nLOCATION:{}\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
                kaboome_core::model::fmt_utc(start),
                kaboome_core::model::fmt_utc(start + SignedDuration::from_hours(1)),
                details[0],
                details[1],
                details[2]
            );
            let of = |v: &Vault| match v.snapshot().unwrap().remove("invite-party") {
                Some(Item::Event(e)) => e,
                other => panic!("{other:?}"),
            };
            let item = Item::from_ics(&ics, "calendars/private/invite-party.ics", desktop.tz()).unwrap();
            add(&mut desktop, &item);
            let before = of(&desktop);
            let mut e = Event { also: vec![(Account::WORK, Visibility::Details)], ..before.clone() };
            desktop.release(&mut e, Some(&before), true).unwrap();
            desktop.save_user_item(&Item::Event(e), true).unwrap();
            let readable = || {
                let events = |cal| MockGoogle::open(&da.join("mock.json")).unwrap().events(cal);
                let all = [Cal::Data, Cal::Primary(Account::PRIVATE), Cal::Primary(Account::WORK)];
                let text = |cal| format!("{:?}", events(cal).iter().filter(|e| !e.cancelled).collect::<Vec<_>>());
                all.into_iter().filter(|c| details.iter().any(|d| text(*c).contains(d))).collect::<Vec<_>>()
            };
            sync_past(&mut desktop, now, false).unwrap();
            sync_past(&mut phone, now, true).unwrap();
            assert_eq!(readable(), [Cal::Primary(Account::WORK)]);

            phone.propose_update(&Item::Event(Event { summary: "Party".into(), ..of(&phone) })).unwrap();
            if from_mail {
                crate::mail::widget::remember(&phone, "invite-party", "kim@x.org").unwrap();
            }
            let mut e = Event { also: vec![], ..of(&desktop) };
            e.normalize_released();
            desktop.save_user_item(&Item::Event(e), false).unwrap();
            sync_past(&mut desktop, now, false).unwrap();
            assert_eq!(readable(), []);
            for _ in 0..2 {
                sync_past(&mut phone, now, !from_mail).unwrap();
                assert_eq!(readable(), [], "after the phone, from a mail: {from_mail}");
                sync_past(&mut desktop, now, false).unwrap();
                assert_eq!(readable(), [], "after the computer, from a mail: {from_mail}");
            }
            for d in [da, db] {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    /// On a computer a waiting change holds up the sync. What the user hid or deleted before
    /// it came in leaves every calendar all the same, and stays away.
    #[test]
    fn details_taken_back_go_although_a_change_holds_up_the_sync() {
        use kaboome_core::model::{Event, Visibility};
        let start = Timestamp::from_second(Timestamp::now().as_second() + 86_400).unwrap();
        let details = ["Surprise party", "Rooftop bar", "Bring the cake"];
        for (same_event, deleted) in [(false, false), (true, false), (false, true)] {
            let now = Timestamp::now();
            let [(da, mut other), (db, mut computer)] = pair();
            for v in [&other, &computer] {
                v.update_account(Account::WORK, Some("Work"), None).unwrap();
            }
            let ics = format!(
                "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:party\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{}\r\nLOCATION:{}\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
                kaboome_core::model::fmt_utc(start),
                kaboome_core::model::fmt_utc(start + SignedDuration::from_hours(1)),
                details[0],
                details[1],
                details[2]
            );
            let of = |v: &Vault| match v.snapshot().unwrap().remove("party") {
                Some(Item::Event(e)) => e,
                other => panic!("{other:?}"),
            };
            let item = Item::from_ics(&ics, "calendars/private/party.ics", computer.tz()).unwrap();
            add(&mut computer, &item);
            let before = of(&computer);
            let mut e = Event { also: vec![(Account::WORK, Visibility::Details)], ..before.clone() };
            computer.release(&mut e, Some(&before), true).unwrap();
            computer.save_user_item(&Item::Event(e), true).unwrap();
            let entries = |cal| {
                let all = MockGoogle::open(&da.join("mock.json")).unwrap().events(cal);
                all.into_iter().filter(|e| !e.cancelled).collect::<Vec<_>>()
            };
            let readable = || {
                let all = [Cal::Data, Cal::Primary(Account::PRIVATE), Cal::Primary(Account::WORK)];
                let text = |cal| format!("{:?}", entries(cal));
                all.into_iter().filter(|c| details.iter().any(|d| text(*c).contains(d))).collect::<Vec<_>>()
            };
            sync_past(&mut computer, now, false).unwrap();
            sync_past(&mut other, now, false).unwrap();
            assert_eq!(readable(), [Cal::Primary(Account::WORK)]);

            // Hidden or deleted here, then a change comes into the review.
            if deleted {
                computer.delete_user_item("party").unwrap();
            } else {
                let mut e = Event { also: vec![], ..of(&computer) };
                e.normalize_released();
                computer.save_user_item(&Item::Event(e), false).unwrap();
            }
            // An edit that hides nothing waits, as before.
            add(&mut computer, &task("Only here"));
            if same_event {
                computer.propose_update(&Item::Event(Event { summary: "Party".into(), ..of(&computer) })).unwrap();
            } else {
                computer.propose(&task("From a script")).unwrap();
            }
            let case = format!("same event: {same_event}, deleted: {deleted}");
            for _ in 0..2 {
                assert!(sync_past(&mut computer, now, false).is_err(), "it still says that the review comes first");
                assert_eq!(readable(), [], "after the computer, {case}");
                sync_past(&mut other, now, false).unwrap();
                assert_eq!(readable(), [], "after the other device, {case}");
                assert!(!titles(&other).contains(&"Only here".to_owned()), "{case}");
            }
            assert_eq!(computer.review().unwrap().len(), 1, "still waits, {case}");
            for d in [da, db] {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    #[test]
    fn a_guests_suggestion_waits_without_stopping_the_hosts_sync() {
        use kaboome_core::model::Attendee;
        let now = Timestamp::now();
        // Two people, each with keys and calendars of their own, except the group's.
        let (dirs, mut both): (Vec<PathBuf>, Vec<Vault>) = [vault("host"), vault("guest")].into_iter().unzip();
        let g = Account::new("family").unwrap();
        let group_key = MasterKeys::generate(&AwsLc).unwrap();
        // What one of them sees in the group's calendar, the other does too.
        let carry = |from: &Vault, to: &Vault| {
            let (cal, mut to) = (Cal::Primary(g), mock(to).unwrap());
            for ev in mock(from).unwrap().events(cal) {
                match to.get(cal, &ev.id) {
                    Err(_) => drop(to.insert(cal, &ev).unwrap()),
                    Ok(cur) if ev.cancelled => to.delete(cal, &ev.id, &cur.etag).unwrap(),
                    Ok(cur) => drop(to.update(cal, &ev, &cur.etag).unwrap()),
                }
            }
        };
        for (v, dir) in both.iter().zip(&dirs) {
            v.set_meta("google", format!("mock:{}", dir.join("mock.json").display()).as_bytes()).unwrap();
            let own = MasterKeys::generate(&AwsLc).unwrap();
            keystore(v).store(&AwsLc, &own).unwrap();
            v.update_account(g, Some("Family"), None).unwrap();
            let (own, ivs) = (own.derive(&AwsLc).unwrap(), IvSequence::new(&AwsLc).unwrap());
            let sealed = kaboome_core::group::seal_key(&AwsLc, &own, &ivs, g, &group_key).unwrap();
            v.set_group_key(g, Some(sealed)).unwrap();
        }
        for v in &mut both {
            sync_past(v, now, false).unwrap();
        }
        let tags: Vec<String> = both.iter().map(|v| v.member().unwrap().unwrap()).collect();
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:cinema\r\nDTSTART:20310107T180000Z\r\n\
                   DTEND:20310107T200000Z\r\nSUMMARY:Cinema\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let Item::Event(mut e) = Item::from_ics(ics, "calendars/family/cinema.ics", both[0].tz()).unwrap() else {
            unreachable!()
        };
        e.host = Some(tags[0].clone());
        let (address, tag) = ("mailto:sam@y.org".to_owned(), tags[1].clone());
        e.attendees = vec![Attendee { address, tag, ..Default::default() }];
        both[0].save_user_item(&Item::Event(e.clone()), false).unwrap();
        sync_past(&mut both[0], now, false).unwrap();
        carry(&both[0], &both[1]);
        sync_past(&mut both[1], now, false).unwrap();

        e.summary = "Bowling".into();
        both[1].save_user_item(&Item::Event(e), false).unwrap();
        sync_past(&mut both[1], now, false).unwrap();
        carry(&both[1], &both[0]);
        sync_past(&mut both[0], now, false).unwrap();
        assert_eq!(both[0].review().unwrap().len(), 1);
        // The host has not decided: everything else keeps syncing.
        add(&mut both[0], &task("Meanwhile"));
        assert_eq!(sync_past(&mut both[0], now, false).unwrap().0.pushed, 1);
        // Any other edit in the folder still stops it.
        both[0].propose(&task("From a script")).unwrap();
        assert!(sync_past(&mut both[0], now, false).is_err());
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_broken_file_still_ends_the_sync() {
        let (dir, mut v) = vault("broken");
        v.set_meta("google", format!("mock:{}", dir.join("mock.json").display()).as_bytes()).unwrap();
        let item = task("X");
        v.propose(&item).unwrap();
        std::fs::write(v.data_dir().join(item.rel_path()), "BEGIN:VCALENDAR\r\nnonsense").unwrap();
        assert!(matches!(v.review().unwrap()[0], Change::Invalid { .. }));
        assert!(sync_past(&mut v, Timestamp::now(), true).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
