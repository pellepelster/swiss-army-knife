//! the repositories and the backup plans of the user on the instance (BACKUP-1 to BACKUP-7), through
//! its api with the session of the app, and the host name of this computer. The token of a
//! repository is read only where restic needs it (restic.rs)

use sak_desktop_shared::api::{self, ApiError};
use sak_desktop_shared::session::SessionManager;
use serde_json::{Value, json};

/// the paths of the api of the repositories and the backup plans
pub(crate) const REPOSITORIES: &str = "restic/repositories";
pub(crate) const PLANS: &str = "restic/plans";

/// the host name of this computer: a backup plan of another one is shown, not changed (BACKUP-5)
pub fn host() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}

/// the repositories of the user, by name, without their tokens
pub async fn repositories(sessions: &SessionManager) -> Result<Vec<Value>, ApiError> {
    api::all(sessions, REPOSITORIES).await
}

pub async fn create_repository(
    sessions: &SessionManager,
    description: &str,
) -> Result<Value, ApiError> {
    api::call(
        sessions,
        reqwest::Method::POST,
        REPOSITORIES,
        Some(&json!({ "description": description })),
    )
    .await
}

/// the backup plans of the user, of every computer, by name
pub async fn plans(sessions: &SessionManager) -> Result<Vec<Value>, ApiError> {
    api::all(sessions, PLANS).await
}

/// the backup plan `id`
pub(crate) async fn plan(sessions: &SessionManager, id: u64) -> Result<Value, ApiError> {
    api::call(
        sessions,
        reqwest::Method::GET,
        &format!("{PLANS}/{id}"),
        None,
    )
    .await
}

/// `method` of `path` with `body`
pub(crate) async fn send(
    sessions: &SessionManager,
    method: reqwest::Method,
    path: &str,
    body: &Value,
) -> Result<Value, ApiError> {
    api::call(sessions, method, path, Some(body)).await
}

/// this computer when `plan`, as the instance answers it, is one of it, else the host name of the
/// other one: the app changes, deletes and runs only the backup plans of this computer (BACKUP-5)
pub(crate) fn own_host(plan: &Value) -> Result<String, String> {
    let host = host();
    match plan["host"].as_str().unwrap_or_default() {
        of_plan if of_plan == host => Ok(host),
        other => Err(other.to_string()),
    }
}

/// deletes what is at `path`
pub(crate) async fn delete(sessions: &SessionManager, path: &str) -> Result<(), ApiError> {
    api::call(sessions, reqwest::Method::DELETE, path, None)
        .await
        .map(|_| ())
}

/// a soft delete of a repository of the user with its backup plans (BACKUP-9)
pub async fn delete_repository(sessions: &SessionManager, id: u64) -> Result<(), ApiError> {
    delete(sessions, &format!("{REPOSITORIES}/{id}")).await
}

/// the item of `path` (repositories or plans) of the name; none when the user has none of it
pub async fn by_name(
    sessions: &SessionManager,
    path: &str,
    name: &str,
) -> Result<Option<Value>, ApiError> {
    Ok(api::all(sessions, path)
        .await?
        .into_iter()
        .find(|each| each["name"].as_str() == Some(name)))
}
