//! the checks of core on the splash screen: each event goes to the splash screen, what the checks
//! find goes into the state of the window. A failure shows on the splash screen, in the row of its
//! check or, when no check failed, as the error of the command; then the user can only quit (the
//! command `quit` of sak_desktop_shared::checks)

use crate::core::checks::{self, CheckEvent, Next, ProviderTokensCheck};
use crate::core::container::ContainerRuntime;
use crate::core::providers::ProviderTokens;
use rust_i18n::t;
use sak_desktop_shared::commands::send;
use sak_desktop_shared::response::ErrorResponse;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};

#[tauri::command]
pub async fn run_checks(
    app: AppHandle,
    on_event: Channel<CheckEvent>,
) -> Result<(), ErrorResponse> {
    let channel = on_event.clone();
    let found = checks::run_all(ProviderTokensCheck::from_environment(), move |event| {
        send(&channel, event)
    })
    .await
    .inspect_err(|text| eprintln!("{text}"))
    .map_err(ErrorResponse::failed)?;
    for error in &found.not_cleaned {
        eprintln!(
            "{}",
            t!("common.checks.container_runtime.not_cleaned", error = error)
        );
    }
    if let Some(runtime) = found.runtime {
        app.state::<ContainerRuntime>().set(runtime);
    }
    let tokens = app.state::<ProviderTokens>();
    for (provider, token) in &found.tokens {
        tokens
            .add_found(*provider, token)
            .map_err(ErrorResponse::failed)?;
    }
    let next = if tokens.is_empty() {
        Next::Providers
    } else {
        Next::Ready
    };
    send(&on_event, CheckEvent::Finished { next }).map_err(ErrorResponse::failed)
}
