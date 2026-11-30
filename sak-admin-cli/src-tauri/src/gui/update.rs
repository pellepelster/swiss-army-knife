//! the restart of sakadmin after an update. The version in the footer and the update itself are the
//! commands of sak_desktop_shared::update, for `core::APP`

use crate::gui::errors;
use crate::gui::state::RunningWork;
use sak_desktop_shared::response::ErrorResponse;
use tauri::{AppHandle, State};

/// starts sakadmin again, the binary it was started from, which an install replaced. Refused while a
/// deployment is changed, a restart would stop it halfway; a provisioning left is stopped first
#[tauri::command]
pub async fn restart(app: AppHandle, running: State<'_, RunningWork>) -> Result<(), ErrorResponse> {
    if !running.close_unless_running() {
        return Err(errors::restart_refused());
    }
    // not on the main thread, a runtime that does not answer would hold up the window. The exit
    // handler runs too then and stops again, which does not wait a second time
    let _ = tauri::async_runtime::spawn_blocking(crate::core::provision::stop_runs).await;
    app.restart()
}
