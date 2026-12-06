//! how restic reaches a repository of the user: the REST backend of the instance below the origin
//! of the api of the session, with the token of the repository from the api as its login (BACKUP-2)

use crate::core::api::REPOSITORIES;
use crate::core::run::{RunError, failed};
use sak_desktop_shared::api;
use sak_desktop_shared::session::SessionManager;
use std::time::Duration;
use url::Url;

/// a repository of the user as restic reaches it
pub(crate) struct Access {
    pub id: u64,
    /// its REST backend, without a login
    pub base: Url,
    pub token: String,
}

impl Access {
    /// what the kept password of the repository is named by: the address of its REST backend
    pub fn account(&self) -> String {
        self.base.to_string()
    }

    /// what restic takes as the repository: the REST backend with the token as the password of the
    /// user named like the repository (BACKUP-2)
    pub fn url(&self) -> String {
        let mut url = self.base.clone();
        let _ = url.set_username(&self.id.to_string());
        let _ = url.set_password(Some(&self.token));
        format!("rest:{url}")
    }

    /// whether the repository has its config, so restic initialized it
    pub async fn initialized(&self) -> Result<bool, RunError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(failed)?;
        let response = client
            .head(self.base.join("config").map_err(failed)?)
            .basic_auth(self.id, Some(&self.token))
            .send()
            .await
            .map_err(|error| {
                failed(sak_desktop_shared::errors::with_causes(
                    &error.without_url(),
                ))
            })?;
        match response.status() {
            reqwest::StatusCode::OK => Ok(true),
            reqwest::StatusCode::NOT_FOUND => Ok(false),
            status => Err(failed(status)),
        }
    }
}

/// the repository `id` of the user, with its token from the api
pub(crate) async fn access(sessions: &SessionManager, id: u64) -> Result<Access, RunError> {
    let token = api::call(
        sessions,
        reqwest::Method::GET,
        &format!("{REPOSITORIES}/{id}/token"),
        None,
    )
    .await?;
    let token = token["token"]
        .as_str()
        .filter(|token| !token.is_empty())
        .ok_or_else(|| failed("the SAK instance answered no token of the repository"))?;
    Ok(Access {
        id,
        base: base(sessions, id)?,
        token: token.to_string(),
    })
}

/// the REST backend of the repository `id`, below the api of the session
pub(crate) fn base(sessions: &SessionManager, id: u64) -> Result<Url, RunError> {
    rest_base(&sessions.session_api().unwrap_or_default(), id).ok_or_else(|| failed("no api"))
}

/// the REST backend of a repository: below the origin of the api (SERVER-7)
fn rest_base(api: &str, repository: u64) -> Option<Url> {
    let api = Url::parse(api).ok()?;
    api.join(&format!("/restic/{repository}/")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repository_is_below_the_origin_of_the_api_with_the_token_as_its_password() {
        let base = rest_base("https://api.example.org/v1/", 7).unwrap();
        assert_eq!(base.as_str(), "https://api.example.org/restic/7/");
        let access = Access {
            id: 7,
            base,
            token: "tok-en_1".to_string(),
        };
        assert_eq!(
            access.url(),
            "rest:https://7:tok-en_1@api.example.org/restic/7/"
        );
        assert_eq!(access.account(), "https://api.example.org/restic/7/");
        // local:run: the dev server hands /restic on to the backend
        assert_eq!(
            rest_base("http://localhost:4200/api/v1/", 3)
                .unwrap()
                .as_str(),
            "http://localhost:4200/restic/3/"
        );
    }
}
