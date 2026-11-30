//! the values of a backup plan as a save sends them, for the window and the command line: what it
//! keeps, its excludes, and when they go along

use crate::core::api::{self, PLANS};
use crate::core::excludes::Excludes;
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
    /// the values of a backup plan of the api; an instance from before the excludes answers none
    pub fn of(plan: &Value) -> Result<PlanValues, ApiError> {
        let excludes = Excludes::of(plan);
        let mut plan = plan.clone();
        plan["excludes"] = json!(excludes.patterns);
        plan["excludeCaches"] = json!(excludes.caches);
        serde_json::from_value(plan).map_err(|error| ApiError::Failed {
            message: error.to_string(),
        })
    }

    /// whether a save sends the excludes. An instance from before them refuses a request with a
    /// field it does not know, so they go along only when there are some, or when the plan as it is
    /// (`before`, none for a new one) shows that the instance knows them
    fn sends_excludes(&self, before: Option<&Value>) -> bool {
        !self.excludes.is_empty() || self.exclude_caches || before.is_some_and(knows_excludes)
    }

    /// the body of a save
    fn body(&self, before: Option<&Value>) -> Value {
        let mut body = json!(self);
        if !self.sends_excludes(before)
            && let Some(fields) = body.as_object_mut()
        {
            fields.remove("excludes");
            fields.remove("excludeCaches");
        }
        body
    }

    /// why a save failed: an instance from before the excludes can not read a request with them
    /// and calls it malformed
    fn failure(&self, before: Option<&Value>, error: ApiError) -> PlanError {
        let unknown = self.sends_excludes(before) && !before.is_some_and(knows_excludes);
        match &error {
            ApiError::Refused {
                status: 400,
                errors,
            } if unknown
                && errors
                    .iter()
                    .any(|each| each.code == "api.malformed_request") =>
            {
                PlanError::ExcludesUnsupported
            }
            _ => PlanError::Api(error),
        }
    }
}

/// whether the instance that answered `plan` knows the excludes
fn knows_excludes(plan: &Value) -> bool {
    !plan["excludes"].is_null() || !plan["excludeCaches"].is_null()
}

/// why a backup plan was not saved or deleted; the page gets an error of the api as from every other call
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanError {
    /// the instance is from before the excludes
    ExcludesUnsupported,
    /// the backup plan is one of another computer (BACKUP-5)
    OtherComputer { host: String },
    #[serde(untagged)]
    Api(ApiError),
}

impl From<ApiError> for PlanError {
    fn from(error: ApiError) -> Self {
        PlanError::Api(error)
    }
}

pub async fn create(sessions: &SessionManager, values: &PlanValues) -> Result<Value, PlanError> {
    api::send(sessions, reqwest::Method::POST, PLANS, &values.body(None))
        .await
        .map_err(|error| values.failure(None, error))
}

/// saves the backup plan `id` of this computer. It is read before: the host of the plan as it is
/// counts, not the one of `values`, and stays (BACKUP-5); and whether its instance knows the excludes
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
    let body = values.body(Some(&before));
    api::send(sessions, reqwest::Method::PUT, &path, &body)
        .await
        .map_err(|error| values.failure(Some(&before), error))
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
    use sak_desktop_shared::api::ApiErrorMessage;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// a plan as an instance from before the excludes answers it
    fn old() -> Value {
        json!({
            "id": 3, "name": "home", "repositoryId": 1, "host": "pc", "paths": ["/home"],
            "keepDaily": 7,
        })
    }

    fn malformed() -> ApiError {
        ApiError::Refused {
            status: 400,
            errors: vec![ApiErrorMessage {
                code: "api.malformed_request".to_string(),
                message: "The request is malformed.".to_string(),
            }],
        }
    }

    #[test]
    fn the_values_of_a_plan_are_read_and_sent_as_the_api_has_them() {
        let values = PlanValues::of(&old()).unwrap();
        assert_eq!(values.keeps.keep_daily, Some(7));
        assert_eq!(
            values.body(Some(&old())),
            json!({
                "name": "home", "repositoryId": 1, "host": "pc", "paths": ["/home"],
                "keepLast": null, "keepDaily": 7, "keepWeekly": null, "keepMonthly": null,
                "keepYearly": null,
            })
        );
        assert!(PlanValues::of(&json!({ "name": "home" })).is_err());
    }

    #[test]
    fn the_excludes_go_along_when_there_are_some_or_the_instance_knows_them() {
        let none = PlanValues::of(&old()).unwrap();
        assert!(!none.sends_excludes(None));
        assert!(!none.sends_excludes(Some(&old())));
        // emptied: the instance must get the empty ones
        let mut known = old();
        known["excludes"] = json!("node_modules");
        known["excludeCaches"] = json!(false);
        let body = none.body(Some(&known));
        assert_eq!(body["excludes"], json!(""));
        assert_eq!(body["excludeCaches"], json!(false));
        let some = PlanValues {
            exclude_caches: true,
            ..none
        };
        assert_eq!(some.body(None)["excludeCaches"], json!(true));
    }

    #[test]
    fn only_an_instance_that_may_not_know_the_excludes_is_said_not_to() {
        let none = PlanValues::of(&old()).unwrap();
        let some = PlanValues {
            excludes: "node_modules".to_string(),
            ..none.clone()
        };
        let mut known = old();
        known["excludes"] = json!("");
        let unsupported = PlanError::ExcludesUnsupported;
        assert_eq!(some.failure(None, malformed()), unsupported);
        assert_eq!(some.failure(Some(&old()), malformed()), unsupported);
        let api = PlanError::Api(malformed());
        assert_eq!(some.failure(Some(&known), malformed()), api);
        assert_eq!(none.failure(None, malformed()), api);
        assert_eq!(
            some.failure(None, ApiError::SignedOut),
            PlanError::Api(ApiError::SignedOut)
        );
        // the page tells them apart by their kind
        assert_eq!(
            json!(unsupported),
            json!({ "kind": "excludes_unsupported" })
        );
        assert_eq!(json!(api), json!(malformed()));
    }

    /// a session at a mock instance that has the plan 3 of the computer `host`
    async fn instance(host: &str) -> (SessionManager, MockServer) {
        let server = MockServer::start().await;
        let mut plan = old();
        plan["host"] = json!(host);
        let api = format!("{}/api/v1", server.uri());
        let user = json!({
            "username": "anna@example.org", "name": null, "expiresAt": null, "roles": ["user"],
        });
        for (at, answer) in [
            ("/.well-known/sak.json", json!({ "api": api })),
            ("/api/v1/auth/who-am-i", user),
            ("/api/v1/restic/plans/3", plan),
        ] {
            Mock::given(method("GET"))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(answer))
                .mount(&server)
                .await;
        }
        for (verb, answer) in [
            ("PUT", ResponseTemplate::new(200).set_body_json(old())),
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
                ..PlanValues::of(&old()).unwrap()
            };
            assert_eq!(update(&sessions, 3, &values).await, Err(refused.clone()));
        }
        assert_eq!(delete(&sessions, 3).await, Err(refused.clone()));
        assert_eq!(writes(&server).await, []);
        assert_eq!(
            json!(refused),
            json!({ "kind": "other_computer", "host": other })
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plan_of_this_computer_is_changed_and_deleted_and_stays_of_it() {
        let (sessions, server) = instance(&api::host()).await;
        // values that name another computer do not move the plan to it
        let values = PlanValues {
            host: "another".to_string(),
            name: "renamed".to_string(),
            ..PlanValues::of(&old()).unwrap()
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
