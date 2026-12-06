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
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

use crate::address::{Address, secure};
use crate::api::ApiError;
use crate::body::{self, BodyError};
use crate::encoding::random_base64;
use crate::loopback::{Pages, START_PATH, wait};
use crate::secrets::{NO_KEYCHAIN, OnFailure, Secrets, StoreError};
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
    /// it was cancelled, but its token could not be removed from the keychain: the next start may
    /// take it up. `logout` tries again
    Kept(String),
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
            LoginError::Kept(_) => "kept",
            LoginError::Failed(_) => "failed",
        }
    }

    /// what the system said, for the errors that have it
    pub fn detail(&self) -> Option<&str> {
        match self {
            LoginError::Listener(detail)
            | LoginError::Random(detail)
            | LoginError::Browser(detail)
            | LoginError::Kept(detail)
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
    /// the addresses whose token the keychain has, or may have: one that was read or written there
    /// and one that could not be removed. A sign-out removes them all, also without a session
    kept: Mutex<BTreeSet<String>>,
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
            kept: Mutex::default(),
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
        self.set_kept(&address, true);
        let api = self
            .api(&address)
            .await
            .map_err(|_| RestoreError::Unreachable)?;
        if api.as_str() != known {
            return Err(RestoreError::Changed);
        }
        match self.take_up(address.clone(), api, token.clone()).await {
            Err(RestoreError::Expired) => {
                self.forget_refused(&address, token).await;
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
        let response = response.error_for_status().map_err(unreachable)?;
        let user = body::json::<User>(response, body::SMALL_JSON)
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

    /// removes the tokens the keychain has of `addresses`, e.g. of instances no longer known. After
    /// one that could not be removed no other is tried, each could wait for the keychain: they all
    /// stay for the next sign-out (`logout`)
    pub async fn forget(&self, addresses: Vec<Address>) -> Result<(), String> {
        let Some(secrets) = &self.secrets else {
            return Ok(());
        };
        let mut failed = None;
        for address in &addresses {
            if failed.is_none() {
                let removed = secrets.remove(address.as_str()).await;
                failed = self.removed(address, removed).err();
            } else {
                self.set_kept(address, true);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// removes `token` from the keychain, never another one: another sign-in at the address keeps
    /// its token there before its session is the current one
    async fn forget_token(
        &self,
        address: &Address,
        token: Zeroizing<String>,
    ) -> Result<(), String> {
        let Some(secrets) = &self.secrets else {
            return Ok(());
        };
        let removed = secrets.remove_if(address.as_str(), token).await;
        self.removed(address, removed)
    }

    /// `forget_token` of a token the instance refused: one that stays signs in nobody
    async fn forget_refused(&self, address: &Address, token: Zeroizing<String>) {
        let _ = self.forget_token(address, token).await;
    }

    /// what the removal of the token of `address` says. A computer without a keychain has none to
    /// remove, unless the keychain was there before
    fn removed(&self, address: &Address, removed: Result<(), String>) -> Result<(), String> {
        let Err(error) = removed else {
            self.set_kept(address, false);
            return Ok(());
        };
        eprintln!("a sign-in was not removed from the keychain: {error}");
        if error == NO_KEYCHAIN && !self.kept.lock().unwrap().contains(address.as_str()) {
            return Ok(());
        }
        self.set_kept(address, true);
        Err(error)
    }

    fn set_kept(&self, address: &Address, kept: bool) {
        let mut addresses = self.kept.lock().unwrap();
        match kept {
            true => addresses.insert(address.as_str().to_string()),
            false => addresses.remove(address.as_str()),
        };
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
        let start_path = self.start_path()?;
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
        self.begin(address, api, session_token, user, &cancel).await
    }

    /// the path of the start page, with a secret where only the browser of the user learns it
    fn start_path(&self) -> Result<String, LoginError> {
        if !self.start_secret {
            return Ok(START_PATH.to_string());
        }
        let secret = random_base64::<16>().map_err(LoginError::Random)?;
        Ok(format!("{START_PATH}/{secret}"))
    }

    /// keeps the token in the keychain and begins the session, unless `cancel` was set meanwhile
    async fn begin(
        &self,
        address: Address,
        api: Url,
        session_token: Zeroizing<String>,
        user: User,
        cancel: &AtomicBool,
    ) -> Result<(User, String), LoginError> {
        if let Some(secrets) = &self.secrets {
            secrets.name(address.as_str(), &format!("SAK {}", address.shown()));
            // never the token of the sign-in before: the next start would sign in its user
            let stored = secrets
                .store(address.as_str(), session_token.clone(), OnFailure::Remove)
                .await;
            if let Err(error) = &stored {
                keychain_failed(error.cause());
            }
            match stored {
                Ok(()) => self.set_kept(&address, true),
                Err(StoreError::NotStored(_)) => self.set_kept(&address, false),
                // without a keychain there is nothing, else one of before may still be there
                Err(StoreError::Uncertain(cause)) if cause.starts_with(NO_KEYCHAIN) => {}
                Err(StoreError::Uncertain(_)) => self.set_kept(&address, true),
            }
        }
        {
            // the check and the session under one lock: a sign-out that comes after sees the session
            // and removes it, one that came before is seen here
            let mut session = self.session.lock().unwrap();
            if !cancel.load(Ordering::SeqCst) {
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
        // stopped while the token went to the keychain: it goes again, not the one of another sign-in
        // at the address that ended meanwhile
        match self.forget_token(&address, session_token).await {
            Ok(()) => Err(LoginError::Cancelled),
            Err(error) => Err(LoginError::Kept(error)),
        }
    }

    /// stops the sign-in that waits for the browser
    pub fn cancel(&self) {
        if let Some(pending) = self.pending.lock().unwrap().take() {
            pending.store(true, Ordering::SeqCst);
        }
    }

    /// forgets the session, in memory and in the keychain, with every other token that may be there
    /// (`kept`), and stops a sign-in that waits. The session in memory is gone either way; an error
    /// says why a token may still be in the keychain, the next call tries again
    pub async fn logout(&self) -> Result<(), String> {
        self.cancel();
        let session = self.session.lock().unwrap().take();
        let mut addresses: Vec<Address> =
            session.map(|session| session.address).into_iter().collect();
        let kept = self.kept.lock().unwrap().clone();
        addresses.extend(kept.iter().filter_map(|kept| Address::parse(kept).ok()));
        // the one of the session first, each once
        let mut seen = BTreeSet::new();
        addresses.retain(|address| seen.insert(address.as_str().to_string()));
        self.forget(addresses).await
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
            self.forget_refused(&ended.address, ended.token).await;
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

    /// whether the keychain has, or may have, a token while nobody is signed in: `logout` removes it
    pub fn keeps_sign_in(&self) -> bool {
        self.user().is_none() && !self.kept.lock().unwrap().is_empty()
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
        let response = self
            .client
            .get(address.join(".well-known/sak.json"))
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .map_err(no_instance)?;
        let announced = body::json::<WellKnown>(response, body::SMALL_JSON)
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
        Ok(body::json::<ExchangeResponse>(response, body::SMALL_JSON)
            .await
            .map_err(failed)?
            .session_token)
    }

    async fn who_am_i(&self, api: &Url, session_token: &str) -> Result<User, LoginError> {
        let response = self
            .client
            .get(
                api.join("auth/who-am-i")
                    .map_err(|error| LoginError::Failed(error.to_string()))?,
            )
            .bearer_auth(session_token)
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .map_err(failed)?;
        body::json::<User>(response, body::SMALL_JSON)
            .await
            .map_err(failed)
    }
}

/// a line for who looks for it, never the token: the sign-in goes on without the keychain
fn keychain_failed(error: &str) {
    eprintln!("the keychain failed, the session is kept in memory only: {error}");
}

fn failed(error: impl Into<BodyError>) -> LoginError {
    // with its causes; without the url, it names only the address the user typed anyway
    LoginError::Failed(error.into().to_string())
}

/// the instance did not answer the sign-in kept: the user reads that it is not reached, the cause
/// is a line of the standard error, for who looks for it
fn unreachable(error: impl Into<BodyError>) -> RestoreError {
    eprintln!("{}", error.into());
    RestoreError::Unreachable
}

/// nothing at the address answers as a SAK instance, the cause as for `unreachable`
fn no_instance(error: impl Into<BodyError>) -> LoginError {
    eprintln!("{}", error.into());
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
mod tests;
