//! what is special to a kind of resource

use super::*;

#[tokio::test]
async fn a_server_is_created_with_its_primary_ips_and_user_data() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/servers"))
        .and(body_partial_json(json!({
            "name": "backend", "server_type": "cx23", "image": "debian-13", "location": "nbg1",
            "ssh_keys": [7], "volumes": [3], "user_data": "#cloud-config\n",
            "public_net": { "enable_ipv4": true, "enable_ipv6": true, "ipv4": 11, "ipv6": 12 }
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "server": {
                "id": 1, "name": "backend", "status": "initializing",
                "server_type": { "id": 1, "name": "cx23" }, "image": { "id": 2, "name": "debian-13" },
                "location": { "id": 3, "name": "nbg1" },
                "protection": { "delete": false, "rebuild": false }, "volumes": [3],
                "public_net": { "ipv4": { "id": 11, "ip": "1.2.3.4" }, "ipv6": { "id": 12, "ip": "2001:db8::/64" } },
                "private_net": [], "labels": {}
            },
            "action": action(5, "running")["action"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let request = ServerCreate {
        name: "backend".to_string(),
        server_type: ServerType::cx23,
        image: "debian-13".to_string(),
        location: Some(Location::nbg1),
        ssh_keys: vec![7],
        volumes: vec![3],
        firewalls: vec![],
        user_data: Some("#cloud-config\n".to_string()),
        public_net: Some(PublicNetCreate {
            enable_ipv4: true,
            enable_ipv6: true,
            ipv4: Some(11),
            ipv6: Some(12),
        }),
        labels: None,
        start_after_create: None,
    };
    let created = api(&server).servers().create(&request).await.unwrap();

    assert_eq!(created.server.server_type.name, ServerType::cx23);
    assert_eq!(created.server.image_name(), Some("debian-13"));
    assert_eq!(created.server.public_ipv4(), Some("1.2.3.4"));
    assert_eq!(created.server.public_net.ipv4.unwrap().id, Some(11));
    assert_eq!(created.action.id, 5);
}

#[tokio::test]
async fn a_primary_ip_is_created_unassigned_in_a_location() {
    let server = MockServer::start().await;
    let no_assignee = |request: &Request| {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
        body.get("assignee_id").is_none() && body.get("assignee_type").is_none()
    };
    Mock::given(method("POST"))
        .and(path("/primary_ips"))
        .and(body_partial_json(json!({ "name": "backend", "type": "ipv4", "location": "nbg1", "auto_delete": false })))
        .and(no_assignee)
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "primary_ip": {
                "id": 11, "name": "backend", "ip": "1.2.3.4", "type": "ipv4", "assignee_id": null, "assignee_type": "unassigned",
                "auto_delete": false, "protection": { "delete": false }, "location": { "id": 3, "name": "nbg1" }, "labels": {}
            },
            "action": null
        })))
        .expect(1)
        .mount(&server)
        .await;

    let request = PrimaryIpCreate {
        name: "backend".to_string(),
        ip_type: PrimaryIpType::Ipv4,
        assignee_type: None,
        assignee_id: None,
        location: Some(Location::nbg1),
        auto_delete: false,
        labels: None,
    };
    let created = api(&server).primary_ips().create(&request).await.unwrap();

    assert_eq!(created.primary_ip.ip, "1.2.3.4");
    assert_eq!(created.primary_ip.location.name, Location::nbg1);
    assert_eq!(
        created.primary_ip.assignee_type,
        Some(AssigneeType::Unassigned)
    );
    assert!(created.primary_ip.assignee_id.is_none());
    assert!(created.action.is_none());
}

#[tokio::test]
async fn a_volume_is_read_beside_the_actions_of_its_answer_and_updated_with_a_put() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/volumes"))
        .and(body_partial_json(json!({ "name": "data", "size": 10, "location": "nbg1", "format": "ext4", "automount": false })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "action": action(5, "running")["action"],
            "volume": volume(3, "data"),
            "next_actions": []
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/volumes/3"))
        .and(body_partial_json(json!({ "name": "backup" })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "volume": volume(3, "backup") })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let request = VolumeCreate {
        name: "data".to_string(),
        size: 10,
        location: Location::nbg1,
        format: VolumeFormat::Ext4,
        automount: false,
        labels: None,
    };
    let created = api(&server).volumes().create(&request).await.unwrap();
    assert_eq!(created.volume.id, 3);
    assert_eq!(created.volume.format, Some(VolumeFormat::Ext4));
    // the action in which the api finishes the volume is kept, a create waits for it
    assert!(created.action.is_some());

    let update = VolumeUpdate {
        name: Some("backup".to_string()),
        labels: None,
    };
    let updated = api(&server).volumes().update(3, &update).await.unwrap();
    assert_eq!(updated.name, "backup");
}

#[tokio::test]
async fn a_server_delete_answers_its_action_and_none_for_a_404() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/servers/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(action(5, "running")))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/servers/2"))
        .respond_with(error(404, "not_found"))
        .mount(&server)
        .await;

    let action = api(&server).servers().delete(1).await.unwrap().unwrap();
    assert_eq!(action.id, 5);
    assert!(api(&server).servers().delete(2).await.unwrap().is_none());
}

#[tokio::test]
async fn the_protection_of_a_server_covers_the_rebuild_and_that_of_a_volume_does_not() {
    let server = MockServer::start().await;
    let no_rebuild = |request: &Request| {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
        body.get("rebuild").is_none()
    };
    Mock::given(method("POST"))
        .and(path("/servers/1/actions/change_protection"))
        .and(body_partial_json(
            json!({ "delete": true, "rebuild": true }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(action(5, "running")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/volumes/3/actions/change_protection"))
        .and(body_partial_json(json!({ "delete": false })))
        .and(no_rebuild)
        .respond_with(ResponseTemplate::new(201).set_body_json(action(6, "running")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/primary_ips/11/actions/change_protection"))
        .and(body_partial_json(json!({ "delete": true })))
        .and(no_rebuild)
        .respond_with(ResponseTemplate::new(201).set_body_json(action(7, "running")))
        .expect(1)
        .mount(&server)
        .await;

    let api = api(&server);
    assert_eq!(
        api.servers().change_protection(1, true).await.unwrap().id,
        5
    );
    assert_eq!(
        api.volumes().change_protection(3, false).await.unwrap().id,
        6
    );
    assert_eq!(
        api.primary_ips()
            .change_protection(11, true)
            .await
            .unwrap()
            .id,
        7
    );
}

#[tokio::test]
async fn set_labels_changes_and_removes_labels_and_keeps_the_others() {
    let labeled = |labels: Value| {
        json!({ "server": {
            "id": 1, "name": "sak-alpha", "status": "running", "server_type": { "id": 1, "name": "cx23" },
            "image": { "id": 2, "name": "debian-13" }, "location": { "id": 3, "name": "hel1" },
            "protection": { "delete": false, "rebuild": false }, "volumes": [],
            "public_net": { "ipv4": null, "ipv6": null }, "private_net": [], "labels": labels
        } })
    };
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/servers/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(labeled(
            json!({ "keep": "1", "change": "old", "remove": "x" }),
        )))
        .mount(&server)
        .await;
    let updated = json!({ "keep": "1", "change": "new", "add": "2" });
    Mock::given(method("PUT"))
        .and(path("/servers/1"))
        .and(body_json(json!({ "labels": updated })))
        .respond_with(ResponseTemplate::new(200).set_body_json(labeled(updated.clone())))
        .expect(1)
        .mount(&server)
        .await;

    let changes = [
        ("change", Some("new")),
        ("add", Some("2")),
        ("remove", None),
    ];
    let set = api(&server)
        .servers()
        .set_labels(1, &changes)
        .await
        .unwrap();

    assert_eq!(set.unwrap().labels["change"], "new");
    // a server that is gone
    assert!(
        api(&server)
            .servers()
            .set_labels(2, &changes)
            .await
            .unwrap()
            .is_none()
    );
}
