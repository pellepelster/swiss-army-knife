//! a call of the api of the SAK instance with the session of the app, for the pages of a desktop
//! app: the body and the answer as json, the errors as the api gives them (API-1), in the language
//! of the app

use crate::session::SessionManager;
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// one error of the api: its code and its text in the language of the app
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorMessage {
    pub code: String,
    pub message: String,
}

/// why a call gave no answer; the page gets it as an `ErrorResponse`
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    /// no session, or the instance no longer takes it: the session is forgotten, the page shows the
    /// sign-in
    SignedOut,
    /// the instance refused the call with the errors of the api, e.g. of a field
    Refused {
        status: u16,
        errors: Vec<ApiErrorMessage>,
    },
    /// the instance did not answer, or not as expected
    Failed { message: String },
}

#[derive(Deserialize)]
struct ApiErrorResponse {
    errors: Vec<ApiErrorMessage>,
}

/// `method` of `path` below the api (e.g. `examples`) with `body`; an answer without a
/// body is null
pub async fn call(
    sessions: &SessionManager,
    method: reqwest::Method,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, ApiError> {
    let (session, request) = sessions.request(method, path)?;
    let request = request.header(
        reqwest::header::ACCEPT_LANGUAGE,
        rust_i18n::locale().to_string(),
    );
    let request = match body {
        Some(body) => request.json(body),
        None => request,
    };
    let response = request.send().await.map_err(failed)?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        // late, of a session before the current one: the page stays signed in. Never sent again by
        // itself, it may be another user's now
        return Err(match sessions.refused(session).await {
            true => ApiError::SignedOut,
            false => ApiError::Failed {
                message: t!("ui.login.signed_in_again").to_string(),
            },
        });
    }
    let body = crate::body::bytes(response, crate::body::API_JSON)
        .await
        .map_err(failed)?;
    if !status.is_success() {
        let errors = serde_json::from_slice::<ApiErrorResponse>(&body)
            .map(|answer| answer.errors)
            .unwrap_or_default();
        return Err(ApiError::Refused {
            status: status.as_u16(),
            errors,
        });
    }
    if body.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&body).map_err(|error| ApiError::Failed {
        message: error.to_string(),
    })
}

/// the most pages `all` asks for, 10 000 items: a user has some repositories and backup plans, a
/// few for each computer, and a list of the api has no more than such things. A server that
/// answers page after page beyond it gets an error, not a loop without end (SEC-61)
const MAX_PAGES: usize = 100;

/// every item of a list of the api (API-2), page by page, at most `MAX_PAGES`
pub async fn all(sessions: &SessionManager, path: &str) -> Result<Vec<Value>, ApiError> {
    const LIMIT: u64 = 100;
    let mut items = Vec::new();
    for _ in 0..MAX_PAGES {
        let separator = if path.contains('?') { '&' } else { '?' };
        let page = call(
            sessions,
            reqwest::Method::GET,
            &format!("{path}{separator}offset={}&limit={LIMIT}", items.len()),
            None,
        )
        .await?;
        let got = page["items"].as_array().cloned().unwrap_or_default();
        let total = page["pagination"]["total"].as_u64().unwrap_or(0);
        let empty = got.is_empty();
        items.extend(got);
        if empty || items.len() as u64 >= total {
            return Ok(items);
        }
    }
    Err(ApiError::Failed {
        message: t!("common.body.too_many_items", max = MAX_PAGES as u64 * LIMIT).to_string(),
    })
}

/// with its causes, so the user reads why the request failed (no name, no certificate, refused);
/// without the url, it names only the address the user typed anyway. Or the body was too large
fn failed(error: impl Into<crate::body::BodyError>) -> ApiError {
    ApiError::Failed {
        message: error.into().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Address;
    use crate::secrets::{Memory, Secrets};
    use crate::session::LOGIN_TIMEOUT;
    use std::sync::Arc;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// a session at a mock instance, taken up from the keychain of the tests
    async fn signed_in() -> (SessionManager, MockServer) {
        let (sessions, server, _) = signed_in_with().await;
        (sessions, server)
    }

    /// `signed_in` with its keychain, which has `token`
    async fn signed_in_with() -> (SessionManager, MockServer, Arc<Memory>) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/.well-known/sak.json"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({ "api": format!("{}/api/v1", server.uri()) }),
                ),
            )
            .mount(&server)
            .await;
        // the token `refused` is none of the instance, it says so late
        Mock::given(method("GET"))
            .and(path("/api/v1/auth/who-am-i"))
            .and(header("authorization", "Bearer refused"))
            .respond_with(ResponseTemplate::new(401).set_delay(LATE))
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/auth/who-am-i"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "username": "anna@example.org", "name": null, "expiresAt": null, "roles": ["user"]
            })))
            .mount(&server)
            .await;
        let secrets = Arc::new(Memory::default());
        let sessions = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
        take_up(&sessions, &server, &secrets, "token")
            .await
            .unwrap()
            .unwrap();
        (sessions, server, secrets)
    }

    const LATE: std::time::Duration = std::time::Duration::from_millis(500);

    fn address(server: &MockServer) -> Address {
        Address::parse_with(&server.uri(), true).unwrap()
    }

    fn keep(secrets: &Memory, server: &MockServer, token: &str) {
        let account = address(server).as_str().to_string();
        let mut tokens = secrets.tokens.lock().unwrap();
        tokens.insert(account, token.to_string());
    }

    fn kept(secrets: &Memory, server: &MockServer) -> Option<String> {
        let tokens = secrets.tokens.lock().unwrap();
        tokens.get(address(server).as_str()).cloned()
    }

    /// another session, of a `token` the keychain has then
    async fn take_up(
        sessions: &SessionManager,
        server: &MockServer,
        secrets: &Memory,
        token: &str,
    ) -> Result<Option<crate::session::User>, crate::session::RestoreError> {
        keep(secrets, server, token);
        sessions
            .restore(address(server), Some(format!("{}/api/v1/", server.uri())))
            .await
    }

    /// what `call` answers when the instance refuses its session late, after `meanwhile`
    async fn refused_late<F: Future<Output = ()>>(
        sessions: &SessionManager,
        server: &MockServer,
        meanwhile: F,
    ) -> Result<Value, ApiError> {
        Mock::given(method("GET"))
            .and(path("/api/v1/examples"))
            .respond_with(ResponseTemplate::new(401).set_delay(LATE))
            .mount(server)
            .await;
        let (answer, ()) = tokio::join!(
            call(sessions, reqwest::Method::GET, "examples", None),
            async {
                // once the request is sent
                while !server
                    .received_requests()
                    .await
                    .unwrap()
                    .iter()
                    .any(|request| request.url.path() == "/api/v1/examples")
                {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                meanwhile.await;
            }
        );
        answer
    }

    /// the token stays, and the page does not show the sign-in
    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_out_of_the_api_sends_nothing_and_signs_nobody_out() {
        let (sessions, server, secrets) = signed_in_with().await;
        let elsewhere = MockServer::start().await;
        for path in [format!("{}/api/v1/x", elsewhere.uri()), "/x".to_string()] {
            let before = server.received_requests().await.unwrap().len();
            let answer = call(&sessions, reqwest::Method::GET, &path, None).await;
            assert!(matches!(answer, Err(ApiError::Failed { .. })), "{answer:?}");
            assert_eq!(server.received_requests().await.unwrap().len(), before);
        }
        assert!(elsewhere.received_requests().await.unwrap().is_empty());
        assert!(sessions.user().is_some());
        assert_eq!(kept(&secrets, &server).as_deref(), Some("token"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_late_401_of_the_session_before_leaves_the_new_one_and_its_token() {
        let (sessions, server, secrets) = signed_in_with().await;
        let answer = refused_late(&sessions, &server, async {
            take_up(&sessions, &server, &secrets, "new").await.unwrap();
        })
        .await;
        // not signed out: the page would show the sign-in
        assert_eq!(
            answer,
            Err(ApiError::Failed {
                message: "You signed in again in the meantime. Try again.".to_string()
            })
        );
        assert!(sessions.user().is_some());
        assert_eq!(kept(&secrets, &server).as_deref(), Some("new"));
        // sent once, never again with the new session
        let sent = server.received_requests().await.unwrap();
        let calls = sent.iter().filter(|r| r.url.path() == "/api/v1/examples");
        assert_eq!(calls.count(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_late_401_while_a_sign_in_kept_its_token_already_leaves_the_token() {
        let (sessions, server, secrets) = signed_in_with().await;
        let answer = refused_late(&sessions, &server, async {
            // as a sign-in does before its session is the current one
            keep(&secrets, &server, "new");
        })
        .await;
        assert_eq!(answer, Err(ApiError::SignedOut));
        assert_eq!(sessions.user(), None);
        assert_eq!(kept(&secrets, &server).as_deref(), Some("new"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_late_401_after_a_sign_out_is_signed_out() {
        let (sessions, server, secrets) = signed_in_with().await;
        let answer = refused_late(&sessions, &server, async {
            sessions.logout().await.unwrap()
        })
        .await;
        assert_eq!(answer, Err(ApiError::SignedOut));
        assert_eq!(kept(&secrets, &server), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_start_whose_token_is_refused_late_leaves_the_one_kept_since() {
        let (sessions, server, secrets) = signed_in_with().await;
        let (restored, ()) =
            tokio::join!(take_up(&sessions, &server, &secrets, "refused"), async {
                tokio::time::sleep(LATE / 2).await;
                keep(&secrets, &server, "new");
            });
        assert_eq!(restored, Err(crate::session::RestoreError::Expired));
        assert_eq!(kept(&secrets, &server).as_deref(), Some("new"));
        // and the refused one goes when it is still there
        let restored = take_up(&sessions, &server, &secrets, "refused").await;
        assert_eq!(restored, Err(crate::session::RestoreError::Expired));
        assert_eq!(kept(&secrets, &server), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_sends_the_session_and_the_language_and_answers_the_json() {
        let (sessions, server) = signed_in().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/examples"))
            .and(header("authorization", "Bearer token"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({ "id": 7 })))
            .mount(&server)
            .await;
        let answer = call(
            &sessions,
            reqwest::Method::POST,
            "examples",
            Some(&serde_json::json!({ "name": "x" })),
        )
        .await;
        assert_eq!(answer, Ok(serde_json::json!({ "id": 7 })));
        let sent = server.received_requests().await.unwrap();
        let post = sent
            .iter()
            .find(|request| request.method == wiremock::http::Method::POST)
            .unwrap();
        assert!(post.headers.get("accept-language").is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refusal_has_the_errors_of_the_api() {
        let (sessions, server) = signed_in().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/examples"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "errors": [{ "code": "examples.invalid_name", "message": "A name has…" }]
            })))
            .mount(&server)
            .await;
        let answer = call(
            &sessions,
            reqwest::Method::POST,
            "examples",
            Some(&Value::Null),
        )
        .await;
        assert_eq!(
            answer,
            Err(ApiError::Refused {
                status: 400,
                errors: vec![ApiErrorMessage {
                    code: "examples.invalid_name".to_string(),
                    message: "A name has…".to_string()
                }]
            })
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_the_instance_no_longer_takes_signs_out() {
        let (sessions, server, secrets) = signed_in_with().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/examples"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        assert_eq!(
            call(&sessions, reqwest::Method::GET, "examples", None).await,
            Err(ApiError::SignedOut)
        );
        assert_eq!(sessions.user(), None);
        assert_eq!(kept(&secrets, &server), None);
        assert_eq!(
            call(&sessions, reqwest::Method::GET, "examples", None).await,
            Err(ApiError::SignedOut)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn all_reads_every_page() {
        let (sessions, server) = signed_in().await;
        for (offset, items) in [("0", vec![1, 2]), ("2", vec![3])] {
            Mock::given(method("GET"))
                .and(path("/api/v1/examples"))
                .and(query_param("offset", offset))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "items": items, "pagination": { "offset": 0, "limit": 100, "total": 3 }
                })))
                .mount(&server)
                .await;
        }
        let items = all(&sessions, "examples").await.unwrap();
        assert_eq!(
            items,
            vec![
                serde_json::json!(1),
                serde_json::json!(2),
                serde_json::json!(3)
            ]
        );
    }

    /// a server that answers each page with an item and a total it never reaches
    #[tokio::test(flavor = "multi_thread")]
    async fn all_asks_for_no_more_than_the_most_pages() {
        let (sessions, server) = signed_in().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/examples"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "items": [1], "pagination": { "offset": 0, "limit": 100, "total": u64::MAX }
            })))
            .mount(&server)
            .await;
        assert_eq!(
            all(&sessions, "examples").await,
            Err(ApiError::Failed {
                message: "The list has more than 10000 items. The app reads no more than that."
                    .to_string()
            })
        );
        let sent = server.received_requests().await.unwrap();
        let pages = sent.iter().filter(|r| r.url.path() == "/api/v1/examples");
        assert_eq!(pages.count(), MAX_PAGES);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_larger_than_the_limit_fails() {
        let (sessions, server) = signed_in().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/examples"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(vec![b' '; crate::body::API_JSON + 1]),
            )
            .mount(&server)
            .await;
        assert_eq!(
            call(&sessions, reqwest::Method::GET, "examples", None).await,
            Err(ApiError::Failed {
                message: "The answer is larger than 16384 KiB. The app reads no more than that."
                    .to_string()
            })
        );
    }
}
