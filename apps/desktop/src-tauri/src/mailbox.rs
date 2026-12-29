//! Mail commands use a separate vault connection. Never hold the UI's vault
//! lock over a network call, or expose provider responses in a toast or log.
use super::{AppState, Res, State, Vault, autosync, err, with_vault_wait};
use kaboome_core::t;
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
    f(&v).map_err(|_| {
        t!(
            "mail.operation",
            source = match source {
                Source::Gmail => "Gmail",
                Source::Outlook => "Outlook",
                Source::Imap => "IMAP",
            }
        )
    })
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
    run(&state, source, |v| client::list(v, source, folder, refresh, more))
}

#[tauri::command(async)]
pub fn mail_read(state: State<AppState>, source: Source, folder: Folder, id: String) -> Res<client::Letter> {
    run(&state, source, |v| client::read(v, source, folder, id))
}

#[tauri::command(async)]
pub fn mail_propose(state: State<AppState>, source: Source, folder: Folder, id: String) -> Res<invitations::Import> {
    run(&state, source, |v| client::propose(v, source, folder, &id))
}
