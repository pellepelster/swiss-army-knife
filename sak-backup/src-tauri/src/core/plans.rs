//! the values of a backup plan as a save sends them, for the window and the command line: what it
//! keeps and its excludes

use crate::core::api::{self, PLANS};
use sak_desktop_shared::api::ApiError;
use sak_desktop_shared::session::SessionManager;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// how many snapshots a run keeps, each from 1 to 1000 (BACKUP-8); all none keeps every snapshot
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Keeps {
    pub keep_last: Option<u64>,
    pub keep_daily: Option<u64>,
    pub keep_weekly: Option<u64>,
    pub keep_monthly: Option<u64>,
    pub keep_yearly: Option<u64>,
}

impl Keeps {
    /// what a new backup plan keeps unless told: 7 daily, 4 weekly and 12 monthly snapshots
    pub const NEW_PLAN: Keeps = Keeps {
        keep_last: None,
        keep_daily: Some(7),
        keep_weekly: Some(4),
        keep_monthly: Some(12),
        keep_yearly: None,
    };
}

/// the values of a backup plan the user sets
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanValues {
    pub name: String,
    pub repository_id: u64,
    pub host: String,
    pub paths: Vec<String>,
    #[serde(flatten)]
    pub keeps: Keeps,
    pub excludes: String,
    pub exclude_caches: bool,
}

impl PlanValues {
    /// the values of a backup plan of the api
    pub fn of(plan: &Value) -> Result<PlanValues, ApiError> {
        serde_json::from_value(plan.clone()).map_err(|error| ApiError::Failed {
            message: error.to_string(),
        })
    }
}

/// why a backup plan was not saved or deleted
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    /// the backup plan is one of another computer (BACKUP-5)
    OtherComputer {
        host: String,
    },
    Api(ApiError),
}

impl From<ApiError> for PlanError {
    fn from(error: ApiError) -> Self {
        PlanError::Api(error)
    }
}

pub async fn create(sessions: &SessionManager, values: &PlanValues) -> Result<Value, PlanError> {
    Ok(api::send(sessions, reqwest::Method::POST, PLANS, &json!(values)).await?)
}

/// saves the backup plan `id` of this computer. It is read before: the host of the plan as it is
/// counts, not the one of `values`, and stays (BACKUP-5)
pub async fn update(
    sessions: &SessionManager,
    id: u64,
    values: &PlanValues,
) -> Result<Value, PlanError> {
    let before = api::plan(sessions, id).await?;
    let host = api::own_host(&before).map_err(|host| PlanError::OtherComputer { host })?;
    let values = PlanValues {
        host,
        ..values.clone()
    };
    let path = format!("{PLANS}/{id}");
    Ok(api::send(sessions, reqwest::Method::PUT, &path, &json!(values)).await?)
}

/// deletes the backup plan `id` of this computer (BACKUP-5), read before for its host; its
/// repository and its snapshots stay
pub async fn delete(sessions: &SessionManager, id: u64) -> Result<(), PlanError> {
    let plan = api::plan(sessions, id).await?;
    api::own_host(&plan).map_err(|host| PlanError::OtherComputer { host })?;
    api::delete(sessions, &format!("{PLANS}/{id}")).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sak_desktop_shared::address::Address;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// a plan as the api answers it
    fn plan() -> Value {
        json!({
            "id": 3, "name": "home", "repositoryId": 1, "host": "pc", "paths": ["/home"],
            "keepDaily": 7, "excludes": "", "excludeCaches": false,
        })
    }

    #[test]
    fn the_values_of_a_plan_are_read_and_sent_as_the_api_has_them_with_empty_excludes_too() {
        let values = PlanValues::of(&plan()).unwrap();
        assert_eq!(values.keeps.keep_daily, Some(7));
        assert_eq!(
            json!(values),
            json!({
                "name": "home", "repositoryId": 1, "host": "pc", "paths": ["/home"],
                "keepLast": null, "keepDaily": 7, "keepWeekly": null, "keepMonthly": null,
                "keepYearly": null, "excludes": "", "excludeCaches": false,
            })
        );
        // never read as empty: a save would remove the ones of the plan
        for field in ["name", "excludes", "excludeCaches"] {
            let mut without = plan();
            without.as_object_mut().unwrap().remove(field);
            assert!(PlanValues::of(&without).is_err(), "{field}");
        }
    }

    /// a session at a mock instance that has the plan 3 of the computer `host`
    async fn instance(host: &str) -> (SessionManager, MockServer) {
        let server = MockServer::start().await;
        let mut answer = plan();
        answer["host"] = json!(host);
        let api = format!("{}/api/v1", server.uri());
        let user = json!({
            "username": "anna@example.org", "name": null, "expiresAt": null, "roles": ["user"],
        });
        for (at, answer) in [
            ("/.well-known/sak.json", json!({ "api": api })),
            ("/api/v1/auth/who-am-i", user),
            ("/api/v1/restic/plans/3", answer),
        ] {
            Mock::given(method("GET"))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(answer))
                .mount(&server)
                .await;
        }
        for (verb, answer) in [
            ("PUT", ResponseTemplate::new(200).set_body_json(plan())),
            ("DELETE", ResponseTemplate::new(204)),
        ] {
            Mock::given(method(verb))
                .and(path("/api/v1/restic/plans/3"))
                .respond_with(answer)
                .mount(&server)
                .await;
        }
        let sessions = SessionManager::default();
        let address = Address::parse_with(&server.uri(), true).unwrap();
        sessions
            .use_token(address, "token".to_string())
            .await
            .unwrap();
        (sessions, server)
    }

    /// the requests that change something, each with its body
    async fn writes(server: &MockServer) -> Vec<(String, Value)> {
        let requests = server.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|request| request.method.as_str() != "GET")
            .map(|request| {
                let body = serde_json::from_slice(&request.body).unwrap_or_default();
                (request.method.to_string(), body)
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plan_of_another_computer_is_neither_changed_nor_deleted() {
        let other = format!("not-{}", api::host());
        let (sessions, server) = instance(&other).await;
        let refused = PlanError::OtherComputer {
            host: other.clone(),
        };
        // also when the values name this computer: the plan as it is counts
        for host in [other.clone(), api::host()] {
            let values = PlanValues {
                host,
                ..PlanValues::of(&plan()).unwrap()
            };
            assert_eq!(update(&sessions, 3, &values).await, Err(refused.clone()));
        }
        assert_eq!(delete(&sessions, 3).await, Err(refused.clone()));
        assert_eq!(writes(&server).await, []);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plan_of_this_computer_is_changed_and_deleted_and_stays_of_it() {
        let (sessions, server) = instance(&api::host()).await;
        // values that name another computer do not move the plan to it
        let values = PlanValues {
            host: "another".to_string(),
            name: "renamed".to_string(),
            ..PlanValues::of(&plan()).unwrap()
        };
        update(&sessions, 3, &values).await.unwrap();
        delete(&sessions, 3).await.unwrap();

        let writes = writes(&server).await;
        let methods: Vec<&str> = writes.iter().map(|(method, _)| method.as_str()).collect();
        assert_eq!(methods, ["PUT", "DELETE"]);
        assert_eq!(writes[0].1["name"], json!("renamed"));
        assert_eq!(writes[0].1["host"], json!(api::host()));
    }
}
