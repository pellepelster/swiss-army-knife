//! the actions and the wait for them

use super::*;

#[tokio::test]
async fn wait_for_action_polls_until_success() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/servers/actions/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(action(5, "running")))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/servers/actions/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(action(5, "success")))
        .mount(&server)
        .await;

    let running =
        serde_json::from_value::<crate::hetzner::api::model::ActionResponse>(action(5, "running"))
            .unwrap()
            .action;
    let done = api(&server)
        .servers()
        .wait_for_action(&running)
        .await
        .unwrap();

    assert_eq!(done.status, crate::hetzner::api::ActionStatus::Success);
    assert_eq!(done.progress, 100);
}

#[tokio::test]
async fn a_failed_action_is_an_error_and_a_running_one_times_out() {
    let server = MockServer::start().await;
    let mut failed = action(6, "error");
    failed["action"]["error"] = json!({ "code": "server_error", "message": "no capacity" });
    Mock::given(method("GET"))
        .and(path("/servers/actions/6"))
        .respond_with(ResponseTemplate::new(200).set_body_json(failed))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/servers/actions/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(action(7, "running")))
        .expect(3)
        .mount(&server)
        .await;

    let error = api(&server)
        .wait_for_action("servers", 6)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "action 'create_server' (6) failed: no capacity (server_error)"
    );

    let error = api(&server)
        .wait_for_action("servers", 7)
        .await
        .unwrap_err();
    assert!(
        matches!(error, ApiError::ActionTimeout { id: 7, .. }),
        "{error}"
    );
}

#[tokio::test]
async fn the_actions_of_a_kind_post_to_their_command_with_or_without_a_body() {
    let server = MockServer::start().await;
    let no_body = |request: &Request| request.body.is_empty();
    for (action_path, id) in [
        ("/servers/1/actions/poweron", 1),
        ("/servers/1/actions/shutdown", 2),
        ("/volumes/3/actions/detach", 3),
        ("/primary_ips/11/actions/unassign", 4),
    ] {
        Mock::given(method("POST"))
            .and(path(action_path))
            .and(no_body)
            .respond_with(ResponseTemplate::new(201).set_body_json(action(id, "running")))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/volumes/3/actions/attach"))
        .and(body_partial_json(
            json!({ "server": 1, "automount": false }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(action(5, "running")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/primary_ips/11/actions/assign"))
        .and(body_partial_json(
            json!({ "assignee_id": 1, "assignee_type": "server" }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(action(6, "running")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/servers/1/actions/change_type"))
        .and(body_partial_json(
            json!({ "server_type": "cx33", "upgrade_disk": false }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(action(7, "running")))
        .expect(1)
        .mount(&server)
        .await;

    let api = api(&server);
    assert_eq!(api.servers().power_on(1).await.unwrap().id, 1);
    assert_eq!(api.servers().shutdown(1).await.unwrap().id, 2);
    assert_eq!(api.volumes().detach(3).await.unwrap().id, 3);
    assert_eq!(api.primary_ips().unassign(11).await.unwrap().id, 4);
    assert_eq!(api.volumes().attach(3, 1, false).await.unwrap().id, 5);
    assert_eq!(api.primary_ips().assign(11, 1).await.unwrap().id, 6);
    assert_eq!(
        api.servers()
            .change_type(1, ServerType::cx33, false)
            .await
            .unwrap()
            .id,
        7
    );
}

#[tokio::test]
async fn the_rules_of_a_firewall_are_set_with_one_action_per_server_and_waited_for() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/firewalls/4/actions/set_rules"))
        .and(body_partial_json(
            json!({ "rules": [{ "direction": "in", "protocol": "tcp", "port": "22" }] }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "actions": [action(5, "running")["action"], action(6, "running")["action"]]
        })))
        .expect(1)
        .mount(&server)
        .await;
    for id in [5, 6] {
        Mock::given(method("GET"))
            .and(path(format!("/firewalls/actions/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(action(id, "success")))
            .expect(1)
            .mount(&server)
            .await;
    }

    let rule = FirewallRule {
        direction: RuleDirection::In,
        protocol: RuleProtocol::Tcp,
        port: Some("22".to_string()),
        source_ips: vec!["0.0.0.0/0".to_string()],
        destination_ips: vec![],
        description: None,
    };
    let api = api(&server);
    let firewalls = api.firewalls();
    let actions = firewalls.set_rules(4, &[rule]).await.unwrap();
    assert_eq!(
        actions.iter().map(|action| action.id).collect::<Vec<_>>(),
        vec![5, 6]
    );
    firewalls.wait_for_actions(&actions).await.unwrap();
}
