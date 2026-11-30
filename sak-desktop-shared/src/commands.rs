//! the tauri commands of the window of a desktop app around the update and the checks, which know
//! no tauri; the ones of the sign-in are in `window`. An app lists them in its `generate_handler!`

use crate::checks::CheckEvent;
use crate::response::{ErrorResponse, codes};
use crate::update::{self, App, UpdateResponse, VersionResponse};
use rust_i18n::t;
use serde::Serialize;

/// the commands of the footer of the window (ui/update.js), for the `App` the window manages; the
/// footer asks github only when the user clicks, its button names github first. The restart after
/// an install is the app's own command `restart`: it knows what must not be stopped
#[tauri::command]
pub fn version(app: tauri::State<'_, App>) -> VersionResponse {
    update::version_of(&app)
}

#[tauri::command]
pub async fn check_update(app: tauri::State<'_, App>) -> Result<UpdateResponse, ErrorResponse> {
    update::check_response(&app)
        .await
        .map_err(|text| ErrorResponse::new(codes::UPDATE_FAILED, text))
}

#[tauri::command]
pub async fn install_update(app: tauri::State<'_, App>) -> Result<UpdateResponse, ErrorResponse> {
    update::install_response(&app)
        .await
        .map_err(|text| ErrorResponse::new(codes::UPDATE_FAILED, text))
}

/// the quit of the splash screen: exit code 1 after a check failed, else 0
#[tauri::command]
pub fn quit(app: tauri::AppHandle, failed: bool) {
    app.exit(if failed { 1 } else { 0 });
}

/// an event of the checks to the splash screen of the window
pub fn send<N: Serialize + Clone>(
    on_event: &tauri::ipc::Channel<CheckEvent<N>>,
    event: CheckEvent<N>,
) -> Result<(), String> {
    on_event
        .send(event)
        .map_err(|e| t!("common.checks.splash_not_updated", error = e.to_string()).to_string())
}
