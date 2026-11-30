//! the part of the hetzner cloud api that the provisioners use: one `ResourceApi` per kind
//! with list, get, create, update, delete, and the actions of the kind; dns in `zones`

pub mod error;
pub mod firewalls;
pub mod model;
pub mod primary_ips;
pub mod resource;
pub mod servers;
pub mod ssh_keys;
pub mod volumes;
pub mod zones;

#[cfg(test)]
mod tests;

pub use error::{ApiError, ErrorCode};
pub use model::{Action, ActionStatus, ListQuery, Location, ServerType};
pub use resource::{HetznerResource, ResourceApi};

use error::ErrorResponse;
use model::{ActionResponse, ListPage};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::Future;
use std::time::Duration;
use tracing::{debug, info};

const API: &str = "https://api.hetzner.cloud/v1";

/// hetzner lists at most 50 items per page
const PAGE_SIZE: u32 = 50;

pub type Result<T> = std::result::Result<T, ApiError>;

/// the longest wait for the rate limit to reset
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);

/// how long to wait on a rate limit: until `RateLimit-Reset` (unix seconds) when hetzner says
/// it, at least `backoff`, at most `MAX_RATE_LIMIT_WAIT`
fn rate_limit_delay(response: &Response, backoff: Duration) -> Duration {
    let reset = response
        .headers()
        .get("ratelimit-reset")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|now| now.as_secs())
        .unwrap_or_default();
    reset
        .map(|reset| Duration::from_secs(reset.saturating_sub(now)))
        .unwrap_or_default()
        .max(backoff)
        .min(MAX_RATE_LIMIT_WAIT)
}

/// whether an error answer has the error code `code`; the answer is read for it, so it comes
/// back built again from what was read
async fn has_code(response: Response, code: ErrorCode) -> (Response, bool) {
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.bytes().await.unwrap_or_default();
    let found =
        serde_json::from_slice::<ErrorResponse>(&body).is_ok_and(|error| error.error.code == code);
    let mut rebuilt = http::Response::new(body);
    *rebuilt.status_mut() = status;
    *rebuilt.headers_mut() = headers;
    (Response::from(rebuilt), found)
}

/// how often to try again and how long to wait between the attempts, e.g. for a rate limited
/// request or a running action. The delay doubles up to `max_delay`. There is at least one
/// attempt
#[derive(Clone, Copy, Debug)]
pub struct Backoff {
    attempts: u32,
    initial_delay: Duration,
    max_delay: Duration,
}

impl Backoff {
    /// zero attempts are one
    pub const fn new(attempts: u32, initial_delay: Duration, max_delay: Duration) -> Self {
        Backoff {
            attempts: if attempts == 0 { 1 } else { attempts },
            initial_delay,
            max_delay,
        }
    }

    fn delay(&self, attempt: u32) -> Duration {
        let delay = self
            .initial_delay
            .saturating_mul(2u32.saturating_pow(attempt));
        delay.min(self.max_delay)
    }
}

pub struct HetznerApi {
    client: Client,
    base: String,
    token: String,
    /// for a request that failed for a moment (`send`)
    retry: Backoff,
    /// for a running action and for `wait_until`
    wait: Backoff,
    /// for a server that shuts down
    shutdown: Backoff,
}

impl HetznerApi {
    pub fn new(token: &str) -> Self {
        Self::with_base_url(token, API)
    }

    /// an api at another address, e.g. the mock api of the tests
    pub fn with_base_url(token: &str, base: &str) -> Self {
        let client = Client::builder()
            .user_agent(concat!("sak-cloud/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(60))
            .build()
            .expect("the http client has no configuration that can fail");
        HetznerApi {
            client,
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            retry: Backoff::new(5, Duration::from_secs(1), Duration::from_secs(10)),
            // about 10 minutes: a server with its volume and addresses can take minutes to go
            // when hetzner is busy
            wait: Backoff::new(120, Duration::from_secs(1), Duration::from_secs(5)),
            // about 2 minutes: systemd stops a service that does not end by itself after 90 seconds
            shutdown: Backoff::new(26, Duration::from_secs(1), Duration::from_secs(5)),
        }
    }

    pub fn with_retry(mut self, retry: Backoff) -> Self {
        self.retry = retry;
        self
    }

    pub fn with_wait(mut self, wait: Backoff) -> Self {
        self.wait = wait;
        self
    }

    pub fn with_shutdown(mut self, shutdown: Backoff) -> Self {
        self.shutdown = shutdown;
        self
    }

    pub fn ssh_keys(&self) -> ssh_keys::SshKeysApi<'_> {
        ResourceApi::new(self)
    }

    pub fn servers(&self) -> servers::ServersApi<'_> {
        ResourceApi::new(self)
    }

    pub fn firewalls(&self) -> firewalls::FirewallsApi<'_> {
        ResourceApi::new(self)
    }

    pub fn volumes(&self) -> volumes::VolumesApi<'_> {
        ResourceApi::new(self)
    }

    pub fn primary_ips(&self) -> primary_ips::PrimaryIpsApi<'_> {
        ResourceApi::new(self)
    }

    pub fn zones(&self) -> zones::ZonesApi<'_> {
        zones::ZonesApi { api: self }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base, path)
    }

    /// `None` for a 404
    pub(crate) async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(String, String)],
    ) -> Result<Option<T>> {
        let response = self
            .send(Method::GET, path, |request| request.query(query))
            .await?;
        self.handle_optional(path, response).await
    }

    pub(crate) async fn post<T: DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let response = self
            .send(Method::POST, path, |request| request.json(body))
            .await?;
        self.handle(path, response).await
    }

    /// a post without a body, e.g. an action like `poweron`
    pub(crate) async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let response = self.send(Method::POST, path, |request| request).await?;
        self.handle(path, response).await
    }

    pub(crate) async fn put<T: DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        let response = self
            .send(Method::PUT, path, |request| request.json(body))
            .await?;
        self.handle(path, response).await
    }

    /// `false` when there was nothing to delete
    pub(crate) async fn delete(&self, path: &str) -> Result<bool> {
        let response = self.send(Method::DELETE, path, |request| request).await?;
        match response.status() {
            status if status.is_success() => Ok(true),
            StatusCode::NOT_FOUND => Ok(false),
            _ => Err(self.error(path, response).await),
        }
    }

    /// a delete that the api answers with an action; `None` for a 404
    pub(crate) async fn delete_with_action(&self, path: &str) -> Result<Option<Action>> {
        let response = self.send(Method::DELETE, path, |request| request).await?;
        Ok(self
            .handle_optional::<ActionResponse>(path, response)
            .await?
            .map(|response| response.action))
    }

    /// every page of a list, following `next_page`
    pub(crate) async fn list_all<P: ListPage>(
        &self,
        path: &str,
        query: &ListQuery,
    ) -> Result<Vec<P::Item>> {
        let mut items = Vec::new();
        let mut page = 1;
        loop {
            let response: P = self
                .get(path, &query.params(page, PAGE_SIZE))
                .await?
                .ok_or_else(|| ApiError::Unexpected {
                    path: path.to_string(),
                    status: 404,
                    body: "a list endpoint answered not found".to_string(),
                })?;
            let (page_items, meta) = response.into_parts();
            items.extend(page_items);
            match meta.pagination.next_page {
                Some(next) if next > page => page = next,
                _ => return Ok(items),
            }
        }
    }

    /// polls `condition` with the wait backoff until it is true. For a state that the api
    /// gets to after an action ended, e.g. the volumes of a deleted server are detached
    pub(crate) async fn wait_until<F, Fut>(&self, what: &str, condition: F) -> Result<()>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<bool>>,
    {
        self.poll(&self.wait, what, condition).await
    }

    /// `wait_until` for a server that was asked to shut down, with a limit of its own
    pub(crate) async fn wait_for_shutdown<F, Fut>(&self, what: &str, condition: F) -> Result<()>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<bool>>,
    {
        self.poll(&self.shutdown, what, condition).await
    }

    async fn poll<F, Fut>(&self, wait: &Backoff, what: &str, mut condition: F) -> Result<()>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<bool>>,
    {
        for attempt in 0..wait.attempts {
            if condition().await? {
                return Ok(());
            }
            info!("waiting for {what}");
            tokio::time::sleep(wait.delay(attempt)).await;
        }
        Err(ApiError::Timeout {
            what: what.to_string(),
        })
    }

    /// polls the action at `<resource>/actions/<id>` until it ends; a failed action is an
    /// error
    pub(crate) async fn wait_for_action(&self, resource: &str, id: u64) -> Result<Action> {
        self.wait_for_action_at(format!("{resource}/actions/{id}"), id)
            .await
    }

    /// `wait_for_action` for actions of any resource, e.g. the attach of a volume that follows the
    /// create of a server
    pub(crate) async fn wait_for_any_actions(&self, actions: &[Action]) -> Result<()> {
        for action in actions {
            self.wait_for_action_at(format!("actions/{}", action.id), action.id)
                .await?;
        }
        Ok(())
    }

    async fn wait_for_action_at(&self, path: String, id: u64) -> Result<Action> {
        for attempt in 0..self.wait.attempts {
            let action = self
                .get::<ActionResponse>(&path, &[])
                .await?
                .ok_or_else(|| ApiError::Unexpected {
                    path: path.clone(),
                    status: 404,
                    body: "the action is gone".to_string(),
                })?
                .action;

            match action.status {
                ActionStatus::Success => return Ok(action),
                ActionStatus::Error => {
                    return Err(ApiError::ActionFailed {
                        id,
                        command: action.command,
                        message: action
                            .error
                            .map(|error| format!("{} ({})", error.message, error.code))
                            .unwrap_or_default(),
                    });
                }
                ActionStatus::Running => {
                    info!("waiting for '{}' ({}%)", action.command, action.progress);
                    if attempt + 1 < self.wait.attempts {
                        tokio::time::sleep(self.wait.delay(attempt)).await;
                    } else {
                        return Err(ApiError::ActionTimeout {
                            id,
                            command: action.command,
                        });
                    }
                }
            }
        }
        unreachable!("the wait has at least one attempt")
    }

    /// sends the request, and again after a delay when it failed for a moment: every request on
    /// a rate limit (429, until `RateLimit-Reset`) and on a resource locked by a running action
    /// (423, 409 `conflict`); an idempotent one also on a connection error, a timeout and a 5xx.
    /// A POST is not sent again then: hetzner may have taken it and would create a resource twice.
    /// `build` adds the query or the body
    async fn send(
        &self,
        method: Method,
        path: &str,
        build: impl FnOnce(RequestBuilder) -> RequestBuilder,
    ) -> Result<Response> {
        let idempotent = matches!(
            method,
            Method::GET | Method::PUT | Method::DELETE | Method::HEAD
        );
        let request = build(self.client.request(method, self.url(path))).bearer_auth(&self.token);
        for attempt in 0..self.retry.attempts {
            let last = attempt + 1 == self.retry.attempts;
            let attempt_request = request
                .try_clone()
                .expect("the requests have no stream bodies");
            debug!("{path}");
            let response = match attempt_request.send().await {
                Ok(response) => response,
                Err(source) if idempotent && !last && !source.is_builder() => {
                    info!("{path} failed ({source}), sending it again");
                    tokio::time::sleep(self.retry.delay(attempt)).await;
                    continue;
                }
                Err(source) => {
                    return Err(ApiError::Request {
                        path: path.to_string(),
                        source,
                    });
                }
            };
            let status = response.status();
            let (response, delay) = if status == StatusCode::TOO_MANY_REQUESTS {
                let delay = rate_limit_delay(&response, self.retry.delay(attempt));
                (response, Some(delay))
            } else if status == StatusCode::LOCKED || (idempotent && status.is_server_error()) {
                (response, Some(self.retry.delay(attempt)))
            } else if status == StatusCode::CONFLICT {
                let (response, conflict) = has_code(response, ErrorCode::Conflict).await;
                (response, conflict.then(|| self.retry.delay(attempt)))
            } else {
                (response, None)
            };
            match delay {
                Some(delay) if !last => {
                    info!("{path} answered {status}, sending it again");
                    tokio::time::sleep(delay).await;
                }
                _ => return Ok(response),
            }
        }
        unreachable!("the retry has at least one attempt")
    }

    async fn handle<T: DeserializeOwned>(&self, path: &str, response: Response) -> Result<T> {
        if response.status().is_success() {
            return response.json().await.map_err(|source| ApiError::Request {
                path: path.to_string(),
                source,
            });
        }
        Err(self.error(path, response).await)
    }

    async fn handle_optional<T: DeserializeOwned>(
        &self,
        path: &str,
        response: Response,
    ) -> Result<Option<T>> {
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        self.handle(path, response).await.map(Some)
    }

    async fn error(&self, path: &str, response: Response) -> ApiError {
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        match serde_json::from_str::<ErrorResponse>(&body) {
            Ok(error) => ApiError::Api {
                path: path.to_string(),
                code: error.error.code,
                message: error.error.message,
            },
            Err(_) => ApiError::Unexpected {
                path: path.to_string(),
                status,
                body,
            },
        }
    }
}
