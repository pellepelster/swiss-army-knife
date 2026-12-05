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
        "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        url.port().unwrap()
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
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "api": format!("{}/api/v1", server.uri()) })),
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
                let other = format!("http://127.0.0.1:{port}/callback?state=other&token=stolen");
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
    manager.logout().await.unwrap();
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
async fn a_sign_out_while_the_token_is_exchanged_leaves_no_session_and_nothing_in_the_keychain() {
    // the instance takes two seconds for the exchange; the user signs out after one
    let server = instance(session_token().set_delay(Duration::from_secs(2))).await;
    let secrets = Arc::new(crate::secrets::Memory::default());
    let manager = SessionManager::new(Secrets::new(secrets.clone()), LOGIN_TIMEOUT);
    let (result, ()) = tokio::join!(sign_in(&manager, &server), async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        manager.logout().await.unwrap();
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
    manager.logout().await.unwrap();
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

    next.logout().await.unwrap();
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
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "api": format!("{}/api/v1", server.uri()) })),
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
    manager.logout().await.unwrap();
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

use crate::secrets::SecretPlace;

/// a keychain whose operations fail with `error` while there is one; it counts them
#[derive(Default)]
struct Keys {
    memory: crate::secrets::Memory,
    error: Mutex<Option<&'static str>>,
    removals: AtomicU64,
}

impl Keys {
    fn fail(&self, error: Option<&'static str>) {
        *self.error.lock().unwrap() = error;
    }

    fn works(&self) -> Result<(), String> {
        self.error
            .lock()
            .unwrap()
            .map_or(Ok(()), |error| Err(error.to_string()))
    }

    fn token(&self, server: &MockServer) -> Option<String> {
        self.memory
            .read(address(server).as_str())
            .unwrap()
            .map(|token| token.to_string())
    }
}

impl crate::secrets::SecretPlace for Keys {
    fn read(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
        self.works()?;
        self.memory.read(account)
    }

    fn write(&self, account: &str, secret: &str) -> Result<(), String> {
        self.works()?;
        self.memory.write(account, secret)
    }

    fn remove(&self, account: &str) -> Result<(), String> {
        self.removals.fetch_add(1, Ordering::SeqCst);
        self.works()?;
        self.memory.remove(account)
    }
}

fn manager_of(keys: &Arc<Keys>) -> SessionManager {
    SessionManager::new(Secrets::new(keys.clone()), LOGIN_TIMEOUT)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_that_leaves_its_token_says_so_and_the_next_one_removes_it() {
    let server = instance(session_token()).await;
    // also when the keychain is gone: the token was there before
    for error in ["locked", NO_KEYCHAIN] {
        let keys = Arc::new(Keys::default());
        let manager = manager_of(&keys);
        sign_in(&manager, &server).await.unwrap();
        keys.fail(Some(error));
        for _ in 0..2 {
            assert_eq!(manager.logout().await, Err(error.to_string()));
            // signed out all the same
            assert_eq!(manager.user(), None);
            assert!(manager.keeps_sign_in());
            assert_eq!(keys.token(&server).as_deref(), Some("session-token"));
        }
        keys.fail(None);
        assert_eq!(manager.logout().await, Ok(()));
        assert_eq!(keys.token(&server), None);
        // nothing is left to remove
        let removals = keys.removals.load(Ordering::SeqCst);
        assert_eq!(manager.logout().await, Ok(()));
        assert_eq!(keys.removals.load(Ordering::SeqCst), removals);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_fails_only_where_a_token_can_be_left() {
    let server = instance(session_token()).await;
    for (error, left) in [(NO_KEYCHAIN, false), ("locked", true)] {
        let keys = Arc::new(Keys::default());
        keys.memory
            .write(address(&server).as_str(), "token of another user")
            .unwrap();
        keys.fail(Some(error));
        let manager = manager_of(&keys);
        // in memory only
        sign_in(&manager, &server).await.unwrap();
        assert_eq!(manager.logout().await.is_err(), left, "{error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_of_an_instance_that_did_not_answer_goes_with_the_sign_out() {
    let silent = MockServer::start().await;
    let server = instance(session_token()).await;
    let keys = Arc::new(Keys::default());
    keys.memory
        .write(address(&silent).as_str(), "kept")
        .unwrap();
    let manager = manager_of(&keys);
    let restored = manager.restore(address(&silent), api_of(&silent)).await;
    assert_eq!(restored, Err(RestoreError::Unreachable));
    assert_eq!(keys.token(&silent).as_deref(), Some("kept"));
    assert!(manager.keeps_sign_in());

    // with the one of a session at another instance
    sign_in(&manager, &server).await.unwrap();
    assert!(!manager.keeps_sign_in(), "signed in, it is the sign-out");
    assert_eq!(manager.logout().await, Ok(()));
    assert!(!manager.keeps_sign_in());
    assert_eq!(keys.token(&silent), None);
    assert_eq!(keys.token(&server), None);

    // and without a session: the address names another api now
    keys.memory
        .write(address(&server).as_str(), "kept")
        .unwrap();
    let manager = manager_of(&keys);
    assert!(!manager.keeps_sign_in(), "nothing was read yet");
    let other = Some("https://api.other.example/v1/".to_string());
    let restored = manager.restore(address(&server), other).await;
    assert_eq!(restored, Err(RestoreError::Changed));
    assert!(manager.keeps_sign_in());
    assert_eq!(manager.logout().await, Ok(()));
    assert_eq!(keys.token(&server), None);
    assert!(!manager.keeps_sign_in());
}

#[tokio::test]
async fn one_token_that_can_not_be_removed_ends_the_removal_and_all_go_with_the_next() {
    let keys = Arc::new(Keys::default());
    let addresses: Vec<Address> = (0..20)
        .map(|n| Address::parse(&format!("sak{n}.example.org")).unwrap())
        .collect();
    for address in &addresses {
        keys.memory.write(address.as_str(), "token").unwrap();
    }
    let manager = manager_of(&keys);
    keys.fail(Some("the keychain did not answer"));
    assert!(manager.forget(addresses.clone()).await.is_err());
    // each could wait for the keychain
    assert_eq!(keys.removals.load(Ordering::SeqCst), 1);
    keys.fail(None);
    assert_eq!(manager.logout().await, Ok(()));
    assert!(keys.memory.tokens.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_cancelled_sign_in_takes_only_its_own_token_away_and_says_when_it_stays() {
    let server = MockServer::start().await;
    let (here, api) = (
        address(&server),
        Url::parse(&api_of(&server).unwrap()).unwrap(),
    );
    let user: User = serde_json::from_value(serde_json::json!({
        "username": "anna@example.org", "name": null, "expiresAt": null, "roles": []
    }))
    .unwrap();

    /// a keychain where something happens once the token was read back, so it is kept, and before
    /// the sign-in sees its cancel
    type Happens = Mutex<Option<fn(&Keys, &str)>>;
    struct Between(Keys, Happens);
    impl SecretPlace for Between {
        fn read(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
            let read = self.0.read(account);
            if let Some(happens) = self.1.lock().unwrap().take() {
                happens(&self.0, account);
            }
            read
        }
        fn write(&self, account: &str, secret: &str) -> Result<(), String> {
            self.0.write(account, secret)
        }
        fn remove(&self, account: &str) -> Result<(), String> {
            self.0.remove(account)
        }
    }

    let nothing: fn(&Keys, &str) = |_, _| {};
    let newer: fn(&Keys, &str) = |keys, account| keys.write(account, "newer").unwrap();
    let locked: fn(&Keys, &str) = |keys, _| keys.fail(Some("locked"));
    for (happens, expected, left) in [
        (nothing, LoginError::Cancelled, None),
        (newer, LoginError::Cancelled, Some("newer")),
        (
            locked,
            LoginError::Kept("locked".to_string()),
            Some("cancelled"),
        ),
    ] {
        let keys = Arc::new(Between(Keys::default(), Mutex::new(Some(happens))));
        let manager = SessionManager::new(Secrets::new(keys.clone()), LOGIN_TIMEOUT);
        let token = Zeroizing::new("cancelled".to_string());
        let ended = manager
            .begin(
                here.clone(),
                api.clone(),
                token,
                user.clone(),
                &AtomicBool::new(true),
            )
            .await;
        assert_eq!(ended, Err(expected));
        assert_eq!(manager.user(), None);
        assert_eq!(keys.0.token(&server).as_deref(), left);
        // the next sign-out removes the one that could not be
        if left == Some("cancelled") {
            keys.0.fail(None);
            assert_eq!(manager.logout().await, Ok(()));
            assert_eq!(keys.0.token(&server), None);
        }
    }
}
