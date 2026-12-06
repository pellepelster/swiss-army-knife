//! the server of a sign-in on `127.0.0.1` (`session`): it leads the browser on to the instance and
//! waits for it to come back with the connect token

use crate::session::LoginError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use url::Url;

/// how often the wait for the browser looks whether it was cancelled
const POLL: Duration = Duration::from_millis(200);

/// what the browser shows when it came back to the app, in the language of the app
#[derive(Clone, Debug)]
pub struct Pages {
    /// the title of the tab and what it says after the sign-in
    pub signed_in: (String, String),
    /// the same after the user cancelled in the browser
    pub cancelled: (String, String),
    /// the same when the start page was asked for a second time
    pub interfered: (String, String),
}

/// the page of the app the browser is started with, with its secret off linux (`START_SECRET`); its
/// first request is led on to the instance
pub(crate) const START_PATH: &str = "/start";

/// the page of the app the callback leads the browser on to, with no token in its url
const DONE_PATH: &str = "/done";

/// how long the app waits for the browser to ask for the page after the callback
const DONE_WAIT: Duration = Duration::from_secs(3);

/// what a request on the loopback is
#[derive(Debug, PartialEq, Eq)]
enum Callback {
    /// the start page
    Start,
    Token(String),
    Cancelled,
    /// anything else, e.g. the favicon or a wrong state: answered 404, the wait goes on
    Other,
}

/// the request `path`; `start` the path of the start page of this sign-in, a start page without its
/// secret is no start page
fn callback(method: &tiny_http::Method, path: &str, start: &str, state: &str) -> Callback {
    let Ok(url) = Url::parse(&format!("http://127.0.0.1{path}")) else {
        return Callback::Other;
    };
    if *method == tiny_http::Method::Get && same(url.path(), start) && url.query().is_none() {
        return Callback::Start;
    }
    if *method != tiny_http::Method::Get || url.path() != "/callback" {
        return Callback::Other;
    }
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.to_string())
    };
    // in constant time (SEC-36)
    if !param("state").is_some_and(|given| same(&given, state)) {
        return Callback::Other;
    }
    match (param("token"), param("error")) {
        (Some(token), _) if !token.is_empty() => Callback::Token(token),
        (_, Some(error)) if error == "cancelled" => Callback::Cancelled,
        _ => Callback::Other,
    }
}

/// leads the first request of the start page (`start_path`) on to `start`, the page of the
/// instance, then waits for the browser to come back with the token of `state`. A second request
/// of the start page ends the sign-in: whoever asked first has the state, and only one of the two
/// is the browser of the user (SEC-33). A request with another `Host` than `127.0.0.1:<port>`,
/// and a start page or callback that the browser does not open as a page, change nothing (SEC-60).
/// Off linux only the browser of the user knows the start page with its secret: any other request
/// is answered 404 and ends nothing
pub(crate) fn wait(
    server: &tiny_http::Server,
    start: &Url,
    start_path: &str,
    state: &str,
    pages: &Pages,
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<String, LoginError> {
    let deadline = Instant::now() + timeout;
    let port = server.server_addr().to_ip().map(|address| address.port());
    let host = port.map(|port| format!("127.0.0.1:{port}"));
    let mut started = false;
    // a request of another user of the machine was refused
    let mut strangers = false;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(LoginError::Cancelled);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(if strangers {
                LoginError::OtherUser
            } else {
                LoginError::TimedOut
            });
        }
        let Some(request) = server
            .recv_timeout(left.min(POLL))
            .map_err(|error| LoginError::Listener(error.to_string()))?
        else {
            continue;
        };
        // the loopback is open to every user of the machine: only the user of the app counts, so
        // nobody else gets the state or ends the sign-in (SECURITY-4)
        let peer = request.remote_addr().map(|address| address.port());
        if let (Some(peer), Some(port)) = (peer, port) {
            let user = peer_user(peer, port);
            if user != PeerUser::Same {
                // a connection that is gone, e.g. one the browser dropped, is nobody's
                strangers |= user == PeerUser::Other;
                respond(request, 404, None);
                continue;
            }
        }
        // a page in the browser of the user that reaches the loopback under another name, e.g.
        // by dns rebinding, changes nothing (SEC-60)
        if !host_is(&request, host.as_deref()) {
            respond(request, 421, None);
            continue;
        }
        let call = callback(request.method(), request.url(), start_path, state);
        // the start page and the callback are opened by the browser, a fetch of a page in it
        // changes nothing (SEC-60)
        if call != Callback::Other && !navigation(&request) {
            respond(request, 403, None);
            continue;
        }
        match call {
            Callback::Start if !started => {
                started = true;
                redirect(request, start);
            }
            Callback::Start => {
                respond(request, 409, Some(&pages.interfered));
                return Err(LoginError::Interfered);
            }
            // nobody has the state before the start page gave it out
            Callback::Token(_) | Callback::Cancelled if !started => respond(request, 404, None),
            Callback::Token(token) => {
                // the page the browser stays on has no token in its url (SEC-37)
                redirect_to(request, DONE_PATH);
                serve_done(server, host.as_deref(), pages);
                return Ok(token);
            }
            Callback::Cancelled => {
                respond(request, 200, Some(&pages.cancelled));
                return Err(LoginError::Cancelled);
            }
            Callback::Other => respond(request, 404, None),
        }
    }
}

fn respond(request: tiny_http::Request, status: u16, page: Option<&(String, String)>) {
    let body = page
        .map(|(title, text)| html(title, text))
        .unwrap_or_default();
    let response = tiny_http::Response::from_string(body)
        .with_status_code(status)
        .with_header(header("Content-Type", "text/html; charset=utf-8"))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header(
            "Content-Security-Policy",
            "default-src 'none'; style-src 'unsafe-inline'",
        ))
        .with_header(header("Referrer-Policy", "no-referrer"));
    let _ = request.respond(response);
}

/// whose connection a request on the loopback came on
#[derive(Debug, PartialEq, Eq)]
enum PeerUser {
    /// the user of the app, or a system that does not tell (not linux, no /proc)
    Same,
    /// another user of the machine
    Other,
    /// not known, the connection is gone already: refused as one of another user
    Gone,
}

/// the user at the other end of the connection from the port `peer` to the port `port` of the
/// app, both on the loopback. linux tells the user of every tcp socket in /proc/net/tcp; macOS
/// and windows have nothing as simple, there every request counts
#[cfg(target_os = "linux")]
fn peer_user(peer: u16, port: u16) -> PeerUser {
    use std::os::unix::fs::MetadataExt;
    let (Ok(table), Ok(own)) = (
        std::fs::read_to_string("/proc/net/tcp"),
        std::fs::metadata("/proc/self").map(|process| process.uid()),
    ) else {
        return PeerUser::Same;
    };
    match socket_user(&table, peer, port) {
        Some(user) if user == own => PeerUser::Same,
        Some(_) => PeerUser::Other,
        None => PeerUser::Gone,
    }
}

#[cfg(not(target_os = "linux"))]
fn peer_user(_: u16, _: u16) -> PeerUser {
    PeerUser::Same
}

/// the uid of the socket in `table` (/proc/net/tcp) that is connected from the local port `from`
/// to the remote port `to` on the loopback: the end of the client, not the one the app accepted
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn socket_user(table: &str, from: u16, to: u16) -> Option<u32> {
    const LOOPBACK: &str = "0100007F";
    let (local, remote) = (
        format!("{LOOPBACK}:{from:04X}"),
        format!("{LOOPBACK}:{to:04X}"),
    );
    table.lines().skip(1).find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        (fields.get(1) == Some(&local.as_str()) && fields.get(2) == Some(&remote.as_str()))
            .then(|| fields.get(7)?.parse().ok())
            .flatten()
    })
}

/// whether the request names the loopback as the browser of the app does: one `Host`, exactly
/// `host` (`127.0.0.1:<port>`); no request has it when the port is not known
fn host_is(request: &tiny_http::Request, host: Option<&str>) -> bool {
    let mut given = request
        .headers()
        .iter()
        .filter(|header| header.field.equiv("Host"));
    match (given.next(), given.next(), host) {
        (Some(given), None, Some(host)) => given.value.as_str() == host,
        _ => false,
    }
}

/// whether the request is the browser opening a page, not a fetch, a frame or an image of a page in
/// it. A browser without `Sec-Fetch-*` (an old one, the system browser of some platforms) does not
/// tell: its request counts, so the sign-in still works with it
fn navigation(request: &tiny_http::Request) -> bool {
    let value = |name: &'static str| {
        request
            .headers()
            .iter()
            .find(|header| header.field.equiv(name))
            .map(|header| header.value.as_str())
    };
    value("Sec-Fetch-Mode").is_none_or(|mode| mode == "navigate")
        && value("Sec-Fetch-Dest").is_none_or(|dest| dest == "document")
}

/// answers the request of the browser that follows the callback with the page that says it is
/// signed in; a browser that does not come within DONE_WAIT gets none, the sign-in goes on
fn serve_done(server: &tiny_http::Server, host: Option<&str>, pages: &Pages) {
    let deadline = Instant::now() + DONE_WAIT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(Some(request)) = server.recv_timeout(left) else {
            return;
        };
        if *request.method() == tiny_http::Method::Get
            && request.url() == DONE_PATH
            && host_is(&request, host)
        {
            respond(request, 200, Some(&pages.signed_in));
            return;
        }
        respond(request, 404, None);
    }
}

fn redirect(request: tiny_http::Request, to: &Url) {
    redirect_to(request, to.as_str())
}

fn redirect_to(request: tiny_http::Request, to: &str) {
    let response = tiny_http::Response::empty(302)
        .with_header(header("Location", to))
        .with_header(header("Cache-Control", "no-store"))
        .with_header(header("Referrer-Policy", "no-referrer"));
    let _ = request.respond(response);
}

fn header(name: &str, value: &str) -> tiny_http::Header {
    tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("a valid header")
}

/// the page the browser shows on the loopback: nothing loaded from elsewhere
fn html(title: &str, text: &str) -> String {
    let (title, text) = (escape(title), escape(text));
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
         <style>body{{font-family:system-ui,sans-serif;margin:4rem auto;max-width:32rem;padding:0 1rem}}</style>\
         </head><body><h1>{title}</h1><p>{text}</p></body></html>"
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// whether two secrets are the same, in constant time for texts of the same length (SEC-36)
fn same(given: &str, expected: &str) -> bool {
    crate::secrets::same(given.as_bytes(), expected.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::Arc;

    const STATE: &str = "a-state-of-22-chars-xx";

    type Waiting = std::thread::JoinHandle<Result<String, LoginError>>;

    /// a sign-in that waits on the loopback, with `/start` as its start page as on linux
    struct Loopback {
        port: u16,
        cancel: Arc<AtomicBool>,
        result: Option<Waiting>,
    }

    impl Loopback {
        fn start() -> Self {
            let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
            let port = server.server_addr().to_ip().unwrap().port();
            let cancel = Arc::new(AtomicBool::new(false));
            let waiting = cancel.clone();
            let result = std::thread::spawn(move || {
                let pages = Pages {
                    signed_in: ("Signed in".to_string(), "Done.".to_string()),
                    cancelled: ("Cancelled".to_string(), "Nothing.".to_string()),
                    interfered: ("Stopped".to_string(), "Twice.".to_string()),
                };
                let start = Url::parse("https://sak.example.org/connect-desktop?state=s").unwrap();
                wait(
                    &server,
                    &start,
                    START_PATH,
                    STATE,
                    &pages,
                    &waiting,
                    Duration::from_secs(10),
                )
            });
            Self {
                port,
                cancel,
                result: Some(result),
            }
        }

        /// a GET of `target` with `headers`, the status of the answer
        fn get(&self, target: &str, headers: &str) -> u16 {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", self.port)).unwrap();
            write!(
                stream,
                "GET {target} HTTP/1.1\r\n{headers}Connection: close\r\n\r\n"
            )
            .unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer[9..12].parse().unwrap()
        }

        /// the `Host` of the browser of the app
        fn host(&self) -> String {
            format!("Host: 127.0.0.1:{}\r\n", self.port)
        }

        /// the browser comes back with the token and asks for the page after it
        fn signs_in(self) -> Result<String, LoginError> {
            let host = self.host();
            let callback = format!("/callback?state={STATE}&token=t");
            assert_eq!(self.get(&callback, &host), 302);
            assert_eq!(self.get(DONE_PATH, &host), 200);
            self.end()
        }

        fn end(mut self) -> Result<String, LoginError> {
            self.result.take().unwrap().join().unwrap()
        }

        /// whether the sign-in still waits
        fn waits(&self) -> bool {
            std::thread::sleep(POLL);
            !self.result.as_ref().unwrap().is_finished()
        }
    }

    impl Drop for Loopback {
        fn drop(&mut self) {
            self.cancel.store(true, Ordering::SeqCst);
        }
    }

    const NAVIGATION: &str = "Sec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: document\r\n";

    #[test]
    fn a_request_with_another_host_changes_nothing() {
        let loopback = Loopback::start();
        let port = loopback.port;
        for host in [
            String::new(),
            "Host: 127.0.0.1\r\n".to_string(),
            format!("Host: localhost:{port}\r\n"),
            format!("Host: attacker.example.org:{port}\r\n"),
            format!("Host: 127.0.0.1:{}\r\n", port.wrapping_add(1)),
            format!("Host: 127.0.0.1:{port}\r\nHost: attacker.example.org\r\n"),
        ] {
            assert_eq!(loopback.get(START_PATH, &host), 421, "{host}");
            assert_eq!(
                loopback.get(&format!("/callback?state={STATE}&token=t"), &host),
                421,
                "{host}"
            );
        }
        assert!(loopback.waits());
        // none of them was the first start page, nor a second one
        assert_eq!(loopback.get(START_PATH, &loopback.host()), 302);
        assert_eq!(
            loopback.get(START_PATH, &format!("Host: localhost:{port}\r\n")),
            421
        );
        // the page after the callback wants the host too
        let host = loopback.host();
        let callback = format!("/callback?state={STATE}&token=t");
        assert_eq!(loopback.get(&callback, &host), 302);
        assert_eq!(
            loopback.get(DONE_PATH, &format!("Host: localhost:{port}\r\n")),
            404
        );
        assert_eq!(loopback.get(DONE_PATH, &host), 200);
        assert_eq!(loopback.end(), Ok("t".to_string()));
    }

    #[test]
    fn a_start_page_that_is_no_navigation_changes_nothing() {
        let loopback = Loopback::start();
        let host = loopback.host();
        for fetch in [
            "Sec-Fetch-Mode: no-cors\r\nSec-Fetch-Dest: empty\r\n",
            "Sec-Fetch-Mode: cors\r\nSec-Fetch-Dest: empty\r\n",
            "Sec-Fetch-Mode: no-cors\r\n",
            "Sec-Fetch-Dest: image\r\n",
            // a frame is no page of its own
            "Sec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: iframe\r\n",
        ] {
            assert_eq!(loopback.get(START_PATH, &format!("{host}{fetch}")), 403);
        }
        assert!(loopback.waits());
        assert_eq!(
            loopback.get(START_PATH, &format!("{host}{NAVIGATION}")),
            302
        );
        // nor after the start: the sign-in goes on
        let fetch = "Sec-Fetch-Mode: no-cors\r\nSec-Fetch-Dest: empty\r\n";
        assert_eq!(loopback.get(START_PATH, &format!("{host}{fetch}")), 403);
        let callback = format!("/callback?state={STATE}&token=t");
        assert_eq!(loopback.get(&callback, &format!("{host}{fetch}")), 403);
        assert!(loopback.waits());
        assert_eq!(loopback.signs_in(), Ok("t".to_string()));
    }

    #[test]
    fn a_navigation_to_the_start_page_signs_in() {
        let loopback = Loopback::start();
        let host = loopback.host();
        assert_eq!(
            loopback.get(START_PATH, &format!("{host}{NAVIGATION}")),
            302
        );
        assert_eq!(loopback.signs_in(), Ok("t".to_string()));
    }

    #[test]
    fn a_browser_without_sec_fetch_signs_in() {
        let loopback = Loopback::start();
        assert_eq!(loopback.get(START_PATH, &loopback.host()), 302);
        assert_eq!(loopback.signs_in(), Ok("t".to_string()));
    }

    #[test]
    fn a_second_navigation_to_the_start_page_still_ends_the_sign_in() {
        let loopback = Loopback::start();
        let host = format!("{}{NAVIGATION}", loopback.host());
        assert_eq!(loopback.get(START_PATH, &host), 302);
        assert_eq!(loopback.get(START_PATH, &host), 409);
        assert_eq!(loopback.end(), Err(LoginError::Interfered));
    }

    #[test]
    fn the_start_page_with_a_secret_is_the_only_start_page() {
        let get = tiny_http::Method::Get;
        let start = "/start/c2VjcmV0LW9mLXNpZ24taW4";
        assert_eq!(callback(&get, start, start, "s"), Callback::Start);
        // without its secret, with another one, or with more after it: no start page
        for other in [
            "/start",
            "/start/",
            "/start/c2VjcmV0LW9mLXNpZ24taW5",
            "/start/c2VjcmV0LW9mLXNpZ24taW4/x",
        ] {
            assert_eq!(
                callback(&get, other, start, "s"),
                Callback::Other,
                "{other}"
            );
        }
        assert_eq!(
            callback(&get, &format!("{start}?x=1"), start, "s"),
            Callback::Other
        );
    }

    #[test]
    fn the_user_of_a_connection_is_the_one_of_the_socket_of_the_client() {
        // the browser (uid 1000) from port 54321 to the app on 36901, and the end the app accepted
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:9025 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1001        0 980357 2 0 100 0 0 10 0\n\
   1: 0100007F:D431 0100007F:9025 01 00000000:00000000 00:00000000 00000000  1000        0 980360 1 0 20 4 30 10 -1\n\
   2: 0100007F:9025 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1001        0 980361 1 0 20 4 30 10 -1\n\
   3: C0A80005:D431 0100007F:9025 01 00000000:00000000 00:00000000 00000000     0        0 980362 1 0 20 4 30 10 -1\n";
        assert_eq!(socket_user(table, 0xD431, 0x9025), Some(1000));
        // no such connection
        assert_eq!(socket_user(table, 0xD432, 0x9025), None);
        assert_eq!(socket_user("", 0xD431, 0x9025), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_connection_that_is_not_there_is_not_of_the_user() {
        assert_eq!(peer_user(1, 2), PeerUser::Gone);
    }

    #[test]
    fn secrets_are_the_same_only_when_equal_whatever_their_length() {
        assert!(same("a-state-of-22-chars-xx", "a-state-of-22-chars-xx"));
        assert!(!same("a-state-of-22-chars-xy", "a-state-of-22-chars-xx"));
        // a prefix or a longer one is not the state
        assert!(!same("a-state", "a-state-of-22-chars-xx"));
        assert!(!same("a-state-of-22-chars-xxx", "a-state-of-22-chars-xx"));
        assert!(!same("", "s"));
    }

    #[test]
    fn only_a_get_of_the_callback_with_the_state_counts() {
        let get = tiny_http::Method::Get;
        assert_eq!(
            callback(&get, "/callback?state=s&token=t", "/start", "s"),
            Callback::Token("t".to_string())
        );
        assert_eq!(
            callback(&get, "/callback?state=s&error=cancelled", "/start", "s"),
            Callback::Cancelled
        );
        assert_eq!(
            callback(&get, "/callback?state=x&token=t", "/start", "s"),
            Callback::Other
        );
        assert_eq!(
            callback(&get, "/callback?token=t", "/start", "s"),
            Callback::Other
        );
        assert_eq!(callback(&get, "/start", "/start", "s"), Callback::Start);
        assert_eq!(callback(&get, "/start?x=1", "/start", "s"), Callback::Other);
        assert_eq!(
            callback(&tiny_http::Method::Post, "/start", "/start", "s"),
            Callback::Other
        );
        assert_eq!(
            callback(&get, "/callback?state=s&token=", "/start", "s"),
            Callback::Other
        );
        assert_eq!(
            callback(&get, "/other?state=s&token=t", "/start", "s"),
            Callback::Other
        );
        assert_eq!(
            callback(
                &tiny_http::Method::Post,
                "/callback?state=s&token=t",
                "/start",
                "s"
            ),
            Callback::Other
        );
    }
}
