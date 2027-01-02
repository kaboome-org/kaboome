//! `kb` — Kaboome command line.

mod agent_cmds;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use jiff::civil::DateTime;
use jiff::{SignedDuration, Timestamp};
use kaboome_core::accounts::Provider;
use kaboome_core::crypto::{AwsLc, MasterKeys};
use kaboome_core::diff;
use kaboome_core::google::{Cal, CalendarApi, RemoteEvent};
use kaboome_core::keystore::Keystore;
use kaboome_core::model::{Account, BlockStatus, Item, Task};
use kaboome_core::schedule::BusySources;
use kaboome_core::vault::{Change, Vault};
use lexopt::prelude::*;

const HELP: &str = "\
kb – Kaboome

Usage: kb [--dir <folder>] <command> …

Commands:
  init [--mock-google <file>] [--join]
                               Create a new Kaboome folder. Without --join a new key is
                               generated; with --join the recovery code of an existing
                               device is read from stdin (second device)
  sync [--now <time>]          Check the review, sync with Google, schedule, upload
  status                       Show pending changes in data/ (review)
  approve <id>… | --all        Approve changes (interactive only)
          [--allow-plaintext]  also allow approvals that send plain text
  reject <id>… | --all         Discard changes, data/ is reset
  task add <title> --duration <duration> [--prio 1-9] [--due <time>] [--earliest <time>]
           [--account <account>] [--category <name>] [--day <date>] [--plaintext]
                               Create a task as a pending change in data/tasks/
  task commit <task> <date>|none
                               Commit a task to a day (focus time is reserved for it),
                               or take it back to the list
  task start <task>            Start working on a task now (stops whatever else is running)
  task stop                    Pause work: the time until now counts as worked
  task log <task> <start> <end> [--done]
                               Log work done afterwards
  task done <task>             Finish a task (stops its running work); it disappears,
                               the time worked stays in the calendar
                               <task>: UID or unique start of the title
                               start, log and done on a repeating task mean one
                               of its days (today, or the day logged)
  schedule [--now <time>]      Reserve focus time (based on the approved state)

Groups (a Google calendar shared with others, its tasks synced through it):
  group create <account>       Make the account's calendar a group with a new key
  group invite <account>       Show an invitation code (valid 5 minutes) for a member
  group join <account> <code>  Join with an invitation code
  group rotate <account>       New group key (members need a new invitation)
  key rotate                   New personal key; prints the new recovery code once
  key rekey                    Take over the recovery code after a rotation on another
                               device (read from stdin)

For AI harnesses (read-only, see data/AGENTS.md):
  agenda [<date>] [--days <n>] What is on that day: events (every occurrence of
                               recurring ones), task blocks, tasks due; with uid and file
  find <words…>                Tasks and events by title, place or notes; forgives case,
                               umlauts, parts of words and small typos
  lines <uid>                  The checklist (sub-tasks) of a task or own event, numbered
  lines <uid> add <text>… | remove <n>… | check <n>… | uncheck <n>…
                               Change it; writes a valid file as a pending change
  check [<file>…]              Check new and changed files in data/ as Kaboome reads
                               them; fails if one is invalid
  plan                         Show scheduled blocks
  blockers [--now <time>]      Compute the busy blockers Google would see

For MCP clients (Claude Desktop, Claude Code, Cursor …):
  mcp [--allow-proposals]      MCP server over stdin and stdout, started by the client.
                               Reads only; with --allow-proposals the client can also
                               suggest changes, which wait in the review
  mcp allow                    Allow it on this device: shows what a client and the
                               model behind it get to see, and asks (interactive only)
  mcp deny                     Take that back

Accounts (calendars): `private` is required and holds the data calendar, plus any
number of others, each Google or Outlook. <account> is the ID from `kb account list`.
  account list                 Show accounts with provider and sign-in status
  account add <name> [--provider google|outlook]
                               Create an account (default: google); prints its ID
  account rename <account> <name>
  account provider <account> google|outlook
                               Change the provider (signed out only)
  account remove <account>     Sign out, remove Kaboome's entries there; the account's
                               own events/tasks move to `private`
  account login <account>      Sign in in the browser (once per account and device)
  account logout <account>     Sign out; Kaboome's “Blocked” entries in that calendar are removed
  account calendars <account>  Show the calendars of the sign-in (● = in use)
  account use <account> <calendar-id>|primary
                               Use another calendar of the sign-in
  account show                 Show what Kaboome itself has created in the calendars

Google / Outlook:
  google setup <client-file>   Use your own Google client (client JSON of the desktop app)
  $KABOOME_OUTLOOK_CLIENT      Microsoft app registration for the CLI: client ID or
                               JSON file with client_id and tenant
  google login|logout|calendars|use|show|status …
                               same as `account …` (older spelling)
  links [<https-address>]      Address of the redirect page for links in “Blocked” entries

Mock Google (to try things out without real accounts):
  mock show                    Show what Google has stored
  mock invite --account <a> --title <t> --start <time> --end <time> [--location <place>]
                               Simulate an invitation as if it came from someone else
  mock cancel --account <a> <id>
                               Cancel an invitation

Folder: --dir, else $KABOOME_DIR, else the current directory or the nearest parent that is one.
Duration: 90m, 2h, 1h30m.  Time: 2026-11-05T17:00 (local) or 2026-11-05T16:00:00Z.
";

fn main() -> ExitCode {
    kaboome_core::i18n::set_lang(kaboome_core::i18n::Lang::from_env());
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let text = e.downcast_ref::<lexopt::Error>().map_or_else(|| e.to_string(), usage_error);
            eprintln!("Error: {}", without_codes(&text));
            // The core's message names no command; here the command is the way.
            let msg = e.to_string();
            if msg == kaboome_core::t!("device.privatNotSignedIn") || msg == kaboome_core::t!("device.noDataCalendar") {
                eprintln!("Sign in: kb account login private");
            }
            ExitCode::FAILURE
        }
    }
}

/// lexopt repeats the argument it did not expect. That may be a recovery or invitation
/// code in the wrong place, and codes never appear in an error: only options are named.
/// For the same reason no message about an unknown command or account repeats the word.
fn usage_error(e: &lexopt::Error) -> String {
    match e {
        lexopt::Error::UnexpectedArgument(_) => "unexpected argument (kb --help)".into(),
        lexopt::Error::UnexpectedValue { option, .. } => format!("{option} takes no value (kb --help)"),
        lexopt::Error::NonUnicodeValue(_) | lexopt::Error::ParsingFailed { .. } => {
            "invalid argument (kb --help)".into()
        }
        e => e.to_string(),
    }
}

/// `text` without recovery and invitation codes. Many messages repeat what was typed, which
/// helps with a slip of the pen, but a code can be typed in any place. Both kinds are easy to
/// tell, also with a few characters misread: an invitation begins with its mark, and a recovery
/// code is long and comes in groups of four, with whatever somebody puts between them.
fn without_codes(text: &str) -> String {
    /// A third of a recovery code. A UID has 32 letters and digits.
    const LONG: usize = 36;
    const AROUND: &str = "\"'“”„«»;";
    let mut out = String::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        // An invitation: up to the quote it stands in, as it may have been typed with spaces.
        if rest.get(..4).is_some_and(|s| s.eq_ignore_ascii_case(kaboome_core::group::CODE_PREFIX)) {
            out.push_str("<code>");
            rest = &rest[rest.find(|c| AROUND.contains(c)).unwrap_or(rest.len())..];
            continue;
        }
        if !first.is_ascii_alphanumeric() {
            out.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let word = |s: &str| s.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(s.len());
        // What may stand between two groups. Some messages show a line break as "\\n".
        let gap = |s: &str| {
            let mut n = 0;
            while let Some(c) = s[n..].chars().next() {
                if [r"\n", r"\r", r"\t"].iter().any(|e| s[n..].starts_with(e)) {
                    n += 2;
                } else if " -._–—,|\t\r\n".contains(c) {
                    n += c.len_utf8();
                } else {
                    break;
                }
            }
            n
        };
        let (mut end, mut count) = (word(rest), word(rest));
        let single = end;
        // The group after this one, as long as all so far are whole; the last may be cut off.
        while count.is_multiple_of(4) {
            let between = gap(&rest[end..]);
            let next = word(&rest[end + between..]);
            if between == 0 || next == 0 {
                break;
            }
            (end, count) = (end + between + next, count + next);
        }
        // A calendar has a long ID as well, but there it goes on with "@".
        if count >= LONG && !rest[end..].starts_with('@') {
            out.push_str("<code>");
        } else {
            end = single;
            out.push_str(&rest[..end]);
        }
        rest = &rest[end..];
    }
    out
}

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Nothing may follow. Called before a command does anything: whoever typed one word more may
/// have meant another command.
fn end(p: &mut lexopt::Parser) -> Res<()> {
    match p.next()? {
        None => Ok(()),
        Some(arg) => Err(arg.unexpected().into()),
    }
}

/// The Kaboome folder around the current directory: it or the nearest parent
/// with `.kaboome/state.db`, so `kb` works from inside `data/` too.
fn find_folder() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    cwd.ancestors()
        .find(|d| d.join(".kaboome/state.db").is_file())
        .map_or_else(|| PathBuf::from("."), std::path::Path::to_path_buf)
}

fn run() -> Res<()> {
    let mut parser = lexopt::Parser::from_env();
    let mut dir: Option<PathBuf> = std::env::var_os("KABOOME_DIR").map(PathBuf::from);
    let cmd = loop {
        match parser.next()? {
            Some(Long("dir")) => dir = Some(parser.value()?.into()),
            Some(Short('h') | Long("help")) | None => {
                print!("{HELP}");
                return Ok(());
            }
            Some(Value(v)) => break v.string()?,
            Some(other) => return Err(other.unexpected().into()),
        }
    };
    let dir = dir.unwrap_or_else(find_folder);

    match cmd.as_str() {
        "init" => init(&mut parser, &dir),
        "sync" => {
            let mut v = Vault::open(&dir)?;
            let now = now_arg(&mut parser, &v)?;
            sync(&mut v, now)
        }
        "mock" => mock(&mut parser, &Vault::open(&dir)?),
        "google" | "account" => google(&mut parser, &mut Vault::open(&dir)?),
        "links" => {
            let mut v = Vault::open(&dir)?;
            if let Some(arg) = parser.next()? {
                let Value(url) = arg else { return Err(arg.unexpected().into()) };
                end(&mut parser)?;
                let url = url.string()?.trim().trim_end_matches('/').to_owned();
                // http only for a local test server, everything else must be https.
                let local = url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:");
                if !(url.starts_with("https://") || local) || url.contains(['#', '?', ' ']) {
                    return Err("Address: https://… (or http://127.0.0.1:<port> for testing), without # or ?".into());
                }
                v.update_settings(|s| s.link_base = url)?;
            }
            println!("Links in “Blocked” entries: {}/open/#…", v.settings().link_base);
            if v.settings().link_base == kaboome_core::schedule::DEFAULT_LINK_BASE {
                println!("(Default: the project page. Set your own page with: kb links https://…)");
            }
            Ok(())
        }
        "status" => {
            end(&mut parser)?;
            status(&Vault::open(&dir)?)
        }
        "check" => {
            let mut files = Vec::new();
            while let Some(arg) = parser.next()? {
                let Value(f) = arg else { return Err(arg.unexpected().into()) };
                files.push(f.string()?);
            }
            agent_cmds::check(&Vault::open(&dir)?, &files)
        }
        "agenda" => {
            let v = Vault::open(&dir)?;
            let mut from = Timestamp::now().to_zoned_datetime(v.tz().clone()).date();
            let (mut days, mut given) = (1, false);
            while let Some(arg) = parser.next()? {
                match arg {
                    Long("days") => days = parser.value()?.string()?.parse()?,
                    Value(d) if !given => {
                        given = true;
                        let d = d.string()?;
                        from =
                            d.get(..10).unwrap_or(&d).parse().map_err(|_| format!("date like 2026-11-05, not {d}"))?;
                    }
                    other => return Err(other.unexpected().into()),
                }
            }
            agent_cmds::agenda(&v, from, days)
        }
        "lines" => {
            let uid = parser.value()?.string()?;
            let mut rest = Vec::new();
            while let Some(arg) = parser.next()? {
                let Value(w) = arg else { return Err(arg.unexpected().into()) };
                rest.push(w.string()?);
            }
            let (op, args) = match rest.split_first() {
                Some((op, args)) => (Some(op.as_str()), args.to_vec()),
                None => (None, vec![]),
            };
            agent_cmds::lines(&Vault::open(&dir)?, &uid, op, &args)
        }
        "find" => {
            let mut words = Vec::new();
            while let Some(arg) = parser.next()? {
                let Value(w) = arg else { return Err(arg.unexpected().into()) };
                words.push(w.string()?);
            }
            agent_cmds::find(&Vault::open(&dir)?, &words.join(" "))
        }
        "mcp" => mcp(&mut parser, dir),
        "approve" => {
            let (keys, all, allow_plaintext) = keys_args(&mut parser, true)?;
            approve(&mut Vault::open(&dir)?, keys, all, allow_plaintext)
        }
        "reject" => {
            let (keys, all, _) = keys_args(&mut parser, false)?;
            let mut v = Vault::open(&dir)?;
            let keys = resolve_keys(&v, keys, all)?;
            v.reject(&keys)?;
            println!("{} change(s) discarded.", keys.len());
            Ok(())
        }
        "task" => match parser.value()?.string()?.as_str() {
            "add" => task_add(&mut parser, &Vault::open(&dir)?),
            "start" => {
                let mut v = Vault::open(&dir)?;
                let task = find_task(&v, &parser.value()?.string()?)?;
                end(&mut parser)?;
                let b = v.start_work(&task.uid, Timestamp::now())?;
                println!(
                    "▶ {}{} running since {}",
                    task.summary,
                    which_day(&v, b.task_uid.as_deref()),
                    b.start.to_zoned_datetime(v.tz().clone()).strftime("%H:%M")
                );
                Ok(())
            }
            "stop" => {
                let mut v = Vault::open(&dir)?;
                end(&mut parser)?;
                match v.stop_work(Timestamp::now())? {
                    Some(b) => println!("⏸ {}: {} worked", b.summary, diff::dur(b.end.duration_since(b.start))),
                    None => println!("Nothing was running (or for less than a minute)."),
                }
                Ok(())
            }
            "commit" => {
                let mut v = Vault::open(&dir)?;
                let task = find_task(&v, &parser.value()?.string()?)?;
                let day = match parser.value()?.string()?.as_str() {
                    "none" | "-" => None,
                    d => Some(parse_day(d)?),
                };
                end(&mut parser)?;
                v.commit_task(&task.uid, day, None, Timestamp::now())?;
                match day {
                    Some(d) => println!("📌 {} committed to {d}", task.summary),
                    None => println!("{} is back in the list", task.summary),
                }
                Ok(())
            }
            "log" => {
                let mut v = Vault::open(&dir)?;
                let task = find_task(&v, &parser.value()?.string()?)?;
                let start = parse_time(&parser.value()?.string()?, v.tz())?;
                let end = parse_time(&parser.value()?.string()?, v.tz())?;
                let mut done = false;
                while let Some(arg) = parser.next()? {
                    match arg {
                        Long("done") => done = true,
                        other => return Err(other.unexpected().into()),
                    }
                }
                let b = v.log_work(&task.uid, start, end, done, Timestamp::now())?;
                let day = which_day(&v, b.task_uid.as_deref());
                println!("✅ {}{day}: {} logged", task.summary, diff::dur(b.end.duration_since(b.start)));
                Ok(())
            }
            "done" => {
                let mut v = Vault::open(&dir)?;
                let task = find_task(&v, &parser.value()?.string()?)?;
                end(&mut parser)?;
                let now = Timestamp::now();
                let (uid, _) = v.finishing(&task.uid, now)?;
                let day = which_day(&v, Some(&uid));
                let worked = v.finish_task(&uid, None, now)?;
                println!("✅ {}{day} done, {} worked", task.summary, diff::dur(worked));
                Ok(())
            }
            _ => Err("unknown command after kb task (kb --help)".into()),
        },
        "group" => group(&mut parser, &mut Vault::open(&dir)?),
        "key" => {
            let mut v = Vault::open(&dir)?;
            match parser.value()?.string()?.as_str() {
                "rotate" => {
                    end(&mut parser)?;
                    let code = kaboome_google::device::rotate_own_key(&mut v)?;
                    println!(
                        "New key. RECOVERY CODE – shown only once; enter it on your other devices (kb key rekey):"
                    );
                    println!("\n  {}\n", *code);
                }
                "rekey" => {
                    end(&mut parser)?;
                    eprint!("New recovery code: ");
                    let mut code = zeroize::Zeroizing::new(String::new());
                    std::io::stdin().lock().read_line(&mut code)?;
                    kaboome_google::device::rekey(&mut v, &code)?;
                    println!("Key taken over.");
                }
                // Perhaps the recovery code: not repeated.
                _ => {
                    return Err(
                        "unknown command: use kb key rotate, or kb key rekey, which reads the recovery code from stdin"
                            .into(),
                    );
                }
            }
            Ok(())
        }
        "schedule" => {
            let now = now_arg(&mut parser, &Vault::open(&dir)?)?;
            run_schedule(&mut Vault::open(&dir)?, now)
        }
        "plan" => {
            end(&mut parser)?;
            plan(&Vault::open(&dir)?)
        }
        "blockers" => {
            let v = Vault::open(&dir)?;
            let now = now_arg(&mut parser, &v)?;
            blockers(&v, now)
        }
        _ => Err("unknown command (kb --help)".into()),
    }
}

fn init(p: &mut lexopt::Parser, dir: &std::path::Path) -> Res<()> {
    let (mut google, mut join) = (None, false);
    while let Some(arg) = p.next()? {
        match arg {
            Long("mock-google") => google = Some(PathBuf::from(p.value()?)),
            Long("join") => join = true,
            // Perhaps the recovery code: not repeated.
            Value(_) => return Err("unexpected argument; with --join the recovery code is read from stdin".into()),
            other => return Err(other.unexpected().into()),
        }
    }
    let google = google.map(std::path::absolute).transpose()?;

    // Read or create the key first, so a typo does not leave a half-initialized folder.
    let keys = if join {
        eprint!("Recovery code of the existing device: ");
        let mut code = zeroize::Zeroizing::new(String::new());
        std::io::stdin().lock().read_line(&mut code)?;
        MasterKeys::from_recovery_code(&AwsLc, &code)?
    } else {
        MasterKeys::generate(&AwsLc)?
    };
    let v = Vault::init(dir)?;
    if let Some(g) = &google {
        v.set_meta("google", format!("mock:{}", g.display()).as_bytes())?;
    }
    keystore(&v).store(&AwsLc, &keys)?;

    println!("Kaboome folder created: {}", dir.display());
    println!("Working folder for you and the harness: {}", dir.join("data").display());
    match &google {
        Some(g) => println!("Google: Mock in {}", g.display()),
        None => println!("Set up Google: kb google setup <client-file>, then kb account login private"),
    }
    if !join {
        println!();
        println!("RECOVERY CODE – shown only once, keep it offline (printout, safe):");
        println!();
        println!("  {}", *keys.recovery_code(&AwsLc));
        println!();
        println!("Without this code the data at Google cannot be read anymore once all devices are lost.");
    }
    println!();
    println!("⚠ Development mode: the key is stored in .kaboome/dev-keys instead of the keychain.");
    Ok(())
}

use kaboome_google::device::{backend, keystore};

fn google(p: &mut lexopt::Parser, v: &mut Vault) -> Res<()> {
    match p.value()?.string()?.as_str() {
        "setup" => {
            let path = std::path::absolute(PathBuf::from(p.value()?))?;
            end(p)?;
            // Validates the file without printing anything from it.
            kaboome_google::Client::load(&path)?;
            let was_mock = v.meta("google")?.is_some_and(|c| c.starts_with(b"mock:"));
            v.set_meta("google", format!("oauth:{}", path.display()).as_bytes())?;
            if was_mock {
                v.reset_sync_state()?;
                println!("Switched from the mock to Google. The next sync reconciles everything from scratch.");
            }
            println!("Client file checked. Now sign in: kb account login private (and other accounts)");
            Ok(())
        }
        "list" | "status" => {
            end(p)?;
            let cfg = v.meta("google")?.map(|c| String::from_utf8_lossy(&c).into_owned()).unwrap_or_default();
            if cfg.starts_with("mock:") {
                println!("Backend: Mock");
            }
            for info in v.accounts()? {
                let a = info.id;
                let login = kaboome_google::device::email(v, a)?;
                let cal = kaboome_google::device::calendar_name(v, a)?.filter(|n| !n.is_empty());
                println!(
                    "  {:<16} {:<20} {:<8} {}{}",
                    a.as_str(),
                    v.account_label(a),
                    info.provider.as_str(),
                    login.unwrap_or_else(|| "not signed in".into()),
                    cal.map(|c| format!(" – “{c}”")).unwrap_or_default()
                );
            }
            Ok(())
        }
        "add" => {
            let name = p.value()?.string()?;
            let mut provider = Provider::Google;
            while let Some(arg) = p.next()? {
                match arg {
                    Long("provider") => {
                        provider = Provider::parse(&p.value()?.string()?).ok_or("--provider google|outlook")?
                    }
                    other => return Err(other.unexpected().into()),
                }
            }
            let id = kaboome_google::device::add_account(v, &name, provider)?;
            println!("Account {id} ({}) created. Sign in: kb account login {id}", provider.as_str());
            Ok(())
        }
        "rename" => {
            let account = account_arg(p, v)?;
            let name = p.value()?.string()?;
            end(p)?;
            v.update_account(account, Some(&name), None)?;
            println!("{account} is now called “{name}”.");
            Ok(())
        }
        "provider" => {
            let account = account_arg(p, v)?;
            let provider = Provider::parse(&p.value()?.string()?).ok_or("Provider: google or outlook")?;
            end(p)?;
            kaboome_google::device::set_provider(v, account, provider)?;
            println!("{account} now uses {}.", provider.as_str());
            Ok(())
        }
        "remove" => {
            let account = account_arg(p, v)?;
            end(p)?;
            let done = kaboome_google::device::remove_account(v, account)?;
            if let Some(w) = done.warning {
                println!("Kaboome's entries in the calendar could not be removed: {w}");
            }
            if let Some(n) = done.notice {
                println!("{n}");
            }
            println!("{account} removed.");
            Ok(())
        }
        "login" => {
            let account = account_arg(p, v)?;
            end(p)?;
            let client = kaboome_google::device::login_client(v, account)?;
            println!(
                "The browser opens. Please sign in with the account for “{}” and allow all permissions.",
                v.account_label(account)
            );
            let open = |url: &str| std::process::Command::new("open").arg(url).status().is_ok_and(|s| s.success());
            let extra = kaboome_google::device::login_extras(v, account)?;
            let grant = kaboome_google::device::browser_login(&client, None, &extra, &open)?;
            let email = kaboome_google::device::finish_login(v, client, account, grant)?;
            println!("Signed in as {email} ({account}).");
            Ok(())
        }
        "logout" => {
            let account = account_arg(p, v)?;
            end(p)?;
            if let Some(w) = kaboome_google::device::logout(v, account)? {
                println!("Kaboome's entries in the calendar could not be removed: {w}");
            }
            println!("{account} signed out.");
            Ok(())
        }
        "calendars" => {
            let account = account_arg(p, v)?;
            end(p)?;
            let current = kaboome_google::device::calendar(v, account)?;
            for c in kaboome_google::device::calendars(v, account)? {
                let used = match &current {
                    None => c.primary,
                    Some(id) => *id == c.id,
                };
                println!(
                    "{} {:<40} {}{}",
                    if used { "●" } else { " " },
                    c.id,
                    c.name,
                    if c.primary { " (primary)" } else { "" }
                );
            }
            Ok(())
        }
        "use" => {
            let account = account_arg(p, v)?;
            let id = p.value()?.string()?;
            end(p)?;
            let choice = kaboome_google::device::calendars(v, account)?
                .into_iter()
                .find(|c| c.id == id || (id == "primary" && c.primary))
                .ok_or_else(|| format!("Calendar {id:?} not found: kb account calendars {account}"))?;
            let left = kaboome_google::device::set_calendar(v, account, &choice)?;
            print_left(left);
            println!("{} now uses “{}”. Its events arrive with the next kb sync.", account.as_str(), choice.name);
            Ok(())
        }
        "show" => {
            end(p)?;
            // Only Kaboome's own events; native events are not printed.
            let mut api = backend(v)?;
            let cals = std::iter::once(Cal::Data).chain(v.accounts()?.into_iter().map(|i| Cal::Primary(i.id)));
            for cal in cals {
                if !api.connected(cal.account()) {
                    continue;
                }
                let events: Vec<_> = api.list(cal, None)?.events.into_iter().filter(|e| !e.cancelled).collect();
                let own: Vec<_> = events.iter().filter(|e| e.marker().is_some()).collect();
                println!("── {} ── {} events, {} of them from Kaboome", cal.key(), events.len(), own.len());
                for e in own {
                    let desc = if e.description.len() > 40 {
                        format!("{}…", cut(&e.description, 40))
                    } else {
                        e.description.clone()
                    };
                    println!(
                        "  {:<8} {} → {}  {:<5} {:?} {}",
                        e.marker().unwrap_or_default(),
                        diff::local(e.start, v.tz()),
                        diff::local(e.end, v.tz()),
                        if e.busy { "busy" } else { "free" },
                        e.summary,
                        desc
                    );
                }
            }
            Ok(())
        }
        _ => Err("unknown command after kb account (kb --help)".into()),
    }
}

/// The calendar a command is about. It has to exist: removing or renaming an unknown one
/// would put it into the list of all devices. Checked here and not in `device`, because the
/// sync cleans up calendars that another device has already taken out of the list.
fn account_arg(p: &mut lexopt::Parser, v: &Vault) -> Res<Account> {
    let a = p.value()?.string()?;
    Ok(known_account(v, &a)?.ok_or("unknown account (see kb account list)")?)
}

fn known_account(v: &Vault, id: &str) -> Res<Option<Account>> {
    let list = v.account_list()?;
    Ok(Account::parse(id).filter(|a| list.get(*a).is_some()))
}

fn sync(v: &mut Vault, now: Timestamp) -> Res<()> {
    // Some changes may wait, and what the user hid goes in any case, see `device::sync`.
    let (report, plan) = match kaboome_google::device::sync(v, now) {
        Err(_) if !v.own_review()?.is_empty() => {
            status(v)?;
            return Err("approve or discard the pending changes first, then run kb sync again".into());
        }
        r => r?,
    };
    println!(
        "Received {} · merged {} · deleted {} · uploaded {} · deleted at Google {} · conflicts resolved {}",
        report.received, report.merged, report.removed, report.pushed, report.deleted_remote, report.retries
    );
    println!(
        "In the calendar (tasks, blockers, plain text): {} written, {} removed",
        report.owned_written, report.owned_deleted
    );
    for s in &report.skipped {
        println!("⚠ not sent: {s}");
    }
    if report.held {
        println!("The app can still undo a change; it is sent with the next sync.");
    }
    print_risks(v, &plan.at_risk);
    Ok(())
}

fn mock(p: &mut lexopt::Parser, v: &Vault) -> Res<()> {
    let mut google = kaboome_google::device::mock(v)?;
    match p.value()?.string()?.as_str() {
        "show" => {
            end(p)?;
            let cals: Vec<Cal> =
                std::iter::once(Cal::Data).chain(v.accounts()?.into_iter().map(|i| Cal::Primary(i.id))).collect();
            for cal in cals {
                println!("── {} ──", cal.key());
                let mut events: Vec<RemoteEvent> = google.events(cal).into_iter().filter(|e| !e.cancelled).collect();
                events.sort_by_key(|e| (e.start, e.id.clone()));
                if events.is_empty() {
                    println!("  (empty)");
                }
                for e in events {
                    let mut desc = e.description.clone();
                    if desc.len() > 60 {
                        desc = format!("{}… ({} characters)", cut(&desc, 60), e.description.len());
                    }
                    println!(
                        "  {} → {}  {:<5} {:?}  {}{}",
                        diff::local(e.start, v.tz()),
                        diff::local(e.end, v.tz()),
                        if e.busy { "busy" } else { "free" },
                        e.summary,
                        if e.location.is_empty() { String::new() } else { format!("@{} ", e.location) },
                        desc
                    );
                }
            }
            Ok(())
        }
        "invite" => {
            let (mut account, mut title, mut start, mut end, mut location) = (None, None, None, None, String::new());
            while let Some(arg) = p.next()? {
                match arg {
                    Long("account") => account = Account::parse(&p.value()?.string()?),
                    Long("title") => title = Some(p.value()?.string()?),
                    Long("start") => start = Some(parse_time(&p.value()?.string()?, v.tz())?),
                    Long("end") => end = Some(parse_time(&p.value()?.string()?, v.tz())?),
                    Long("location") => location = p.value()?.string()?,
                    other => return Err(other.unexpected().into()),
                }
            }
            let account = account.ok_or("--account <account> is missing")?;
            let mut raw = [0u8; 10];
            kaboome_core::crypto::CryptoProvider::random(&AwsLc, &mut raw)?;
            let id = data_encoding::BASE32HEX_NOPAD.encode(&raw).to_lowercase();
            let mut ev =
                RemoteEvent::new(id.clone(), start.ok_or("--start is missing")?, end.ok_or("--end is missing")?);
            ev.summary = title.ok_or("--title is missing")?;
            ev.location = location;
            ev.organizer = Some("mailto:colleague@company.example".into());
            google.insert(Cal::Primary(account), &ev)?;
            println!("Invitation {id} created in {}. It arrives with the next kb sync.", account.as_str());
            Ok(())
        }
        "cancel" => {
            let (mut account, mut id) = (None, None);
            while let Some(arg) = p.next()? {
                match arg {
                    Long("account") => account = Account::parse(&p.value()?.string()?),
                    Value(v) if id.is_none() => id = Some(v.string()?),
                    other => return Err(other.unexpected().into()),
                }
            }
            let cal = Cal::Primary(account.ok_or("--account is missing")?);
            let id = id.ok_or("Event ID is missing")?;
            let cur = google.get(cal, &id)?;
            google.delete(cal, &id, &cur.etag)?;
            println!("Cancelled.");
            Ok(())
        }
        _ => Err("unknown command after kb mock (kb --help)".into()),
    }
}

fn status(v: &Vault) -> Res<()> {
    let changes = v.review()?;
    if changes.is_empty() {
        println!("No pending changes.");
        return Ok(());
    }
    let tz = v.tz();
    for c in &changes {
        match c {
            Change::Added(item) => {
                println!("+ NEW      {}  {}", c.key(), item.summary());
                for f in diff::fields(item, tz) {
                    println!("      {:<13} {}", f.label, f.value);
                }
            }
            Change::Modified { before, after } => {
                println!("~ CHANGED  {}  {}", c.key(), after.summary());
                for f in diff::changes(before, after, tz) {
                    println!("      {:<13} {}  →  {}", f.label, f.before, f.after);
                }
            }
            Change::Deleted(item) => println!("- DELETED  {}  {}", c.key(), item.summary()),
            Change::Invalid { path, error, .. } => println!("! INVALID  {path}: {error}"),
        }
        if let Some(who) = v.suggested_by(c)? {
            println!("      Suggested by {who}, a guest of this event");
        }
        if c.exposes_plaintext() {
            println!("      ⚠ Approving sends the content to Google in PLAIN TEXT (--allow-plaintext required)");
        }
        if c.moves_fixed() {
            println!("      ⚠ The time of this event is fixed (moved, deleted or an occurrence left out)");
        }
        if let Change::Modified { before, .. } = c
            && v.comes_back(c.key())?
        {
            println!(
                "      ⚠ {}",
                if before.is_native() {
                    "Deleted in its calendar in the meantime, and Kaboome cannot bring it back there: please reject"
                } else {
                    "Deleted elsewhere in the meantime: approving brings it back, rejecting keeps it deleted"
                }
            );
        }
        println!();
    }
    println!("{} pending change(s). Approve: kb approve <id>  ·  Discard: kb reject <id>", changes.len());
    Ok(())
}

fn approve(v: &mut Vault, keys: Vec<String>, all: bool, allow_plaintext: bool) -> Res<()> {
    let keys = resolve_keys(v, keys, all)?;
    // Approval is a human decision. A harness calling `kb` has no terminal.
    // TODO(M4): replace with OS authentication (Touch ID / password).
    if !std::io::stdin().is_terminal() {
        return Err("Approvals only work interactively in a terminal (or later in the app)".into());
    }
    let plaintext = if allow_plaintext { " – including PLAIN TEXT to Google" } else { "" };
    print!("Approve {} change(s){plaintext}? [y/N] ", keys.len());
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    if !matches!(answer.trim().to_lowercase().as_str(), "j" | "ja" | "y" | "yes") {
        println!("Cancelled.");
        return Ok(());
    }
    v.approve(&keys, allow_plaintext)?;
    println!("{} change(s) approved.", keys.len());
    Ok(())
}

fn mcp(p: &mut lexopt::Parser, dir: PathBuf) -> Res<()> {
    use kaboome_agent::mcp;
    let (mut proposals, mut action) = (false, None);
    while let Some(arg) = p.next()? {
        match arg {
            Long("allow-proposals") if action.is_none() => proposals = true,
            Value(v) if action.is_none() && !proposals => action = Some(v.string()?),
            other => return Err(other.unexpected().into()),
        }
    }
    match action.as_deref() {
        None => {
            // The client decides where it starts us, so the folder has to be an absolute one.
            let server = mcp::Server::new(std::path::absolute(dir)?, proposals)?;
            Ok(server.serve(std::io::stdin().lock(), std::io::stdout().lock())?)
        }
        Some("allow") => {
            let v = Vault::open(&dir)?;
            // Consent is a human decision, like an approval.
            if !std::io::stdin().is_terminal() {
                return Err("This only works interactively in a terminal".into());
            }
            println!("{}", mcp::CONSENT);
            print!("Allow MCP clients on this device to read this folder? [y/N] ");
            std::io::stdout().flush()?;
            let mut answer = String::new();
            std::io::stdin().lock().read_line(&mut answer)?;
            if !matches!(answer.trim().to_lowercase().as_str(), "j" | "ja" | "y" | "yes") {
                println!("Cancelled.");
                return Ok(());
            }
            mcp::set_allowed(&v, true)?;
            let dir = std::path::absolute(&dir)?;
            println!("Allowed. For example: claude mcp add --scope user kaboome -- kb --dir \"{}\" mcp", dir.display());
            Ok(())
        }
        Some("deny") => {
            mcp::set_allowed(&Vault::open(&dir)?, false)?;
            println!("MCP clients can no longer read this folder.");
            Ok(())
        }
        Some(_) => Err("unknown command after kb mcp (kb --help)".into()),
    }
}

fn resolve_keys(v: &Vault, keys: Vec<String>, all: bool) -> Res<Vec<String>> {
    if all {
        return Ok(v.review()?.iter().map(|c| c.key().to_owned()).collect());
    }
    if keys.is_empty() {
        return Err("which change? Give IDs or --all (see kb status)".into());
    }
    Ok(keys)
}

fn keys_args(p: &mut lexopt::Parser, plaintext_flag: bool) -> Res<(Vec<String>, bool, bool)> {
    let (mut keys, mut all, mut plain) = (Vec::new(), false, false);
    while let Some(arg) = p.next()? {
        match arg {
            Long("all") => all = true,
            Long("allow-plaintext") if plaintext_flag => plain = true,
            Value(v) => keys.push(v.string()?),
            other => return Err(other.unexpected().into()),
        }
    }
    Ok((keys, all, plain))
}

fn task_add(p: &mut lexopt::Parser, v: &Vault) -> Res<()> {
    let tz = v.tz();
    let mut title: Option<String> = None;
    let mut t = Task {
        uid: Vault::new_uid(&AwsLc)?,
        account: Account::PRIVATE,
        summary: String::new(),
        description: String::new(),
        priority: 0,
        duration: SignedDuration::ZERO,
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
    };
    while let Some(arg) = p.next()? {
        match arg {
            Long("duration") => t.duration = parse_dur(&p.value()?.string()?)?,
            Long("prio") => {
                t.priority = p.value()?.parse().ok().filter(|n| (1..=9).contains(n)).ok_or("--prio must be 1–9")?
            }
            Long("due") => t.due = Some(parse_time(&p.value()?.string()?, tz)?),
            Long("earliest") => t.earliest = Some(parse_time(&p.value()?.string()?, tz)?),
            Long("account") => {
                let a = p.value()?.string()?;
                t.account = Account::parse(&a)
                    .filter(|id| v.accounts().is_ok_and(|list| list.iter().any(|i| i.id == *id)))
                    .ok_or("unknown account (see kb account list)")?
            }
            Long("category") => t.category = p.value()?.string()?.trim().to_owned(),
            Long("day") => t.day = Some(parse_day(&p.value()?.string()?)?),
            Long("plaintext") => t.encrypt = false,
            Value(val) if title.is_none() => title = Some(val.string()?),
            other => return Err(other.unexpected().into()),
        }
    }
    t.summary = title.ok_or("Title is missing")?;
    if t.duration <= SignedDuration::ZERO {
        return Err("--duration is missing".into());
    }
    let item = Item::Task(t);
    v.propose(&item)?;
    println!("Created: data/{}  (pending until you approve it)", item.rel_path());
    Ok(())
}

/// At most `max` bytes of `s`, cut at a character boundary (never inside an
/// umlaut, which byte slicing would panic on).
fn cut(s: &str, max: usize) -> &str {
    let end = (0..=max.min(s.len())).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0);
    &s[..end]
}

fn print_risks(v: &Vault, risks: &[kaboome_core::schedule::Risk]) {
    for r in risks {
        println!("⚠ {} ({}): {} of focus time do not fit", r.day, v.account_label(r.account), diff::dur(r.missing));
    }
}

fn parse_day(s: &str) -> Res<jiff::civil::Date> {
    Ok(s.get(..10).unwrap_or(s).parse().map_err(|_| format!("date like 2026-11-05, not {s}"))?)
}

fn group(p: &mut lexopt::Parser, v: &mut Vault) -> Res<()> {
    let cmd = p.value()?.string()?;
    // Perhaps the invitation code, here and below: not repeated.
    let id = p.value().ok().and_then(|a| a.string().ok()).unwrap_or_default();
    let account = known_account(v, &id)?.ok_or(
        "unknown or missing account (see kb account list): kb group create|invite|rotate <account>, kb group join <account> <code>",
    )?;
    match cmd.as_str() {
        "create" => {
            end(p)?;
            kaboome_google::device::make_group(v, account)?;
            println!("{} is a group now. Invite the others: kb group invite {account}", v.account_label(account));
        }
        "invite" => {
            end(p)?;
            let (code, check) = kaboome_google::device::group_invite(v, account, Timestamp::now())?;
            println!("Invitation code (valid 5 minutes, give it in person):\n\n  {}\n", *code);
            println!("Check code – the other side must see the same: {check}");
        }
        "join" => {
            let code = p.value()?.string()?;
            end(p)?;
            let joined = kaboome_google::device::group_join(v, account, &code, Timestamp::now())?;
            print_left(joined.left);
            println!("Joined. Check code – compare with the inviter's: {}", joined.check);
        }
        "rotate" => {
            end(p)?;
            kaboome_google::device::rotate_group_key(v, account)?;
            println!("New group key. The other members need a new invitation.");
        }
        _ => return Err("unknown command: use kb group create, invite, join or rotate".into()),
    }
    Ok(())
}

fn run_schedule(v: &mut Vault, now: Timestamp) -> Res<()> {
    let (plan, skipped) = v.replan(now)?;
    print_blocks(v, plan.blocks.iter().filter(|b| b.end > now));
    print_risks(v, &plan.at_risk);
    let tasks: Vec<Task> =
        v.snapshot()?.into_values().filter_map(|i| if let Item::Task(t) = i { Some(t) } else { None }).collect();
    let me = v.member()?;
    for n in kaboome_core::schedule::notices(&tasks, &v.states()?, me.as_deref(), v.tz(), now) {
        let Some(t) = tasks.iter().find(|t| t.uid == n.task_uid) else { continue };
        let what = match n.kind {
            kaboome_core::schedule::NoticeKind::NoDay => "has a deadline but no day: no focus time is reserved",
            kaboome_core::schedule::NoticeKind::DayAfterDue => "is committed to a day after its deadline",
            kaboome_core::schedule::NoticeKind::Overdue => "was committed to a day that is over: log it or rethink it",
        };
        println!("⚠ {}: {what}", t.summary);
    }
    if !skipped.is_empty() {
        println!("Not touched because data/ still has unreviewed changes: {}", skipped.join(", "));
    }
    Ok(())
}

fn plan(v: &Vault) -> Res<()> {
    let snapshot = v.snapshot()?;
    let mut blocks: Vec<_> =
        snapshot.values().filter_map(|i| if let Item::Block(b) = i { Some(b) } else { None }).collect();
    blocks.sort_by_key(|b| b.start);
    print_blocks(v, blocks.into_iter());
    Ok(())
}

/// " (Tue 2026-11-03)" for a day of a repeating task, so that a wrong guess is seen.
fn which_day(v: &Vault, uid: Option<&str>) -> String {
    let Some((series, start)) = uid.and_then(kaboome_core::model::split_occurrence) else { return String::new() };
    match v.snapshot_shared().ok().as_ref().and_then(|snap| snap.get(series)) {
        Some(Item::Task(t)) => format!(" ({})", t.date_of(start, v.tz()).strftime("%a %Y-%m-%d")),
        _ => String::new(),
    }
}

/// A task by UID, or by the start of its title if exactly one open task has it.
fn find_task(v: &Vault, query: &str) -> Res<Task> {
    let tasks: Vec<Task> =
        v.snapshot()?.into_values().filter_map(|i| if let Item::Task(t) = i { Some(t) } else { None }).collect();
    if let Some(t) = tasks.iter().find(|t| t.uid == query) {
        return Ok(t.clone());
    }
    let q = query.to_lowercase();
    let hits: Vec<&Task> = tasks.iter().filter(|t| !t.done && t.summary.to_lowercase().starts_with(&q)).collect();
    match hits.as_slice() {
        [t] => Ok((*t).clone()),
        [] => Err(format!("no open task {query:?}").into()),
        _ => Err(format!(
            "{query:?} is ambiguous: {}",
            hits.iter().map(|t| t.summary.as_str()).collect::<Vec<_>>().join(", ")
        )
        .into()),
    }
}

fn print_blocks<'a>(v: &Vault, blocks: impl Iterator<Item = &'a kaboome_core::model::Block>) {
    let tz = v.tz();
    let mut day = None;
    let mut any = false;
    for b in blocks {
        any = true;
        let z = b.start.to_zoned_datetime(tz.clone());
        if day != Some(z.date()) {
            day = Some(z.date());
            println!("{}", diff::day_heading(b.start, tz));
        }
        let now = Timestamp::now();
        let state = match b.status {
            BlockStatus::Running => "running",
            BlockStatus::Worked => "✅",
            BlockStatus::Planned if b.is_missed(now) => "passed",
            BlockStatus::Planned if b.transp == kaboome_core::model::Transp::Busy => "busy",
            BlockStatus::Planned => "free",
        };
        let pin = if b.pinned { " 📌" } else { "" };
        println!(
            "  {}–{}  {:<8}  {}{pin}",
            z.strftime("%H:%M"),
            b.span(now).1.to_zoned_datetime(tz.clone()).strftime("%H:%M"),
            state,
            b.summary
        );
    }
    if !any {
        println!("No blocks scheduled.");
    }
}

fn blockers(v: &Vault, now: Timestamp) -> Res<()> {
    let snapshot = v.snapshot()?;
    let horizon = SignedDuration::from_hours(24 * v.settings().horizon_days as i64);
    let sources = BusySources::collect(snapshot.values(), v.tz(), now - SignedDuration::from_hours(24), now + horizon);
    let gap = SignedDuration::from_mins(v.settings().blocker_merge_gap_mins as i64);
    for account in v.accounts()?.into_iter().map(|i| i.id) {
        println!("{account} – the calendar only sees these busy blocks (in addition to its own events):");
        let list: Vec<_> = sources.blockers(account, gap).into_iter().filter(|(_, e)| *e > now).collect();
        if list.is_empty() {
            println!("  none");
        }
        for (s, e) in list {
            println!("  {}  →  {}", diff::local(s, v.tz()), diff::local(e, v.tz()));
        }
    }
    Ok(())
}

fn now_arg(p: &mut lexopt::Parser, v: &Vault) -> Res<Timestamp> {
    let mut now = Timestamp::now();
    while let Some(arg) = p.next()? {
        match arg {
            Long("now") => now = parse_time(&p.value()?.string()?, v.tz())?,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(now)
}

fn parse_time(s: &str, tz: &jiff::tz::TimeZone) -> Res<Timestamp> {
    if let Ok(t) = s.parse::<Timestamp>() {
        return Ok(t);
    }
    let dt: DateTime = s.parse().map_err(|_| format!("invalid time {s:?} (e.g. 2026-11-05T17:00)"))?;
    Ok(dt.to_zoned_datetime(tz.clone())?.timestamp())
}

fn parse_dur(s: &str) -> Res<SignedDuration> {
    let mut mins: i64 = 0;
    let mut num = String::new();
    for ch in s.trim().chars() {
        match ch {
            '0'..='9' => num.push(ch),
            'h' | 'm' if !num.is_empty() => {
                let n: i64 = num.parse()?;
                mins += if ch == 'h' { n * 60 } else { n };
                num.clear();
            }
            _ => return Err(format!("invalid duration {s:?} (e.g. 90m, 2h, 1h30m)").into()),
        }
    }
    if !num.is_empty() || mins <= 0 {
        return Err(format!("invalid duration {s:?} (e.g. 90m, 2h, 1h30m)").into());
    }
    Ok(SignedDuration::from_mins(mins))
}

fn print_left(left: Option<String>) {
    if let Some(e) = left {
        println!("Kaboome's entries in the previous calendar could not be removed, details included: {e}");
        println!("Delete them there yourself if they should go.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder under the system temp dir, removed again on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let mut b = [0u8; 8];
            kaboome_core::crypto::CryptoProvider::random(&AwsLc, &mut b).unwrap();
            let p =
                std::env::temp_dir().join(format!("kaboome-cli-test-{name}-{}", data_encoding::HEXLOWER.encode(&b)));
            TempDir(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn task(summary: &str) -> Task {
        Task {
            uid: Vault::new_uid(&AwsLc).unwrap(),
            account: Account::PRIVATE,
            summary: summary.into(),
            description: String::new(),
            priority: 0,
            duration: SignedDuration::from_hours(1),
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
        }
    }

    /// A vault in a temp dir with the given tasks approved.
    fn vault_with(name: &str, tasks: &[Task]) -> (TempDir, Vault) {
        let dir = TempDir::new(name);
        let mut v = Vault::init(&dir.0).unwrap();
        for t in tasks {
            v.propose(&Item::Task(t.clone())).unwrap();
        }
        let keys = resolve_keys(&v, vec![], true).unwrap();
        v.approve(&keys, false).unwrap();
        (dir, v)
    }

    #[test]
    fn only_codes_are_left_out_of_a_message() {
        let code = "ABCD-EFGH-2345-IJKL-MNOP-QRST-UVWX-YZ23-4567-ABCD-E";
        for (text, shown) in [
            (format!("no open task \"{code}\""), "no open task \"<code>\""),
            (format!("no open task \"{}\"", code.replace('-', " ")), "no open task \"<code>\""),
            (format!("date like 2026-11-05, not {code}"), "date like 2026-11-05, not <code>"),
            (format!("nothing with uid={code}; find it"), "nothing with uid=<code>; find it"),
            ("unknown kbg1:abc:cal@x.org; see".into(), "unknown <code>; see"),
        ] {
            assert_eq!(without_codes(&text), shown);
        }
        for text in [
            "nothing with uid=0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0; find it with `kb find <words>`",
            "Calendar \"c_0123456789abcdef0123456789abcdef0123456789abcdef@group.calendar.google.com\" not found",
            "no open task \"Überweisung für Größe M\"",
            "invalid time \"2026-11-05T17:00:00\" (e.g. 2026-11-05T17:00)",
            "Client file /home/kim/Kaboome/client_secret_1234.json: No such file or directory (os error 2)",
            "",
        ] {
            assert_eq!(without_codes(text), text);
        }
    }

    fn parser(args: &[&str]) -> lexopt::Parser {
        lexopt::Parser::from_args(args.iter().copied())
    }

    fn berlin() -> jiff::tz::TimeZone {
        jiff::tz::TimeZone::get("Europe/Berlin").unwrap()
    }

    #[test]
    fn durations_take_minutes_hours_or_both() {
        assert_eq!(parse_dur("90m").unwrap(), SignedDuration::from_mins(90));
        assert_eq!(parse_dur("2h").unwrap(), SignedDuration::from_hours(2));
        assert_eq!(parse_dur("1h30m").unwrap(), SignedDuration::from_mins(90));
        assert_eq!(parse_dur(" 45m ").unwrap(), SignedDuration::from_mins(45), "surrounding spaces are fine");
        assert_eq!(parse_dur("1h1h").unwrap(), SignedDuration::from_hours(2), "parts add up");
    }

    #[test]
    fn durations_without_unit_zero_or_odd_spelling_are_refused() {
        for bad in ["", "90", "0m", "0h0m", "h", "m30", "1h 30m", "1.5h", "2H", "1d", "-30m", "99999999999999999999m"] {
            assert!(parse_dur(bad).is_err(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn local_times_are_read_in_the_vault_zone_and_utc_times_as_they_are() {
        let tz = berlin();
        // Winter: UTC+1, summer: UTC+2.
        assert_eq!(parse_time("2026-11-05T17:00", &tz).unwrap(), "2026-11-05T16:00:00Z".parse().unwrap());
        assert_eq!(parse_time("2026-07-01T12:00", &tz).unwrap(), "2026-07-01T10:00:00Z".parse().unwrap());
        assert_eq!(parse_time("2026-11-05T16:00:00Z", &tz).unwrap(), "2026-11-05T16:00:00Z".parse().unwrap());
        assert_eq!(parse_time("2026-11-05T17:00:00+01:00", &tz).unwrap(), "2026-11-05T16:00:00Z".parse().unwrap());
        // A date alone means midnight local time.
        assert_eq!(parse_time("2026-11-05", &tz).unwrap(), "2026-11-04T23:00:00Z".parse().unwrap());
    }

    #[test]
    fn garbage_times_are_refused_with_an_example() {
        let err = parse_time("tomorrow", &berlin()).unwrap_err().to_string();
        assert!(err.contains("2026-11-05T17:00"), "{err}");
        assert!(parse_time("2026-13-01T10:00", &berlin()).is_err());
    }

    #[test]
    fn days_take_the_date_part_of_a_time() {
        let d: jiff::civil::Date = "2026-11-05".parse().unwrap();
        assert_eq!(parse_day("2026-11-05").unwrap(), d);
        assert_eq!(parse_day("2026-11-05T17:00").unwrap(), d);
        for bad in ["", "05.11.2026", "2026-11-5", "2026-02-30", "next week"] {
            assert!(parse_day(bad).is_err(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn approve_and_reject_arguments_collect_ids_and_flags() {
        let (keys, all, plain) = keys_args(&mut parser(&["a", "b"]), true).unwrap();
        assert_eq!((keys, all, plain), (vec!["a".to_owned(), "b".to_owned()], false, false));
        let (keys, all, plain) = keys_args(&mut parser(&["--all", "--allow-plaintext"]), true).unwrap();
        assert_eq!((keys.len(), all, plain), (0, true, true));
    }

    #[test]
    fn reject_does_not_accept_the_plaintext_flag() {
        assert!(keys_args(&mut parser(&["--allow-plaintext"]), false).is_err());
        assert!(keys_args(&mut parser(&["--bogus"]), true).is_err());
    }

    #[test]
    fn resolving_changes_needs_ids_or_all() {
        let dir = TempDir::new("resolve");
        let v = Vault::init(&dir.0).unwrap();
        assert!(resolve_keys(&v, vec![], false).is_err());
        assert_eq!(resolve_keys(&v, vec!["x".into()], false).unwrap(), vec!["x".to_owned()]);
        assert!(resolve_keys(&v, vec![], true).unwrap().is_empty(), "nothing pending");

        let (a, b) = (task("A"), task("B"));
        v.propose(&Item::Task(a.clone())).unwrap();
        v.propose(&Item::Task(b.clone())).unwrap();
        let mut all = resolve_keys(&v, vec![], true).unwrap();
        all.sort();
        let mut want = vec![a.uid, b.uid];
        want.sort();
        assert_eq!(all, want);
    }

    #[test]
    fn tasks_are_found_by_uid_or_a_unique_start_of_the_title() {
        let taxes = task("Taxes 2026");
        let tidy = task("Tidy up the cellar");
        let (_dir, v) = vault_with("find-task", &[taxes.clone(), tidy.clone()]);
        assert_eq!(find_task(&v, &taxes.uid).unwrap().uid, taxes.uid);
        assert_eq!(find_task(&v, "tax").unwrap().uid, taxes.uid, "case does not matter");
        assert_eq!(find_task(&v, "TIDY UP").unwrap().uid, tidy.uid);

        let err = find_task(&v, "t").unwrap_err().to_string();
        assert!(err.contains("ambiguous") && err.contains("Taxes 2026") && err.contains("Tidy up"), "{err}");
        let err = find_task(&v, "cellar").unwrap_err().to_string();
        assert!(err.contains("no open task"), "only the start of the title counts: {err}");
    }

    #[test]
    fn done_tasks_are_found_by_uid_only() {
        let mut done = task("Old chore");
        done.done = true;
        let (_dir, v) = vault_with("find-done", &[done.clone()]);
        assert!(find_task(&v, "old").is_err());
        assert_eq!(find_task(&v, &done.uid).unwrap().uid, done.uid);
    }

    #[test]
    fn pending_tasks_are_not_found_before_approval() {
        let dir = TempDir::new("find-pending");
        let v = Vault::init(&dir.0).unwrap();
        v.propose(&Item::Task(task("Fresh"))).unwrap();
        assert!(find_task(&v, "fresh").is_err());
    }

    #[test]
    fn shortened_text_is_cut_at_a_character_boundary() {
        assert_eq!(cut("abcdef", 3), "abc");
        assert_eq!(cut("ab", 10), "ab");
        assert_eq!(cut("aää", 2), "a", "byte 2 is inside the first ä");
        assert_eq!(cut("aää", 3), "aä");
        assert_eq!(cut("", 5), "");
    }
}
