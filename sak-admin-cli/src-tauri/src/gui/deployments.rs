//! the commands of the pages about deployments, each a thin call into core; what the window keeps
//! between them is in `state`

use crate::core::container::ContainerRuntime;
use crate::core::deployments::{
    DeploymentDefaults, DeploymentEvent, DeploymentManager, DeploymentRequest, DeploymentResponse,
    Detected, Intent, LocationResponse, PlanResponse, RootDomainResponse, completed_with, defaults,
};
use crate::core::error::SakadminError;
use crate::core::providers::{ProviderTokens, ProviderType};
use crate::gui::errors;
use crate::gui::state::{CheckedDeployment, LoadedSettings, RunningWork};
use sak_desktop_shared::response::ErrorResponse;
use std::collections::HashSet;
use std::sync::Mutex;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;
use url::Url;
use zeroize::Zeroizing;

/// the frontend urls of the deployments of the last list: the only urls `open_url` opens
#[derive(Default)]
pub struct FrontendUrls(Mutex<HashSet<String>>);

#[tauri::command]
pub fn deployment_defaults() -> DeploymentDefaults {
    defaults()
}

/// opens the frontend of a deployment in the browser of the system: only a url of the last list
/// of deployments. The page has no opener of its own
#[tauri::command]
pub fn open_url(
    app: AppHandle,
    known: State<'_, FrontendUrls>,
    url: String,
) -> Result<(), ErrorResponse> {
    let known = known
        .0
        .lock()
        .map_err(|e| ErrorResponse::failed(e.to_string()))?;
    let url = checked_url(&known, &url).map_err(ErrorResponse::failed)?;
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|error| ErrorResponse::failed(error.to_string()))
}

/// the url when it is one of `known` and an https url with a host and no control character
fn checked_url(known: &HashSet<String>, url: &str) -> Result<Url, String> {
    let refused = || format!("'{}' is no frontend of a deployment", url.escape_debug());
    if url.chars().any(char::is_control) || !known.contains(url) {
        return Err(refused());
    }
    let parsed = Url::parse(url).map_err(|_| refused())?;
    if parsed.scheme() != "https" || parsed.host_str().is_none_or(str::is_empty) {
        return Err(refused());
    }
    Ok(parsed)
}

/// checks a name when the user leaves its field; the message when the name is not valid
#[tauri::command]
pub fn check_name(name: String) -> Result<(), ErrorResponse> {
    crate::core::deployments::checked_name(&name)?;
    Ok(())
}

/// sends a test e-mail to `to` with the mail server of the form, from this machine, as the
/// deployment `name` will (`core::smtp`); the text for the user, or why the mail server refused it
#[tauri::command]
pub async fn send_test_mail(
    smtp: crate::core::deployments::Smtp,
    name: String,
    root_domain: String,
    to: String,
) -> Result<String, ErrorResponse> {
    let mail = crate::core::smtp::TestMail {
        name: &name,
        root_domain: &root_domain,
        to: &to,
    };
    Ok(crate::core::smtp::send_test(&smtp, &mail).await?)
}

#[tauri::command]
pub fn locations() -> Vec<LocationResponse> {
    crate::core::deployments::locations()
}

#[tauri::command]
pub async fn root_domains(
    manager: State<'_, DeploymentManager>,
    tokens: State<'_, ProviderTokens>,
    name: String,
) -> Result<Vec<RootDomainResponse>, ErrorResponse> {
    let tokens = tokens.tokens();
    manager
        .root_domains(tokens, &name)
        .await
        .map_err(ErrorResponse::failed)
}

/// the plan of a create, a config or a destroy; a config takes what it is not given from the
/// deployment, as the command line does. It is kept as a check is, so its apply (`apply_checked`)
/// applies what the page shows (DA-27)
#[tauri::command]
pub async fn plan_deployment(
    manager: State<'_, DeploymentManager>,
    tokens: State<'_, ProviderTokens>,
    container: State<'_, ContainerRuntime>,
    checked: State<'_, CheckedDeployment>,
    loaded: State<'_, LoadedSettings>,
    deployment: DeploymentRequest,
) -> Result<CheckResponse, ErrorResponse> {
    let number = checked.start();
    let tokens = tokens.tokens();
    let deployment = completed_config(&manager, tokens.clone(), &loaded, deployment).await?;
    let plan = manager.plan(tokens, &deployment, &container).await?;
    checked.done(number, deployment, plan.seen());
    Ok(CheckResponse {
        check: number,
        plan,
    })
}

/// a config of the form completed from the settings of the deployment; a create or destroy
/// as it is
async fn completed_config(
    manager: &DeploymentManager,
    tokens: Vec<(ProviderType, String)>,
    loaded: &LoadedSettings,
    deployment: DeploymentRequest,
) -> Result<DeploymentRequest, SakadminError> {
    match deployment.intent {
        Intent::Deploy => {
            let detected = settings_of(
                manager,
                tokens,
                loaded,
                &deployment.name,
                &deployment.password,
            )
            .await?;
            completed_with(deployment, &detected, "")
        }
        _ => Ok(deployment),
    }
}

/// the settings of the deployment and where they come from: the running deployment, else this
/// machine (`DeploymentManager::detected`). Read once when its page opens; the page shows them,
/// the check deploys with them and the config form is filled with them
#[tauri::command]
pub async fn deployment_settings(
    manager: State<'_, DeploymentManager>,
    tokens: State<'_, ProviderTokens>,
    loaded: State<'_, LoadedSettings>,
    name: String,
    // wiped when the command ends (SEC-24)
    password: Zeroizing<String>,
) -> Result<Detected, ErrorResponse> {
    let detected = manager.detected(tokens.tokens(), &name, &password).await?;
    loaded.set(&name, detected.clone());
    Ok(detected)
}

/// the settings read when the page of `name` opened, read now when it was not
async fn settings_of(
    manager: &DeploymentManager,
    tokens: Vec<(ProviderType, String)>,
    loaded: &LoadedSettings,
    name: &str,
    password: &str,
) -> Result<Detected, SakadminError> {
    if let Some(detected) = loaded.get(name) {
        return Ok(detected);
    }
    let detected = manager.detected(tokens, name, password).await?;
    loaded.set(name, detected.clone());
    Ok(detected)
}

/// the plan of a check or of the plan of a form, and its number, which the apply names
#[derive(serde::Serialize)]
pub struct CheckResponse {
    check: u64,
    #[serde(flatten)]
    plan: PlanResponse,
}

/// the check of the page of a deployment (`DeploymentManager::check`); the deploy it planned is
/// kept for `apply_checked`, so a deploy applies what was checked
#[tauri::command]
pub async fn check_deployment(
    manager: State<'_, DeploymentManager>,
    tokens: State<'_, ProviderTokens>,
    container: State<'_, ContainerRuntime>,
    checked: State<'_, CheckedDeployment>,
    loaded: State<'_, LoadedSettings>,
    name: String,
    // wiped when the command ends (SEC-24)
    password: Zeroizing<String>,
    location: Option<sak_cloud::hetzner::api::Location>,
) -> Result<CheckResponse, ErrorResponse> {
    let number = checked.start();
    let location = location.unwrap_or_else(default_location);
    let detected = settings_of(&manager, tokens.tokens(), &loaded, &name, &password).await?;
    let (deployment, plan) = manager
        .check(
            tokens.tokens(),
            &name,
            &password,
            location,
            &detected,
            &container,
        )
        .await?;
    checked.done(number, deployment, plan.seen());
    Ok(CheckResponse {
        check: number,
        plan,
    })
}

/// the location of a deployment that has no located resource left (no server, volume or
/// address): SAK_LOCATION, else nbg1, as on the command line. It counts only for what a deploy
/// creates or replaces
fn default_location() -> sak_cloud::hetzner::api::Location {
    std::env::var(crate::core::deployments::LOCATION_VARIABLE)
        .ok()
        .and_then(|value| {
            crate::core::deployments::LOCATIONS
                .iter()
                .find(|location| location.id.to_string() == value.trim())
                .map(|location| location.id)
        })
        .unwrap_or(sak_cloud::hetzner::api::Location::nbg1)
}

/// which check a deploy applies, forced or not
#[derive(serde::Deserialize)]
pub struct CheckedDeploy {
    check: u64,
    force: bool,
}

/// the apply of a check or a plan the page shows, a create, deploy or destroy; refused when it is
/// not the newest one, or when the plan is not what the page showed
#[tauri::command]
pub async fn apply_checked(
    manager: State<'_, DeploymentManager>,
    tokens: State<'_, ProviderTokens>,
    container: State<'_, ContainerRuntime>,
    running: State<'_, RunningWork>,
    checked: State<'_, CheckedDeployment>,
    deploy: CheckedDeploy,
    on_event: Channel<DeploymentEvent>,
) -> Result<(), ErrorResponse> {
    let CheckedDeploy { check, force } = deploy;
    let (deployment, seen) = checked.take(check).ok_or_else(errors::not_checked)?;
    let deployment = DeploymentRequest {
        force,
        ..deployment
    };
    // a progress event that cannot be sent is no reason to stop the apply
    let mut report = |event| {
        let _ = on_event.send(event);
    };
    // plans again and refuses when the plan is not what the page showed: the project changed
    // since the check
    let work = async {
        let prepared = manager.prepare(tokens.tokens(), &deployment).await?;
        let planned = manager.plan_prepared(prepared, &container).await?;
        if planned.plan.seen() != seen {
            return Err(errors::changed_since_check());
        }
        manager
            .apply(planned, &container, &mut report)
            .await
            .map_err(ErrorResponse::from)
    };
    running.run(work).await
}

/// stops the apply or the maintenance that runs: its requests to the provider end where they are,
/// the container of a provisioning or an ssh session is deleted. What was done stays, the plan of
/// the next deploy shows the rest
#[tauri::command]
pub fn cancel_apply(running: State<'_, RunningWork>) {
    running.cancel();
    // in order with the other commands and at once: what the user starts next is not stopped, the
    // runtime is not waited for (DA-53)
    crate::core::provision::begin_stop();
}

/// quits while a work runs, after the page asked: the work stops as cancel stops it (DA-29). The
/// window goes at once, sakadmin when the containers are removed or took too long
#[tauri::command]
pub fn quit_working(app: AppHandle, running: State<'_, RunningWork>) {
    running.close();
    crate::core::provision::begin_stop();
    for window in app.webview_windows().values() {
        let _ = window.hide();
    }
    std::thread::spawn(move || {
        crate::core::provision::wait_for_removals();
        app.exit(0);
    });
}

/// whether the password is the one of the deployment, asked while it is typed
#[tauri::command]
pub async fn check_deployment_password(
    manager: State<'_, DeploymentManager>,
    tokens: State<'_, ProviderTokens>,
    name: String,
    // wiped when the command ends (SEC-24)
    password: Zeroizing<String>,
) -> Result<(), ErrorResponse> {
    manager
        .check_password(tokens.tokens(), &name, &password)
        .await?;
    Ok(())
}

#[tauri::command]
pub async fn list_deployments(
    manager: State<'_, DeploymentManager>,
    tokens: State<'_, ProviderTokens>,
    frontend_urls: State<'_, FrontendUrls>,
) -> Result<Vec<DeploymentResponse>, ErrorResponse> {
    let tokens = tokens.tokens();
    let deployments = manager.list(tokens).await.map_err(ErrorResponse::failed)?;
    // the page can open the frontends of these deployments and no other url
    *frontend_urls
        .0
        .lock()
        .map_err(|e| ErrorResponse::failed(e.to_string()))? = deployments
        .iter()
        .filter_map(|deployment| deployment.frontend_url.clone())
        .collect();
    Ok(deployments)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deployment_without_a_location_is_checked_at_the_one_of_the_environment_else_nbg1() {
        use crate::core::deployments::LOCATION_VARIABLE;
        use sak_cloud::hetzner::api::Location;
        // SAFETY: nextest runs each test in a process of its own, nothing reads the variable
        // at the same time
        unsafe { std::env::remove_var(LOCATION_VARIABLE) };
        assert_eq!(default_location(), Location::nbg1);
        unsafe { std::env::set_var(LOCATION_VARIABLE, " hel1 ") };
        assert_eq!(default_location(), Location::hel1);
        // a location sakadmin does not offer counts as none
        unsafe { std::env::set_var(LOCATION_VARIABLE, "unknown") };
        assert_eq!(default_location(), Location::nbg1);
    }

    #[test]
    fn only_the_frontend_of_a_listed_deployment_reaches_the_browser() {
        let known: HashSet<String> = ["https://sak.alpha.pelle.io".to_string()].into();
        assert_eq!(
            checked_url(&known, "https://sak.alpha.pelle.io")
                .unwrap()
                .as_str(),
            "https://sak.alpha.pelle.io/"
        );
        for url in [
            // another https site, also of the same root domain
            "https://evil.example",
            "https://sak.beta.pelle.io",
            // the known one with something added, or another scheme
            "https://sak.alpha.pelle.io/x",
            "http://sak.alpha.pelle.io",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "",
        ] {
            assert!(checked_url(&known, url).is_err(), "{url}");
        }
        // a control character is refused even in a url that is known
        let with_newline: HashSet<String> = ["https://sak.alpha.pelle.io\n".to_string()].into();
        assert!(checked_url(&with_newline, "https://sak.alpha.pelle.io\n").is_err());
        // a known url that is no https url with a host is refused too
        let http: HashSet<String> = ["http://sak.alpha.pelle.io".to_string()].into();
        assert!(checked_url(&http, "http://sak.alpha.pelle.io").is_err());
    }
}
