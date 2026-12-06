//! the commands of the pages: each one the function of core/ with the state of the window, and the
//! dialogs of the system that pick paths. The token of a repository never comes to the page
//! (BACKUP-2), nor the password of SAK_BACKUP_REPO_PASSWORD or a kept one (BACKUP-3)

use super::errors::{self, RunResponse};
use crate::core::passwords::{DeletedRepository, Given, KeptState, PasswordStore};
use crate::core::plans::{Keeps, PlanValues};
use crate::core::run::{RunEvent, SkippedLimit};
use crate::core::runs::{self, Runs};
use crate::core::snapshots::Snapshots;
use crate::core::{api, passwords, presets, restore, run, snapshots};
use sak_desktop_shared::checks::{self, CheckEvent};
use sak_desktop_shared::response::ErrorResponse;
use sak_desktop_shared::session::SessionManager;
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use tauri::State;
use tauri::ipc::Channel;
use tauri_plugin_dialog::DialogExt;
use zeroize::Zeroizing;

/// this computer as the page needs it (BACKUP-5): its host name, its machine ID, by which a plan is
/// one of it, and the host restic gives its snapshots; neither of the two when the ID can not be read
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThisComputer {
    host: String,
    machine: Option<String>,
    restic_host: Option<String>,
}

#[tauri::command]
pub fn this_computer() -> ThisComputer {
    let host = api::host();
    let machine = crate::core::machine::machine().ok();
    let restic_host = machine
        .as_deref()
        .map(|machine| crate::core::machine::restic_host(&host, machine));
    ThisComputer {
        host,
        machine,
        restic_host,
    }
}

#[tauri::command]
pub async fn repositories(
    sessions: State<'_, SessionManager>,
) -> Result<Vec<Value>, ErrorResponse> {
    Ok(api::repositories(&sessions).await?)
}

#[tauri::command]
pub async fn create_repository(
    sessions: State<'_, SessionManager>,
    description: String,
) -> Result<Value, ErrorResponse> {
    Ok(api::create_repository(&sessions, &description).await?)
}

#[tauri::command]
pub async fn plans(sessions: State<'_, SessionManager>) -> Result<Vec<Value>, ErrorResponse> {
    Ok(api::plans(&sessions).await?)
}

#[tauri::command]
pub async fn create_plan(
    sessions: State<'_, SessionManager>,
    plan: PlanValues,
) -> Result<Value, ErrorResponse> {
    crate::core::plans::create(&sessions, &plan)
        .await
        .map_err(errors::plan_not_saved)
}

#[tauri::command]
pub async fn update_plan(
    sessions: State<'_, SessionManager>,
    id: u64,
    plan: PlanValues,
) -> Result<Value, ErrorResponse> {
    crate::core::plans::update(&sessions, id, &plan)
        .await
        .map_err(errors::plan_not_saved)
}

/// what the form of a new backup plan starts with
#[tauri::command]
pub fn new_plan_keeps() -> Keeps {
    Keeps::NEW_PLAN
}

/// deletes a backup plan of this computer (BACKUP-5); its repository and its snapshots stay
#[tauri::command]
pub async fn delete_plan(
    sessions: State<'_, SessionManager>,
    id: u64,
) -> Result<(), ErrorResponse> {
    crate::core::plans::delete(&sessions, id)
        .await
        .map_err(errors::plan_not_deleted)
}

/// a soft delete of a repository of the user with its backup plans of every computer (BACKUP-9), and
/// of its password in the keychain
#[tauri::command]
pub async fn delete_repository(
    sessions: State<'_, SessionManager>,
    runs: State<'_, Runs>,
    passwords: State<'_, PasswordStore>,
    id: u64,
) -> Result<DeletedRepository, ErrorResponse> {
    // no restart of sakbackup meanwhile (restart)
    let _busy = runs.busy();
    Ok(passwords::delete_repository(&sessions, &runs, &passwords, id).await?)
}

/// folders or files the user picks in the dialog of the system, as absolute paths; none when the
/// dialog is cancelled
#[tauri::command]
pub async fn pick_paths(
    app: tauri::AppHandle,
    folders: bool,
) -> Result<Vec<String>, ErrorResponse> {
    tauri::async_runtime::spawn_blocking(move || {
        let dialog = app.dialog().file();
        let picked = if folders {
            dialog.blocking_pick_folders()
        } else {
            dialog.blocking_pick_files()
        };
        picked
            .unwrap_or_default()
            .into_iter()
            .filter_map(|path| path.into_path().ok())
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    })
    .await
    .map_err(|error| ErrorResponse::failed(error.to_string()))
}

/// a folder the user picks in the dialog of the system, e.g. to restore into; none when the dialog
/// is cancelled
#[tauri::command]
pub async fn pick_folder(app: tauri::AppHandle) -> Result<Option<String>, ErrorResponse> {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .blocking_pick_folder()
            .and_then(|path| path.into_path().ok())
            .map(|path| path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|error| ErrorResponse::failed(error.to_string()))
}

/// a backup of the plan, its progress to the page; `password` none for the one of
/// SAK_BACKUP_REPO_PASSWORD or the kept one
// the page names each argument, a command of tauri takes them one by one
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn run_backup(
    app: tauri::AppHandle,
    sessions: State<'_, SessionManager>,
    runs: State<'_, Runs>,
    passwords: State<'_, PasswordStore>,
    id: u64,
    password: Option<Zeroizing<String>>,
    init: bool,
    remember: bool,
    on_event: Channel<RunEvent>,
) -> Result<RunResponse, ErrorResponse> {
    // no restart of sakbackup meanwhile (restart)
    let _busy = runs.busy();
    let given = Given {
        typed: password,
        remember,
    };
    // the progress in the icon of the tray too, which shows no run again however it ends. Not every
    // path that was skipped (BK-14)
    let limit = SkippedLimit::default();
    let summary = run::back_up(&sessions, &runs, &passwords, id, given, init, {
        let (app, limit, on_event) = (app.clone(), limit.clone(), on_event.clone());
        move |event| {
            super::tray::progress(&app, &event);
            if let Some(event) = limit.pass(event) {
                let _ = on_event.send(event);
            }
        }
    })
    .await;
    if let Some(rest) = limit.rest() {
        let _ = on_event.send(rest);
    }
    super::tray::idle(&app);
    Ok(summary?.into())
}

#[tauri::command]
pub fn cancel_backup(runs: State<'_, Runs>) {
    runs::cancel(&runs);
}

/// the checks of core on the splash screen (sak_desktop_shared::checks): each event goes to the
/// splash screen. A failure shows there, in the row of its check; then the user can only quit
#[tauri::command]
pub async fn run_checks(on_event: Channel<CheckEvent<()>>) -> Result<(), ErrorResponse> {
    let channel = on_event.clone();
    checks::run_all(crate::core::checks::checks(), move |event| {
        sak_desktop_shared::commands::send(&channel, event)
    })
    .await
    .inspect_err(|text| eprintln!("{text}"))
    .map_err(ErrorResponse::failed)?;
    sak_desktop_shared::commands::send(&on_event, CheckEvent::Finished { next: () })
        .map_err(ErrorResponse::failed)
}

/// the presets of excludes of this computer, each with its name and its patterns (core/presets.rs)
#[tauri::command]
pub fn exclude_presets() -> Vec<presets::Preset> {
    presets::presets(presets::System::this())
}

/// the excludes with the preset `id` of this computer added (core/presets.rs)
#[tauri::command]
pub fn add_exclude_preset(excludes: String, id: String) -> String {
    match presets::preset(presets::System::this(), &id) {
        Some(preset) => presets::add(&excludes, &preset),
        None => excludes,
    }
}

/// the excludes of a file the user picked (core/excludes.rs): an absolute path of a regular file,
/// as the dialog of `pick_paths` gives it, of at most the size a plan takes (SEC-61). A fifo would
/// block the read, a device has no end: the page gets no other file than one a user could pick
#[tauri::command]
pub fn read_excludes(path: PathBuf) -> Result<String, ErrorResponse> {
    // one that is not there is not read either, `read_file` says why
    let regular = path.is_absolute()
        && std::fs::metadata(&path).map_or(true, |metadata| metadata.file_type().is_file());
    if !regular {
        return Err(ErrorResponse::failed(
            rust_i18n::t!("common.excludes.file_not_text").to_string(),
        ));
    }
    crate::core::excludes::read_file(&path).map_err(ErrorResponse::failed)
}

#[cfg(test)]
mod read_excludes_tests {
    use super::read_excludes;
    use std::path::PathBuf;

    #[test]
    fn only_an_absolute_path_of_a_regular_file_is_read() {
        let dir = std::env::temp_dir().join(format!("sakbackup-excludes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("excludes.txt");
        std::fs::write(&file, "node_modules\n").unwrap();
        assert_eq!(read_excludes(file.clone()).unwrap(), "node_modules\n");
        let not_text = rust_i18n::t!("common.excludes.file_not_text").to_string();
        assert_eq!(read_excludes(dir.clone()).unwrap_err().text(), not_text);
        assert_eq!(
            read_excludes(PathBuf::from("excludes.txt"))
                .unwrap_err()
                .text(),
            not_text
        );
        #[cfg(unix)]
        {
            // a device without an end, never read
            assert_eq!(
                read_excludes(PathBuf::from("/dev/zero"))
                    .unwrap_err()
                    .text(),
                not_text
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// starts sakbackup again, the binary it was started from, which an update replaced
/// (sak_desktop_shared::update). Refused while a backup, a restore or a delete of a snapshot goes
/// on (`Runs::busy`), a restart would stop it
#[tauri::command]
pub fn restart(app: tauri::AppHandle, runs: State<'_, Runs>) -> Result<(), ErrorResponse> {
    if runs.is_running() {
        return Err(errors::restart_refused());
    }
    app.restart()
}

/// how a restore ended: the files restic could not write, each with why, the first
/// `Skipped::SHOWN` of them and how many more (BK-14); it restored the others
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreSummary {
    pub skipped: Vec<String>,
    pub skipped_more: usize,
}

/// restores the plan below `target`, an absolute folder; none puts the files back where they were
// the page names each argument, a command of tauri takes them one by one
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn restore_backup(
    app: tauri::AppHandle,
    sessions: State<'_, SessionManager>,
    runs: State<'_, Runs>,
    passwords: State<'_, PasswordStore>,
    id: u64,
    target: Option<String>,
    password: Option<Zeroizing<String>>,
    remember: bool,
) -> Result<RestoreSummary, ErrorResponse> {
    // no restart of sakbackup meanwhile (restart)
    let _busy = runs.busy();
    let target = target.map(PathBuf::from);
    let given = Given {
        typed: password,
        remember,
    };
    let restored = restore::restore(&sessions, &runs, &passwords, id, target, given)
        .await
        .map(|skipped| RestoreSummary {
            skipped: skipped.first,
            skipped_more: skipped.more,
        });
    super::tray::idle(&app);
    Ok(restored?)
}

#[tauri::command]
pub async fn snapshots(
    sessions: State<'_, SessionManager>,
    passwords: State<'_, PasswordStore>,
    repository_id: u64,
    password: Option<Zeroizing<String>>,
    remember: bool,
) -> Result<Snapshots, ErrorResponse> {
    let given = Given {
        typed: password,
        remember,
    };
    Ok(snapshots::snapshots(&sessions, &passwords, repository_id, given).await?)
}

// the page names each argument, a command of tauri takes them one by one
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn delete_snapshot(
    app: tauri::AppHandle,
    sessions: State<'_, SessionManager>,
    runs: State<'_, Runs>,
    passwords: State<'_, PasswordStore>,
    repository_id: u64,
    snapshot_id: String,
    password: Option<Zeroizing<String>>,
    remember: bool,
) -> Result<(), ErrorResponse> {
    // no restart of sakbackup meanwhile (restart)
    let _busy = runs.busy();
    let given = Given {
        typed: password,
        remember,
    };
    let deleted = snapshots::delete(
        &sessions,
        &runs,
        &passwords,
        repository_id,
        snapshot_id,
        given,
    )
    .await;
    super::tray::idle(&app);
    Ok(deleted?)
}

/// whether SAK_BACKUP_REPO_PASSWORD gives the password: the page asks for none then, it never sees
/// it
#[tauri::command]
pub fn env_password_set() -> bool {
    passwords::env_password().is_some()
}

#[tauri::command]
pub async fn password_kept(
    sessions: State<'_, SessionManager>,
    passwords: State<'_, PasswordStore>,
    repository_id: u64,
) -> Result<KeptState, ErrorResponse> {
    Ok(passwords::kept(&sessions, &passwords, repository_id).await?)
}

#[tauri::command]
pub async fn forget_password(
    sessions: State<'_, SessionManager>,
    passwords: State<'_, PasswordStore>,
    repository_id: u64,
) -> Result<(), ErrorResponse> {
    Ok(passwords::forget(&sessions, &passwords, repository_id).await?)
}
