//! the requests, their pages and their errors

use super::*;

fn page(key: &str, items: Vec<Value>, page: u32, next_page: Option<u32>) -> Value {
    json!({
        key: items,
        "meta": { "pagination": { "page": page, "per_page": 50, "next_page": next_page, "total_entries": 3 } }
    })
}

#[tokio::test]
async fn get_by_name_lists_with_the_name_filter_and_the_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys"))
        .and(query_param("name", "admin"))
        .and(query_param("page", "1"))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            "ssh_keys",
            vec![ssh_key(7, "admin")],
            1,
            None,
        )))
        .expect(1)
        .mount(&server)
        .await;

    let key = api(&server)
        .ssh_keys()
        .get_by_name("admin")
        .await
        .unwrap()
        .unwrap();

    assert_eq!(key.id, 7);
    assert_eq!(key.labels["app"], "sak");
}

#[tokio::test]
async fn an_empty_list_is_none() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page("ssh_keys", vec![], 1, None)))
        .mount(&server)
        .await;

    assert!(
        api(&server)
            .ssh_keys()
            .get_by_name("none")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn list_follows_the_pages() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys"))
        .and(query_param("page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            "ssh_keys",
            vec![ssh_key(1, "a"), ssh_key(2, "b")],
            1,
            Some(2),
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(
            "ssh_keys",
            vec![ssh_key(3, "c")],
            2,
            None,
        )))
        .mount(&server)
        .await;

    let keys = api(&server)
        .ssh_keys()
        .list(&ListQuery::new())
        .await
        .unwrap();

    assert_eq!(
        keys.iter().map(|key| key.id).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
}

#[tokio::test]
async fn get_by_id_is_none_for_a_404() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys/9"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(json!({ "error": { "code": "not_found", "message": "gone" } })),
        )
        .mount(&server)
        .await;

    assert!(api(&server).ssh_keys().get(9).await.unwrap().is_none());
}

#[tokio::test]
async fn create_posts_the_body_and_reads_the_wrapped_answer() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ssh_keys"))
        .and(body_partial_json(json!({ "name": "admin", "public_key": "ssh-ed25519 AAAA", "labels": { "app": "sak" } })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "ssh_key": ssh_key(7, "admin") })))
        .expect(1)
        .mount(&server)
        .await;

    let request = SshKeyCreate {
        name: "admin".to_string(),
        public_key: "ssh-ed25519 AAAA".to_string(),
        labels: Some([("app".to_string(), "sak".to_string())].into()),
    };
    let key = api(&server).ssh_keys().create(&request).await.unwrap();

    assert_eq!(key.id, 7);
}

#[tokio::test]
async fn delete_is_true_when_deleted_and_false_for_a_404() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/ssh_keys/7"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/ssh_keys/8"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(json!({ "error": { "code": "not_found", "message": "gone" } })),
        )
        .mount(&server)
        .await;

    assert!(api(&server).ssh_keys().delete(7).await.unwrap());
    assert!(!api(&server).ssh_keys().delete(8).await.unwrap());
}

#[tokio::test]
async fn an_api_error_carries_its_code_and_message() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/ssh_keys"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({
            "error": { "code": "uniqueness_error", "message": "SSH key with the same fingerprint already exists" }
        })))
        .mount(&server)
        .await;

    let request = SshKeyCreate {
        name: "admin".to_string(),
        public_key: "ssh-ed25519 AAAA".to_string(),
        labels: None,
    };
    let error = api(&server).ssh_keys().create(&request).await.unwrap_err();

    assert_eq!(error.code(), Some(ErrorCode::UniquenessError));
    assert_eq!(
        error.to_string(),
        "ssh_keys: SSH key with the same fingerprint already exists (UniquenessError)"
    );
}

#[tokio::test]
async fn an_unknown_error_code_and_a_non_json_error_are_errors_too() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys/1"))
        .respond_with(
            ResponseTemplate::new(422)
                .set_body_json(json!({ "error": { "code": "brand_new", "message": "no" } })),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ssh_keys/2"))
        .respond_with(ResponseTemplate::new(502).set_body_string("bad gateway"))
        .mount(&server)
        .await;

    assert_eq!(
        api(&server).ssh_keys().get(1).await.unwrap_err().code(),
        Some(ErrorCode::Unknown)
    );
    let error = api(&server).ssh_keys().get(2).await.unwrap_err();
    assert!(
        matches!(error, ApiError::Unexpected { status: 502, .. }),
        "{error}"
    );
}

#[tokio::test]
async fn an_answer_without_its_key_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/volumes/3"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "server": volume(3, "data") })),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/volumes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "volumes": [] })))
        .mount(&server)
        .await;

    let error = api(&server).volumes().get(3).await.unwrap_err();
    assert!(matches!(error, ApiError::Request { .. }), "{error}");

    let error = api(&server)
        .volumes()
        .list(&ListQuery::new())
        .await
        .unwrap_err();
    assert!(matches!(error, ApiError::Request { .. }), "{error}");
}
