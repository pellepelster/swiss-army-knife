//! the requests that are sent again

use super::*;

#[tokio::test]
async fn a_rate_limited_request_is_sent_again() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys/7"))
        .respond_with(ResponseTemplate::new(429).set_body_json(
            json!({ "error": { "code": "rate_limit_exceeded", "message": "slow down" } }),
        ))
        .up_to_n_times(2)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys/7"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "ssh_key": ssh_key(7, "admin") })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let key = api(&server).ssh_keys().get(7).await.unwrap().unwrap();

    assert_eq!(key.name, "admin");
}

#[tokio::test]
async fn a_request_rate_limited_for_good_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys/7"))
        .respond_with(ResponseTemplate::new(429).set_body_json(
            json!({ "error": { "code": "rate_limit_exceeded", "message": "slow down" } }),
        ))
        .expect(3)
        .mount(&server)
        .await;

    let error = api(&server).ssh_keys().get(7).await.unwrap_err();

    assert_eq!(error.code(), Some(ErrorCode::RateLimitExceeded));
}

fn create_request() -> SshKeyCreate {
    SshKeyCreate {
        name: "admin".to_string(),
        public_key: "ssh-ed25519 AAAA".to_string(),
        labels: None,
    }
}

#[tokio::test]
async fn a_read_is_sent_again_after_a_server_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys/7"))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .up_to_n_times(2)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys/7"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "ssh_key": ssh_key(7, "admin") })),
        )
        .expect(1)
        .mount(&server)
        .await;

    assert_eq!(
        api(&server).ssh_keys().get(7).await.unwrap().unwrap().name,
        "admin"
    );
}

#[tokio::test]
async fn a_create_is_not_sent_again_after_a_server_error() {
    // hetzner may have created the key before it failed, a second create would make another
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ssh_keys"))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .expect(1)
        .mount(&server)
        .await;

    let error = api(&server)
        .ssh_keys()
        .create(&create_request())
        .await
        .unwrap_err();
    assert!(
        matches!(error, ApiError::Unexpected { status: 503, .. }),
        "{error}"
    );
}

#[tokio::test]
async fn a_request_on_a_locked_or_conflicting_resource_is_sent_again() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ssh_keys"))
        .respond_with(error(423, "locked"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/ssh_keys"))
        .respond_with(error(409, "conflict"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/ssh_keys"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(json!({ "ssh_key": ssh_key(7, "admin") })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let key = api(&server)
        .ssh_keys()
        .create(&create_request())
        .await
        .unwrap();
    assert_eq!(key.name, "admin");
}

#[tokio::test]
async fn a_conflict_of_another_kind_is_an_error_at_once() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ssh_keys"))
        .respond_with(error(409, "uniqueness_error"))
        .expect(1)
        .mount(&server)
        .await;

    let error = api(&server)
        .ssh_keys()
        .create(&create_request())
        .await
        .unwrap_err();
    // the answer read for its code is the error, its message too
    assert_eq!(error.code(), Some(ErrorCode::UniquenessError));
    assert!(error.to_string().contains("busy"), "{error}");
}

#[tokio::test]
async fn a_read_is_sent_again_after_a_connection_error() {
    // a listener that closes every connection at once: every attempt fails, the last one is the
    // error
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let connections = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = connections.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(stream);
        }
    });
    let api = HetznerApi::with_base_url(TOKEN, &format!("http://{address}")).with_retry(
        Backoff::new(3, Duration::from_millis(1), Duration::from_millis(2)),
    );

    let error = api.ssh_keys().get(7).await.unwrap_err();

    assert!(matches!(error, ApiError::Request { .. }), "{error}");
    assert_eq!(connections.load(std::sync::atomic::Ordering::SeqCst), 3);
}

#[tokio::test]
async fn a_backoff_of_zero_attempts_tries_once() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys/7"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "ssh_key": ssh_key(7, "admin") })),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/servers/actions/8"))
        .respond_with(ResponseTemplate::new(200).set_body_json(action(8, "running")))
        .expect(1)
        .mount(&server)
        .await;
    let none = Backoff::new(0, Duration::ZERO, Duration::ZERO);
    let api = HetznerApi::with_base_url(TOKEN, &server.uri())
        .with_retry(none)
        .with_wait(none);

    assert!(api.ssh_keys().get(7).await.unwrap().is_some());
    let error = api.wait_for_action("servers", 8).await.unwrap_err();
    assert!(
        matches!(error, ApiError::ActionTimeout { id: 8, .. }),
        "{error}"
    );
}

#[test]
fn a_rate_limit_waits_until_its_reset_within_bounds() {
    let response = |reset: Option<u64>| {
        let mut response = http::Response::new(String::new());
        *response.status_mut() = http::StatusCode::TOO_MANY_REQUESTS;
        if let Some(reset) = reset {
            response
                .headers_mut()
                .insert("ratelimit-reset", reset.to_string().parse().unwrap());
        }
        reqwest::Response::from(response)
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let backoff = Duration::from_secs(1);
    // in 5 seconds; about now, at least the backoff; far away, at most a minute; none, the backoff
    let in_five = crate::hetzner::api::rate_limit_delay(&response(Some(now + 5)), backoff);
    assert!(
        in_five > Duration::from_secs(3) && in_five <= Duration::from_secs(5),
        "{in_five:?}"
    );
    assert_eq!(
        crate::hetzner::api::rate_limit_delay(&response(Some(now)), backoff),
        backoff
    );
    assert_eq!(
        crate::hetzner::api::rate_limit_delay(&response(Some(now + 3600)), backoff),
        Duration::from_secs(60)
    );
    assert_eq!(
        crate::hetzner::api::rate_limit_delay(&response(None), backoff),
        backoff
    );
}
