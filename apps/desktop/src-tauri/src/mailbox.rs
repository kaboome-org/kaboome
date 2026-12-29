//! Mail commands use a separate vault connection. Never hold the UI's vault
//! lock over a network call, or expose provider responses in a toast or log.
use super::{AppState, Res, State, Vault, autosync, err, with_vault_wait};

use kaboome_google::{
    device, invitations,
    mail::{
        Source,
        client::{self, Folder},
    },
};
use tauri_plugin_opener::OpenerExt;

fn run<T>(state: &State<AppState>, source: Source, f: impl FnOnce(&Vault) -> device::Res<T>) -> Res<T> {
    let _sync = autosync::exclusive();
    let v = with_vault_wait(state, |v| v.sibling().map_err(err))?;
    f(&v).map_err(|e| client::safe_error(source, e.as_ref()))
}

#[tauri::command(async)]
pub fn mail_enable(app: tauri::AppHandle, state: State<AppState>, source: Source) -> Res<()> {
    let v = with_vault_wait(&state, |v| v.sibling().map_err(err))?;
    let token = if source == Source::Imap {
        None
    } else {
        let open = |url: &str| app.opener().open_url(url, None::<&str>).is_ok();
        Some(client::authorize_full(&v, source, &open).map_err(err)?)
    };
    let _sync = autosync::exclusive();
    client::enable(&v, source, token).map_err(err)
}

#[tauri::command(async)]
pub fn mail_list(
    state: State<AppState>,
    source: Source,
    folder: Folder,
    refresh: bool,
    more: bool,
) -> Res<client::Page> {
    if !refresh {
        return with_vault_wait(&state, |v| {
            client::list(v, source, folder, false, false).map_err(|e| client::safe_error(source, e.as_ref()))
        });
    }
    run(&state, source, |v| client::list(v, source, folder, refresh, more))
}

#[tauri::command(async)]
pub fn mail_read(state: State<AppState>, source: Source, folder: Folder, id: String) -> Res<client::Letter> {
    if let Some(letter) = with_vault_wait(&state, |v| {
        client::cached(v, source, folder, &id).map_err(|e| client::safe_error(source, e.as_ref()))
    })? {
        return Ok(letter);
    }
    run(&state, source, |v| client::read(v, source, folder, id))
}

#[tauri::command(async)]
pub fn mail_propose(state: State<AppState>, source: Source, folder: Folder, id: String) -> Res<invitations::Import> {
    run(&state, source, |v| client::propose(v, source, folder, &id))
}

use kaboome_core::t;
use kaboome_google::mail::send;

#[tauri::command(async)]
pub fn mail_smtp(state: State<AppState>, config: send::Smtp) -> Res<()> {
    run(&state, Source::Imap, |v| send::configure(v, config)).map_err(|_| t!("mail.smtp"))
}
#[tauri::command(async)]
pub fn mail_smtp_ready(state: State<AppState>) -> Res<bool> {
    with_vault_wait(&state, |v| send::configured(v).map_err(err))
}
#[tauri::command(async)]
pub fn mail_send(state: State<AppState>, source: Source, draft: send::DraftMail) -> Res<()> {
    run(&state, source, |v| send::send(v, source, draft))
}

use client::actions::{self, Action, Reminder};
#[tauri::command(async)]
pub fn mail_action(state: State<AppState>, source: Source, folder: Folder, id: String, action: Action) -> Res<()> {
    run(&state, source, |v| actions::apply(v, source, folder, &id, action))
}
#[tauri::command(async)]
pub fn mail_later(state: State<AppState>, source: Source, folder: Folder, id: String, at: String) -> Res<()> {
    run(&state, source, |v| actions::later(v, source, folder, &id, at.parse()?))
}
#[tauri::command(async)]
pub fn mail_reminders(state: State<AppState>) -> Res<Vec<Reminder>> {
    with_vault_wait(&state, |v| actions::reminders(v).map_err(err))
}

#[tauri::command(async)]
pub fn mail_archive_preview(state: State<AppState>, token: String) -> Res<kaboome_google::mail::widget::Header> {
    let _sync = autosync::exclusive();
    let v = with_vault_wait(&state, |v| v.sibling().map_err(err))?;
    kaboome_google::mail::widget::archive_target(&v, &token).map_err(|_| t!("mail.stale"))
}

/// Only the confirmation button calls this. Revalidate under the same lock as
/// the move in case the mailbox changed while the dialog was open.
#[tauri::command(async)]
pub fn mail_archive_confirm(state: State<AppState>, token: String) -> Res<()> {
    let _sync = autosync::exclusive();
    let v = with_vault_wait(&state, |v| v.sibling().map_err(err))?;
    let row = kaboome_google::mail::widget::archive_target(&v, &token).map_err(|_| t!("mail.stale"))?;
    actions::apply(&v, row.source, Folder::Inbox, &row.id, Action::Archive)
        .map_err(|e| client::safe_error(row.source, e.as_ref()))
}
