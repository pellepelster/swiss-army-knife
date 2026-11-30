//! the sign-in of a desktop app at a SAK instance through the browser (SECURITY-4): the app
//! listens on `127.0.0.1` for one request, opens `<address>/connect-desktop` with its port, a
//! random state and the pkce challenge of a verifier only it knows. The web app signs the user in,
//! asks to confirm and sends the browser to `http://127.0.0.1:<port>/callback` with a connect
//! token, which the app exchanges with the verifier for a session. The session is kept in memory
//! only, a sign-out forgets it

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

use crate::address::{Address, secure};
use crate::api::ApiError;
use crate::encoding::random_base64;
use crate::loopback::{Pages, START_PATH, wait};
use crate::secrets::{OnFailure, Secrets};
use rust_i18n::t;
use zeroize::Zeroizing;

/// how long a sign-in waits for the browser: long enough for a login link by e-mail
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// how long a request to the instance may take
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// who is signed in, as `GET <api>/auth/who-am-i` answers: `admin` for the admin password, else
/// the e-mail address, and the name an admin gave the user
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub username: String,
    pub name: Option<String>,
    pub expires_at: Option<String>,
    pub roles: Vec<String>,
}

/// why a sign-in did not end with a session
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginError {
    /// the address is no address of a SAK instance (`Address::parse`)
    InvalidAddress,
    /// no SAK instance answers at the address: it names no api (SERVER-6)
    NoInstance,
    /// the app could not listen on the loopback
    Listener(String),
    /// the system gave no random bytes
    Random(String),
    /// the browser did not open
    Browser(String),
    /// the user cancelled, in the app or in the browser
    Cancelled,
    /// the browser did not come back within the timeout
    TimedOut,
    /// the instance refused the token: expired, used, or the user may no longer sign in
    Refused,
    /// only programs of other users of the machine asked, e.g. a proxy of the system: the browser
    /// of the user never reached the app
    OtherUser,
    /// the start page was asked for twice: another program may have the state, the sign-in ends
    Interfered,
    /// the instance did not answer as expected
    Failed(String),
}

impl LoginError {
    /// the name of the error, e.g. the last part of the key of its text
    pub fn kind(&self) -> &'static str {
        match self {
            LoginError::InvalidAddress => "invalid_address",
            LoginError::NoInstance => "no_instance",
            LoginError::Listener(_) => "listener",
            LoginError::Random(_) => "random",
            LoginError::Browser(_) => "browser",
            LoginError::Cancelled => "cancelled",
            LoginError::TimedOut => "timed_out",
            LoginError::Refused => "refused",
            LoginError::Interfered => "interfered",
            LoginError::OtherUser => "other_user",
            LoginError::Failed(_) => "failed",
        }
    }

    /// what the system said, for the errors that have it
    pub fn detail(&self) -> Option<&str> {
        match self {
            LoginError::Listener(detail)
            | LoginError::Random(detail)
            | LoginError::Browser(detail)
            | LoginError::Failed(detail) => Some(detail),
            _ => None,
        }
    }
}

/// why a session kept in the keychain was not taken up again
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreError {
    /// the instance refused it: it expired, or the user may no longer sign in; it is forgotten
    Expired,
    /// the instance did not answer; the session stays for the next start
    Unreachable,
    /// the address names another api than at the sign-in; the session is not sent to it
    Changed,
}

impl RestoreError {
    /// the name of the error, e.g. the last part of the key of its text
    pub fn kind(&self) -> &'static str {
        match self {
            RestoreError::Expired => "expired",
            RestoreError::Unreachable => "unreachable",
            RestoreError::Changed => "changed",
        }
    }
}

/// which session a request is of; each one that is taken up or signed in has its own
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionId(u64);

/// the id of the next session of this process
static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

impl SessionId {
    fn next() -> Self {
        SessionId(NEXT_SESSION.fetch_add(1, Ordering::Relaxed))
    }
}

/// a session at a SAK instance; no Debug, it holds the session token
struct Session {
    id: SessionId,
    address: Address,
    /// the api the address names (SERVER-6), with a trailing slash
    api: Url,
    /// wiped when the session goes (SEC-36)
    token: Zeroizing<String>,
    user: User,
}

/// the session of the desktop app at its SAK instance: the one place it is started, kept and
/// forgotten. Its token is kept in `secrets` too, by the address of the instance, so a start of
/// the app takes it up again (`restore`); one that can not be kept there, checked, is in memory only
pub struct SessionManager {
    session: Mutex<Option<Session>>,
    /// the cancel flag of the sign-in that waits for the browser
    pending: Mutex<Option<Arc<AtomicBool>>>,
    timeout: Duration,
    client: reqwest::Client,
    /// none keeps the session in memory only
    secrets: Option<Secrets>,
    /// whether the url the browser is started with has a secret (`START_SECRET`)
    start_secret: bool,
}

/// the url the browser is started with has a secret of its sign-in off linux. The url is an
/// argument of a process there (`/usr/bin/open` on macOS, the browser on windows), and both show the
/// arguments of a process to its user and an admin only, so no program of another user of the
/// machine gets the state or ends the sign-in (SECURITY-4). On linux every user reads the arguments
/// of a process (/proc/<pid>/cmdline): the url has none, and the app takes the connections of its own
/// user only (`peer_user`)
const START_SECRET: bool = !cfg!(target_os = "linux");

impl Default for SessionManager {
    fn default() -> Self {
        SessionManager::with_timeout(LOGIN_TIMEOUT)
    }
}

impl SessionManager {
    pub fn new(secrets: Secrets, timeout: Duration) -> Self {
        SessionManager {
            secrets: Some(secrets),
            ..SessionManager::with_timeout(timeout)
        }
    }

    /// a session in memory only
    fn with_timeout(timeout: Duration) -> Self {
        SessionManager {
            session: Mutex::new(None),
            pending: Mutex::new(None),
            timeout,
            client: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                // an answer that leads elsewhere is no answer: nothing of a sign-in follows it
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("a client of reqwest"),
            secrets: None,
            start_secret: START_SECRET,
        }
    }

    /// a sign-in with or without the secret in the url of the browser, whatever the system
    #[cfg(test)]
    fn with_start_secret(self, start_secret: bool) -> Self {
        SessionManager {
            start_secret,
            ..self
        }
    }

    /// takes up the session the keychain has of `address`, checked with the instance: none when
    /// the keychain has none or fails. `api` is the api of the sign-in (`session_api`): the token
    /// goes to this api only, never to another one the address names since, and nowhere without it
    pub async fn restore(
        &self,
        address: Address,
        api: Option<String>,
    ) -> Result<Option<User>, RestoreError> {
        let Some(known) = api else {
            return Ok(None);
        };
        let Some(secrets) = &self.secrets else {
            return Ok(None);
        };
        let token = secrets.read(address.as_str()).await;
        let Some(token) = token.unwrap_or_else(|error| {
            keychain_failed(&error);
            None
        }) else {
            return Ok(None);
        };
        let api = self
            .api(&address)
            .await
            .map_err(|_| RestoreError::Unreachable)?;
        if api.as_str() != known {
            return Err(RestoreError::Changed);
        }
        match self.take_up(address.clone(), api, token.clone()).await {
            Err(RestoreError::Expired) => {
                self.forget_token(&address, token).await;
                Err(RestoreError::Expired)
            }
            taken => taken.map(Some),
        }
    }

    /// takes up the session of `token` at `address`, e.g. one a script was given (`sakbackup` with
    /// SAK_BACKUP_SESSION_TOKEN): checked with the instance, never kept in the keychain
    pub async fn use_token(&self, address: Address, token: String) -> Result<User, RestoreError> {
        let api = self
            .api(&address)
            .await
            .map_err(|_| RestoreError::Unreachable)?;
        self.take_up(address, api, Zeroizing::new(token)).await
    }

    /// the session of `token` once `who-am-i` of `api` takes it
    async fn take_up(
        &self,
        address: Address,
        api: Url,
        token: Zeroizing<String>,
    ) -> Result<User, RestoreError> {
        let response = self
            .client
            .get(
                api.join("auth/who-am-i")
                    .map_err(|_| RestoreError::Unreachable)?,
            )
            .bearer_auth(token.as_str())
            .send()
            .await
            .map_err(unreachable)?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(RestoreError::Expired);
        }
        let user = response
            .error_for_status()
            .map_err(unreachable)?
            .json::<User>()
            .await
            .map_err(unreachable)?;
        *self.session.lock().unwrap() = Some(Session {
            id: SessionId::next(),
            address,
            api,
            token,
            user: user.clone(),
        });
        Ok(user)
    }

    /// removes the session the keychain has of `address`, e.g. of an instance no longer known
    pub async fn forget(&self, address: &Address) {
        if let Some(secrets) = &self.secrets
            && let Err(error) = secrets.remove(address.as_str()).await
        {
            keychain_failed(&error);
        }
    }

    /// removes the token the instance refused from the keychain, never another one: a sign-in keeps
    /// its token there before its session is the current one
    async fn forget_token(&self, address: &Address, token: Zeroizing<String>) {
        if let Some(secrets) = &self.secrets
            && let Err(error) = secrets.remove_if(address.as_str(), token).await
        {
            keychain_failed(&error);
        }
    }

    /// signs in at `address` through the browser, which `open` opens on the url it is given (the
    /// start page of the app on the loopback, which leads the browser on to the instance); its
    /// second argument is the code the app shows, the page shows the same (`connect_code`). A
    /// sign-in that still waits is cancelled; the session replaces the one before
    pub async fn login(
        &self,
        address: Address,
        pages: Pages,
        open: impl FnOnce(&str, &str) -> Result<(), String>,
    ) -> Result<User, LoginError> {
        self.sign_in(address, pages, open)
            .await
            .map(|(user, _)| user)
    }

    /// `login` with the api of the session it made, for what is remembered of it: read from the
    /// sign-in itself, a sign-out right after it can not leave an empty one (DA-43)
    pub async fn sign_in(
        &self,
        address: Address,
        pages: Pages,
        open: impl FnOnce(&str, &str) -> Result<(), String>,
    ) -> Result<(User, String), LoginError> {
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(older) = self.pending.lock().unwrap().replace(cancel.clone()) {
            older.store(true, Ordering::SeqCst);
        }
        let result = self.login_with(address, pages, open, cancel.clone()).await;
        let mut pending = self.pending.lock().unwrap();
        if pending
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &cancel))
        {
            *pending = None;
        }
        result
    }

    async fn login_with(
        &self,
        address: Address,
        pages: Pages,
        open: impl FnOnce(&str, &str) -> Result<(), String>,
        cancel: Arc<AtomicBool>,
    ) -> Result<(User, String), LoginError> {
        let server = tiny_http::Server::http("127.0.0.1:0")
            .map_err(|error| LoginError::Listener(error.to_string()))?;
        let port = server
            .server_addr()
            .to_ip()
            .map(|address| address.port())
            .ok_or_else(|| LoginError::Listener("no port".to_string()))?;
        // a wrong address fails before the browser opens
        let api = self.api(&address).await?;
        let verifier = random_base64::<32>().map_err(LoginError::Random)?;
        let state = random_base64::<16>().map_err(LoginError::Random)?;
        let challenge = pkce_challenge(&verifier);
        // the state is in the redirect of the first request of the start page, never in the url
        // the browser is started with; that one has a secret of its own where only the browser of
        // the user learns it (START_SECRET)
        let start = start_url(&address, port, &state, &challenge);
        let start_path = if self.start_secret {
            format!(
                "{START_PATH}/{}",
                random_base64::<16>().map_err(LoginError::Random)?
            )
        } else {
            START_PATH.to_string()
        };
        open(
            &format!("http://127.0.0.1:{port}{start_path}"),
            &connect_code(&challenge),
        )
        .map_err(LoginError::Browser)?;

        let timeout = self.timeout;
        let waiting = cancel.clone();
        let token = tokio::task::spawn_blocking(move || {
            wait(
                &server,
                &start,
                &start_path,
                &state,
                &pages,
                &waiting,
                timeout,
            )
        })
        .await
        .map_err(|error| LoginError::Failed(error.to_string()))??;

        // a cancel or a sign-out while the token is exchanged and the user asked for ends it too: no
        // session and nothing in the keychain appear after it (DA-43)
        let cancelled = || cancel.load(Ordering::SeqCst);
        let session_token = Zeroizing::new(self.exchange(&api, &token, &verifier).await?);
        if cancelled() {
            return Err(LoginError::Cancelled);
        }
        let user = self.who_am_i(&api, &session_token).await?;
        if cancelled() {
            return Err(LoginError::Cancelled);
        }
        if let Some(secrets) = &self.secrets {
            // a new entry is `SAK <address>`, the address as the glossary has it, without the last /
            let name = format!("SAK {}", address.as_str().trim_end_matches('/'));
            secrets.name(address.as_str(), &name);
            // never the token of the sign-in before: the next start would sign in its user
            let stored = secrets
                .store(address.as_str(), session_token.clone(), OnFailure::Remove)
                .await;
            if let Err(error) = stored {
                keychain_failed(error.cause());
            }
        }
        {
            // the check and the session under one lock: a sign-out that comes after sees the session
            // and removes it, one that came before is seen here
            let mut session = self.session.lock().unwrap();
            if !cancelled() {
                let signed_in = (user.clone(), api.to_string());
                *session = Some(Session {
                    id: SessionId::next(),
                    address,
                    api,
                    token: session_token,
                    user,
                });
                return Ok(signed_in);
            }
        }
        // stopped while the token went to the keychain: it goes again
        self.forget(&address).await;
        Err(LoginError::Cancelled)
    }

    /// stops the sign-in that waits for the browser
    pub fn cancel(&self) {
        if let Some(pending) = self.pending.lock().unwrap().take() {
            pending.store(true, Ordering::SeqCst);
        }
    }

    /// forgets the session, in memory and in the keychain, and stops a sign-in that waits
    pub async fn logout(&self) {
        self.cancel();
        let session = self.session.lock().unwrap().take();
        if let Some(session) = session {
            self.forget(&session.address).await;
        }
    }

    /// the instance refused a request of the session `id` (401): it is forgotten, in memory and in
    /// the keychain, when it is still the current one. A sign-in that waits goes on, and a session
    /// made since stays (DA-44). True when the app is signed out then, false when it has another
    /// session
    pub async fn refused(&self, id: SessionId) -> bool {
        let ended = {
            let mut session = self.session.lock().unwrap();
            if session.as_ref().is_some_and(|current| current.id == id) {
                session.take()
            } else {
                None
            }
        };
        if let Some(ended) = ended {
            self.forget_token(&ended.address, ended.token).await;
        }
        // a sign-in may have ended meanwhile
        self.session.lock().unwrap().is_none()
    }

    /// who is signed in, none before a sign-in and after the sign-out
    pub fn user(&self) -> Option<User> {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .map(|session| session.user.clone())
    }

    /// the api of the session, as the address named it at the sign-in; `restore` takes it
    pub fn session_api(&self) -> Option<String> {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .map(|session| session.api.to_string())
    }

    /// the address of the instance of the session
    pub fn address(&self) -> Option<Address> {
        self.session
            .lock()
            .unwrap()
            .as_ref()
            .map(|session| session.address.clone())
    }

    /// a request of the session to `path` below the api (e.g. `auth/who-am-i`), with its session
    /// token, and which session that is, for `refused`. `SignedOut` without a session; a path that
    /// leads out of the api (`below`) is another error: the token goes nowhere else, and the user
    /// is still signed in
    pub fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<(SessionId, reqwest::RequestBuilder), ApiError> {
        let session = self.session.lock().unwrap();
        let session = session.as_ref().ok_or(ApiError::SignedOut)?;
        let url = below(&session.api, path).ok_or_else(|| ApiError::Failed {
            message: "a request out of the api of the SAK instance was not sent".to_string(),
        })?;
        let request = self
            .client
            .request(method, url)
            .bearer_auth(session.token.as_str());
        Ok((session.id, request))
    }

    /// the api of the address, from its `/.well-known/sak.json` (SERVER-6); https only, http too
    /// for an address on the loopback
    async fn api(&self, address: &Address) -> Result<Url, LoginError> {
        #[derive(Deserialize)]
        struct WellKnown {
            api: String,
        }
        let announced = self
            .client
            .get(address.join(".well-known/sak.json"))
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .map_err(no_instance)?
            .json::<WellKnown>()
            .await
            .map_err(no_instance)?;
        let mut api = Url::parse(announced.api.trim()).map_err(|_| LoginError::NoInstance)?;
        if !secure(&api, address.http()) || api.host().is_none() {
            return Err(LoginError::NoInstance);
        }
        if !api.path().ends_with('/') {
            let path = format!("{}/", api.path());
            api.set_path(&path);
        }
        Ok(api)
    }

    async fn exchange(&self, api: &Url, token: &str, verifier: &str) -> Result<String, LoginError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ExchangeResponse {
            session_token: String,
        }
        let response = self
            .client
            .post(
                api.join("auth/login/connect")
                    .map_err(|error| LoginError::Failed(error.to_string()))?,
            )
            .json(&serde_json::json!({ "token": token, "verifier": verifier }))
            .send()
            .await
            .map_err(failed)?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(LoginError::Refused);
        }
        let response = response.error_for_status().map_err(failed)?;
        Ok(response
            .json::<ExchangeResponse>()
            .await
            .map_err(failed)?
            .session_token)
    }

    async fn who_am_i(&self, api: &Url, session_token: &str) -> Result<User, LoginError> {
        self.client
            .get(
                api.join("auth/who-am-i")
                    .map_err(|error| LoginError::Failed(error.to_string()))?,
            )
            .bearer_auth(session_token)
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .map_err(failed)?
            .json::<User>()
            .await
            .map_err(failed)
    }
}

/// a line for who looks for it, never the token: the sign-in goes on without the keychain
fn keychain_failed(error: &str) {
    eprintln!("the keychain failed, the session is kept in memory only: {error}");
}

fn failed(error: reqwest::Error) -> LoginError {
    // with its causes; without the url, it names only the address the user typed anyway
    LoginError::Failed(crate::errors::with_causes(&error.without_url()))
}

/// the instance did not answer the sign-in kept: the user reads that it is not reached, the cause
/// is a line of the standard error, for who looks for it
fn unreachable(error: reqwest::Error) -> RestoreError {
    eprintln!("{}", crate::errors::with_causes(&error.without_url()));
    RestoreError::Unreachable
}

/// nothing at the address answers as a SAK instance, the cause as for `unreachable`
fn no_instance(error: reqwest::Error) -> LoginError {
    eprintln!("{}", crate::errors::with_causes(&error.without_url()));
    LoginError::NoInstance
}

/// the text of a session that was not taken up again
pub fn restore_message(error: &RestoreError) -> String {
    t!(format!("ui.login.restore.{}", error.kind())).to_string()
}

/// the url of `path` below `api`, which ends with a slash; none for one that is elsewhere, e.g. an
/// absolute url, `//host`, `/path` or one that goes up. What the url became is looked at, not how
/// `path` is written: `\\`, `%2e%2e` and a tab in it count too
fn below(api: &Url, path: &str) -> Option<Url> {
    let url = api.join(path).ok()?;
    let host = |url: &Url| url[..url::Position::BeforePath].to_string();
    (host(&url) == host(api) && url.path().starts_with(api.path())).then_some(url)
}

/// the page of the web app that asks the user to connect the app
fn start_url(address: &Address, port: u16, state: &str, challenge: &str) -> Url {
    let mut url = address.join("connect-desktop");
    url.query_pairs_mut()
        .append_pair("port", &port.to_string())
        .append_pair("state", state)
        .append_pair("challenge", challenge);
    url
}

/// pkce S256 (rfc 7636): the sha-256 of the verifier as base64url without padding
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// the code the app and the page `/connect-desktop` both show, so the user sees that the page
/// asks for this app and not for another program (SEC-31): 6 characters of the sha-256 of the
/// challenge, none that reads as another (no 0, O, 1, I), as `ABC-DEF`. The page computes the same
pub fn connect_code(challenge: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let digest = Sha256::digest(challenge.as_bytes());
    let code: String = digest[..6]
        .iter()
        .map(|byte| ALPHABET[usize::from(byte & 31)] as char)
        .collect();
    format!("{}-{}", &code[..3], &code[3..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use wiremock::matchers::{header as has_header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn pages() -> Pages {
        Pages {
            signed_in: ("Signed in".to_string(), "Close <this> tab.".to_string()),
            cancelled: ("Cancelled".to_string(), "Nothing happened.".to_string()),
            interfered: ("Stopped".to_string(), "Opened twice.".to_string()),
        }
    }

    /// what the browser does: a GET of `url` on the loopback, the answer as text
    fn browse(url: &str) -> String {
        let url = Url::parse(url).unwrap();
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
        let target = match url.query() {
            Some(query) => format!("{}?{query}", url.path()),
            None => url.path().to_string(),
        };
        write!(
            stream,
            "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    /// where the start page of the app leads the browser, the page of the instance
    fn started(url: &str) -> String {
        // nothing of the sign-in is in the url the browser is started with, off linux a secret of
        // its own in its path
        let path = Url::parse(url).unwrap().path().to_string();
        let secret = path.strip_prefix("/start/").unwrap_or_default();
        assert!(
            !url.contains('?') && (path == "/start" || secret.len() == 22),
            "{url}"
        );
        let answer = browse(url);
        assert!(answer.starts_with("HTTP/1.1 302"), "{answer}");
        answer
            .lines()
            .find_map(|line| line.strip_prefix("Location: "))
            .unwrap()
            .trim()
            .to_string()
    }

    /// the parameters of the page the start page of the app leads to
    fn opened(url: &str) -> (u16, String, String) {
        let url = Url::parse(&started(url)).unwrap();
        let param = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .unwrap()
                .1
                .to_string()
        };
        (
            param("port").parse().unwrap(),
            param("state"),
            param("challenge"),
        )
    }

    async fn instance(exchange: ResponseTemplate) -> MockServer {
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
        Mock::given(method("POST"))
            .and(path("/api/v1/auth/login/connect"))
            .respond_with(exchange)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/auth/who-am-i"))
            .and(has_header("authorization", "Bearer session-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "username": "anna@example.org",
                "name": "Anna",
                "expiresAt": "2026-12-20T08:00:00.000Z",
                "roles": ["user"],
            })))
            .mount(&server)
            .await;
        server
    }

    fn session_token() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sessionToken": "session-token",
            "email": "anna@example.org",
            "expiresAt": "2026-12-20T08:00:00.000Z",
            "roles": ["user"],
            "redirect": "/",
        }))
    }

    // http, as a build of the development takes it
    fn address(server: &MockServer) -> Address {
        Address::parse_with(&server.uri(), true).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_browser_hands_the_token_back_and_the_app_exchanges_it_with_its_verifier() {
        let server = instance(session_token()).await;
        let manager = SessionManager::default();
        let browser = Arc::new(Mutex::new(None));
        let seen = browser.clone();
        let user = manager
            .login(address(&server), pages(), |url, code| {
                let (url, code) = (url.to_string(), code.to_string());
                std::thread::spawn(move || {
                    let (port, state, challenge) = opened(&url);
                    assert_eq!(challenge.len(), 43);
                    assert_eq!(code, connect_code(&challenge));
                    *seen.lock().unwrap() = Some(challenge);
                    // a request that is not the callback, and one of another state, change nothing
                    assert!(
                        browse(&format!("http://127.0.0.1:{port}/favicon.ico"))
                            .starts_with("HTTP/1.1 404")
                    );
                    let other =
                        format!("http://127.0.0.1:{port}/callback?state=other&token=stolen");
                    assert!(browse(&other).starts_with("HTTP/1.1 404"));
                    let callback = browse(&format!(
                        "http://127.0.0.1:{port}/callback?state={state}&token=connect-token"
                    ));
                    // the browser is led on to a page without the token in its url
                    assert!(callback.starts_with("HTTP/1.1 302"), "{callback}");
                    assert!(callback.contains("Location: /done\r\n"), "{callback}");
                    let page = browse(&format!("http://127.0.0.1:{port}/done"));
                    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
                    assert!(
                        page.contains("<h1>Signed in</h1><p>Close &lt;this&gt; tab.</p>"),
                        "{page}"
                    );
                });
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(user.username, "anna@example.org");
        assert_eq!(user.name.as_deref(), Some("Anna"));
        assert_eq!(manager.user(), Some(user));

        let requests: Vec<_> = server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|request| request.url.path() != "/.well-known/sak.json")
            .collect();
        let exchange: serde_json::Value = requests
            .iter()
            .find(|request| request.url.path() == "/api/v1/auth/login/connect")
            .unwrap()
            .body_json()
            .unwrap();
        assert_eq!(exchange["token"], "connect-token");
        let verifier = exchange["verifier"].as_str().unwrap();
        assert_eq!(
            Some(pkce_challenge(verifier)),
            browser.lock().unwrap().clone()
        );

        let request = manager
            .request(reqwest::Method::GET, "auth/who-am-i")
            .unwrap()
            .1
            .build()
            .unwrap();
        assert_eq!(
            request.url().as_str(),
            format!("{}/api/v1/auth/who-am-i", server.uri())
        );
        assert_eq!(request.headers()["authorization"], "Bearer session-token");
        manager.logout().await;
        assert_eq!(manager.user(), None);
        assert!(
            manager
                .request(reqwest::Method::GET, "auth/who-am-i")
                .is_err()
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_user_cancels_in_the_browser() {
        let server = instance(session_token()).await;
        let manager = SessionManager::default();
        let result = manager
            .login(address(&server), pages(), |url, _| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    let (port, state, _) = opened(&url);
                    let page = browse(&format!(
                        "http://127.0.0.1:{port}/callback?state={state}&error=cancelled"
                    ));
                    assert!(page.contains("<h1>Cancelled</h1>"), "{page}");
                });
                Ok(())
            })
            .await;
        assert_eq!(result, Err(LoginError::Cancelled));
        // only the api was looked up
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        assert_eq!(manager.user(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_user_cancels_in_the_app() {
        let server = instance(session_token()).await;
        let manager = Arc::new(SessionManager::default());
        let waiting = manager.clone();
        let login = tokio::spawn(async move {
            waiting
                .login(address(&server), pages(), |_, _| Ok(()))
                .await
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        manager.cancel();
        assert_eq!(login.await.unwrap(), Err(LoginError::Cancelled));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_browser_that_does_not_come_back_times_out() {
        let server = instance(session_token()).await;
        let manager = SessionManager::with_timeout(Duration::from_millis(300));
        let result = manager
            .login(address(&server), pages(), |_, _| Ok(()))
            .await;
        assert_eq!(result, Err(LoginError::TimedOut));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_browser_that_does_not_open_ends_the_sign_in() {
        let server = instance(session_token()).await;
        let manager = SessionManager::default();
        let result = manager
            .login(address(&server), pages(), |_, _| {
                Err("no browser".to_string())
            })
            .await;
        assert_eq!(result, Err(LoginError::Browser("no browser".to_string())));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_token_gives_no_session() {
        let server = instance(ResponseTemplate::new(401)).await;
        let manager = SessionManager::default();
        let result = manager
            .login(address(&server), pages(), |url, _| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    let (port, state, _) = opened(&url);
                    browse(&format!(
                        "http://127.0.0.1:{port}/callback?state={state}&token=t"
                    ));
                    browse(&format!("http://127.0.0.1:{port}/done"))
                });
                Ok(())
            })
            .await;
        assert_eq!(result, Err(LoginError::Refused));
        assert_eq!(manager.user(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_address_without_an_api_or_with_an_insecure_one_opens_no_browser() {
        let manager = SessionManager::default();
        let empty = MockServer::start().await;
        let opened = |_: &str, _: &str| -> Result<(), String> { panic!("the browser opened") };
        assert_eq!(
            manager.login(address(&empty), pages(), opened).await,
            Err(LoginError::NoInstance)
        );

        // http is only good for an address on the loopback
        let insecure = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/.well-known/sak.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "api": "ftp://api.example.org/v1" })),
            )
            .mount(&insecure)
            .await;
        assert_eq!(
            manager.login(address(&insecure), pages(), opened).await,
            Err(LoginError::NoInstance)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_start_page_leads_to_the_instance_once_and_a_second_request_ends_the_sign_in() {
        let server = instance(session_token()).await;
        let manager = SessionManager::default();
        let instance_address = address(&server);
        let result = manager
            .login(address(&server), pages(), move |url, _| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    // another program asks first and has the state
                    let first = started(&url);
                    assert!(first.starts_with(&format!(
                        "{}connect-desktop?port=",
                        instance_address.as_str()
                    )));
                    // the browser of the user is the second: it is told, the sign-in ends
                    let second = browse(&url);
                    assert!(second.starts_with("HTTP/1.1 409"), "{second}");
                    assert!(second.contains("<h1>Stopped</h1>"), "{second}");
                });
                Ok(())
            })
            .await;
        assert_eq!(result, Err(LoginError::Interfered));
        assert_eq!(manager.user(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn with_a_secret_another_program_neither_learns_the_state_nor_ends_the_sign_in() {
        let server = instance(session_token()).await;
        let manager = SessionManager::default().with_start_secret(true);
        let result = manager
            .login(address(&server), pages(), move |url, _| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    // another program of the machine tries the start page without the secret
                    let port = Url::parse(&url).unwrap().port().unwrap();
                    for other in ["/start", "/start/guessed"] {
                        let answer = browse(&format!("http://127.0.0.1:{port}{other}"));
                        assert!(answer.starts_with("HTTP/1.1 404"), "{answer}");
                        assert!(!answer.contains("state="), "{answer}");
                    }
                    // the browser of the user with the url it was started with signs in
                    let (port, state, _) = opened(&url);
                    browse(&format!(
                        "http://127.0.0.1:{port}/callback?state={state}&token=t"
                    ));
                    browse(&format!("http://127.0.0.1:{port}/done"))
                });
                Ok(())
            })
            .await;
        assert!(result.is_ok(), "{result:?}");
        assert!(manager.user().is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn with_a_secret_the_browser_of_the_user_asking_twice_still_ends_the_sign_in() {
        let server = instance(session_token()).await;
        let manager = SessionManager::default().with_start_secret(true);
        let result = manager
            .login(address(&server), pages(), move |url, _| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    started(&url);
                    let second = browse(&url);
                    assert!(second.starts_with("HTTP/1.1 409"), "{second}");
                });
                Ok(())
            })
            .await;
        assert_eq!(result, Err(LoginError::Interfered));
    }

    #[test]
    fn the_code_is_the_one_the_page_computes() {
        // the same vector as connect-desktop-page.spec.ts
        assert_eq!(
            connect_code("ZtNPunH49FD35FWYhT5Tv8I7vRKQJ8uxMaL0_9eHjNA"),
            "DCF-ACE"
        );
    }

    #[test]
    fn the_challenge_is_the_base64url_sha_256_of_the_verifier() {
        // the same vector as ConnectTest of sak-auth
        assert_eq!(
            pkce_challenge(&"a".repeat(43)),
            "ZtNPunH49FD35FWYhT5Tv8I7vRKQJ8uxMaL0_9eHjNA"
        );
    }

    /// the api the instance of the tests names
    fn api_of(server: &MockServer) -> Option<String> {
        Some(format!("{}/api/v1/", server.uri()))
    }

    fn kept(secrets: &Arc<crate::secrets::Memory>, server: &MockServer) -> Option<String> {
        secrets
            .tokens
            .lock()
            .unwrap()
            .get(address(server).as_str())
            .cloned()
    }

    /// signs in at the instance with the browser of the tests
    async fn sign_in(manager: &SessionManager, server: &MockServer) -> Result<User, LoginError> {
        manager
            .login(address(server), pages(), |url, _| {
                let url = url.to_string();
                std::thread::spawn(move || {
                    let (port, state, _) = opened(&url);
                    browse(&format!(
                        "http://127.0.0.1:{port}/callback?state={state}&token=t"
                    ));
                    browse(&format!("http://127.0.0.1:{port}/done"))
                });
                Ok(())
            })
            .await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_sign_out_while_the_token_is_exchanged_leaves_no_session_and_nothing_in_the_keychain()
    {
        // the instance takes two seconds for the exchange; the user signs out after one
        let server = instance(session_token().set_delay(Duration::from_secs(2))).await;
        let secrets = Arc::new(crate::secrets::Memory::default());
        let manager = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
        let (result, ()) = tokio::join!(sign_in(&manager, &server), async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            manager.logout().await;
        });
        assert_eq!(result, Err(LoginError::Cancelled));
        assert_eq!(manager.user(), None);
        assert_eq!(manager.session_api(), None);
        assert_eq!(kept(&secrets, &server), None);
        // a sign-in afterwards is as always
        sign_in(&manager, &server).await.unwrap();
        assert_eq!(kept(&secrets, &server).as_deref(), Some("session-token"));
        // the entry is found by the address and shown with it, without its last /
        let names = secrets.names.lock().unwrap().clone();
        let account = format!("{}/", server.uri());
        let name = format!("SAK {}", server.uri());
        assert_eq!(names.into_iter().collect::<Vec<_>>(), [(account, name)]);
    }

    #[test]
    fn a_path_that_leads_out_of_the_api_has_no_url() {
        let api = Url::parse("https://api.example.org/api/v1/").unwrap();
        for (path, url) in [
            ("auth/who-am-i", "auth/who-am-i"),
            (
                "restic/plans?offset=0&limit=100",
                "restic/plans?offset=0&limit=100",
            ),
            ("restic/plans/../plans/3", "restic/plans/3"),
            // a colon that is no scheme
            ("plans/a:b", "plans/a:b"),
        ] {
            let found = below(&api, path).map(String::from);
            assert_eq!(found, Some(format!("{api}{url}")), "{path}");
        }
        for path in [
            "https://evil.example.org/",
            "https://evil.example.org/api/v1/x",
            "http://api.example.org/api/v1/x",
            "https://api.example.org:8443/api/v1/x",
            "https://api.example.org@evil.example.org/api/v1/x",
            "https://a:b@api.example.org/api/v1/x",
            "//evil.example.org/api/v1/x",
            "\\\\evil.example.org/api/v1/x",
            "\t//evil.example.org/api/v1/x",
            "/admin",
            "../v2/x",
            "%2e%2e/v2/x",
            "x/../../v2",
            "file:///etc/passwd",
            "data:text/plain,x",
        ] {
            assert_eq!(below(&api, path), None, "{path:?}");
        }
    }

    #[tokio::test]
    async fn a_refused_session_cancels_no_sign_in_that_waits_a_sign_out_does() {
        let manager = SessionManager::default();
        let waiting = Arc::new(AtomicBool::new(false));
        *manager.pending.lock().unwrap() = Some(waiting.clone());
        assert!(manager.refused(SessionId::next()).await);
        assert!(!waiting.load(Ordering::SeqCst));
        manager.logout().await;
        assert!(waiting.load(Ordering::SeqCst));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_sign_in_is_kept_in_the_keychain_and_taken_up_by_the_next_start() {
        let server = instance(session_token()).await;
        let secrets = Arc::new(crate::secrets::Memory::default());
        let first = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
        sign_in(&first, &server).await.unwrap();
        assert_eq!(kept(&secrets, &server).as_deref(), Some("session-token"));

        // the next start of the app
        let next = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
        assert_eq!(first.session_api(), api_of(&server));
        let user = next
            .restore(address(&server), first.session_api())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(user.username, "anna@example.org");
        assert_eq!(next.user(), Some(user));
        assert!(next.request(reqwest::Method::GET, "auth/who-am-i").is_ok());

        next.logout().await;
        assert_eq!(kept(&secrets, &server), None);
        let after = SessionManager::new(Secrets::new(secrets), LOGIN_TIMEOUT);
        assert_eq!(
            after.restore(address(&server), api_of(&server)).await,
            Ok(None)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_token_given_is_taken_up_and_never_kept() {
        let server = instance(session_token()).await;
        let secrets = Arc::new(crate::secrets::Memory::default());
        let manager = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
        let user = manager
            .use_token(address(&server), "session-token".to_string())
            .await
            .unwrap();
        assert_eq!(user.username, "anna@example.org");
        assert!(
            manager
                .request(reqwest::Method::GET, "auth/who-am-i")
                .is_ok()
        );
        assert_eq!(kept(&secrets, &server), None);
        // a token the instance does not take gives no session
        let other = SessionManager::default();
        assert!(
            other
                .use_token(address(&server), "wrong".to_string())
                .await
                .is_err()
        );
        assert_eq!(other.user(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_the_instance_refuses_is_forgotten() {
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
        Mock::given(method("GET"))
            .and(path("/api/v1/auth/who-am-i"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let secrets = Arc::new(crate::secrets::Memory::default());
        secrets
            .tokens
            .lock()
            .unwrap()
            .insert(address(&server).as_str().to_string(), "old".to_string());
        let manager = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
        assert_eq!(
            manager.restore(address(&server), api_of(&server)).await,
            Err(RestoreError::Expired)
        );
        assert_eq!(kept(&secrets, &server), None);
        assert_eq!(manager.user(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_of_an_instance_that_does_not_answer_is_kept() {
        let server = MockServer::start().await;
        let secrets = Arc::new(crate::secrets::Memory::default());
        secrets
            .tokens
            .lock()
            .unwrap()
            .insert(address(&server).as_str().to_string(), "kept".to_string());
        let manager = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
        assert_eq!(
            manager.restore(address(&server), api_of(&server)).await,
            Err(RestoreError::Unreachable)
        );
        assert_eq!(kept(&secrets, &server).as_deref(), Some("kept"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_a_keychain_the_session_is_in_memory_only() {
        let server = instance(session_token()).await;
        let secrets = Arc::new(crate::secrets::Memory {
            failing: true,
            ..Default::default()
        });
        let manager = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
        sign_in(&manager, &server).await.unwrap();
        assert!(manager.user().is_some());
        assert_eq!(
            manager.restore(address(&server), api_of(&server)).await,
            Ok(None)
        );
        manager.logout().await;
        assert_eq!(manager.user(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_is_sent_only_to_the_api_of_its_sign_in() {
        let server = instance(session_token()).await;
        let secrets = Arc::new(crate::secrets::Memory::default());
        secrets
            .tokens
            .lock()
            .unwrap()
            .insert(address(&server).as_str().to_string(), "kept".to_string());
        let manager = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
        // the address names another api than at the sign-in
        let other = Some("https://api.other.example/v1/".to_string());
        assert_eq!(
            manager.restore(address(&server), other).await,
            Err(RestoreError::Changed)
        );
        // no api of a sign-in is known
        assert_eq!(manager.restore(address(&server), None).await, Ok(None));
        assert_eq!(kept(&secrets, &server).as_deref(), Some("kept"));
        let asked = server.received_requests().await.unwrap();
        assert!(
            asked
                .iter()
                .all(|request| request.url.path() == "/.well-known/sak.json")
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_redirect_is_not_followed() {
        let elsewhere = instance(session_token()).await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/.well-known/sak.json"))
            .respond_with(ResponseTemplate::new(307).insert_header(
                "Location",
                format!("{}/.well-known/sak.json", elsewhere.uri()),
            ))
            .mount(&server)
            .await;
        let manager = SessionManager::default();
        let opened = |_: &str, _: &str| -> Result<(), String> { panic!("the browser opened") };
        assert_eq!(
            manager.login(address(&server), pages(), opened).await,
            Err(LoginError::NoInstance)
        );
        assert!(elsewhere.received_requests().await.unwrap().is_empty());
    }
}
