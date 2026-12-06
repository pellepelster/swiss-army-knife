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
    /// the machine ID of the computer (BK-12); the app puts in the one of this computer
    #[serde(default)]
    pub machine: String,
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
        /// another computer of the host name of this one (BK-12)
        same_name: bool,
    },
    /// the machine ID of this computer can not be read (BACKUP-5)
    NoMachine {
        error: String,
    },
    /// a path restic cannot be given as it is (DA-87): one that is not text, which comes here with
    /// the replacement character of a lossy conversion, or one with a line break, which
    /// --files-from-verbatim reads as two paths. Each run would skip it without a word
    PathUnusable {
        path: String,
    },
    Api(ApiError),
}

impl From<api::NotOwn> for PlanError {
    fn from(not_own: api::NotOwn) -> Self {
        match not_own {
            api::NotOwn::Other { host, same_name } => PlanError::OtherComputer { host, same_name },
            api::NotOwn::NoMachine(error) => PlanError::NoMachine { error },
        }
    }
}

impl From<ApiError> for PlanError {
    fn from(error: ApiError) -> Self {
        PlanError::Api(error)
    }
}

/// the first path of `values` that restic cannot be given as it is
fn usable(values: &PlanValues) -> Result<(), PlanError> {
    match values
        .paths
        .iter()
        .find(|path| path.contains(['\n', '\r', char::REPLACEMENT_CHARACTER]))
    {
        Some(path) => Err(PlanError::PathUnusable {
            path: path.escape_debug().to_string(),
        }),
        None => Ok(()),
    }
}

/// creates a backup plan of this computer: its host name and its machine ID, whatever `values` say
pub async fn create(sessions: &SessionManager, values: &PlanValues) -> Result<Value, PlanError> {
    usable(values)?;
    let machine =
        crate::core::machine::machine().map_err(|error| PlanError::NoMachine { error })?;
    let values = PlanValues {
        host: api::host(),
        machine,
        ..values.clone()
    };
    Ok(api::send(sessions, reqwest::Method::POST, PLANS, &json!(values)).await?)
}

/// saves the backup plan `id` of this computer. It is read before: only one of this computer by its
/// machine ID is saved, with the host name of now, whatever `values` say (BACKUP-5)
pub async fn update(
    sessions: &SessionManager,
    id: u64,
    values: &PlanValues,
) -> Result<Value, PlanError> {
    usable(values)?;
    let before = api::plan(sessions, id).await?;
    let machine = api::own_machine(&before)?;
    let values = PlanValues {
        host: api::host(),
        machine,
        ..values.clone()
    };
    let path = format!("{PLANS}/{id}");
    Ok(api::send(sessions, reqwest::Method::PUT, &path, &json!(values)).await?)
}

/// deletes the backup plan `id` of this computer (BACKUP-5), read before for its machine ID; its
/// repository and its snapshots stay
pub async fn delete(sessions: &SessionManager, id: u64) -> Result<(), PlanError> {
    let plan = api::plan(sessions, id).await?;
    api::own_machine(&plan)?;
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
    fn a_path_that_is_not_text_or_has_a_line_break_is_refused() {
        let with = |path: &str| PlanValues {
            paths: vec!["/home".to_string(), path.to_string()],
            ..PlanValues::of(&plan()).unwrap()
        };
        assert_eq!(usable(&with("/home/anna/Bilder Ü")), Ok(()));
        for path in ["/home/a\nb", "/home/a\rb", "/home/\u{FFFD}.txt"] {
            assert_eq!(
                usable(&with(path)),
                Err(PlanError::PathUnusable {
                    path: path.escape_debug().to_string()
                }),
            );
        }
    }

    #[tokio::test]
    async fn a_plan_with_such_a_path_is_neither_created_nor_saved() {
        // nothing is sent
        let (sessions, server) = instance("pc", OTHER_MACHINE).await;
        let values = PlanValues {
            paths: vec!["/home/a\nb".to_string()],
            ..PlanValues::of(&plan()).unwrap()
        };
        let refused = |result: Result<Value, PlanError>| {
            matches!(result, Err(PlanError::PathUnusable { .. }))
        };
        assert!(refused(create(&sessions, &values).await));
        assert!(refused(update(&sessions, 3, &values).await));
        assert_eq!(writes(&server).await, []);
    }

    #[test]
    fn the_values_of_a_plan_are_read_and_sent_as_the_api_has_them_with_empty_excludes_too() {
        let values = PlanValues::of(&plan()).unwrap();
        assert_eq!(values.keeps.keep_daily, Some(7));
        assert_eq!(
            json!(values),
            json!({
                "name": "home", "repositoryId": 1, "host": "pc", "machine": "", "paths": ["/home"],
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

    /// a machine ID of another computer
    const OTHER_MACHINE: &str = "fedcba9876543210fedcba9876543210";

    fn this_machine() -> String {
        crate::core::machine::machine().unwrap()
    }

    /// a session at a mock instance that has the plan 3 of the computer `host` with `machine`
    async fn instance(host: &str, machine: &str) -> (SessionManager, MockServer) {
        let server = MockServer::start().await;
        let mut answer = plan();
        answer["host"] = json!(host);
        answer["machine"] = json!(machine);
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
    async fn a_new_plan_is_one_of_this_computer_whatever_the_values_say() {
        let (sessions, server) = instance("pc", OTHER_MACHINE).await;
        let values = PlanValues {
            host: "another".to_string(),
            machine: OTHER_MACHINE.to_string(),
            ..PlanValues::of(&plan()).unwrap()
        };
        // the mock answers no POST; what was sent counts
        let _ = create(&sessions, &values).await;
        let writes = writes(&server).await;
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].1["host"], json!(api::host()));
        assert_eq!(writes[0].1["machine"], json!(this_machine()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plan_of_another_computer_is_neither_changed_nor_deleted() {
        let other = format!("not-{}", api::host());
        // by its machine ID: also one of the host name of this computer (BK-12), and one made
        // before the machine IDs, which is of no computer
        for (host, machine, same_name) in [
            (other.clone(), OTHER_MACHINE, false),
            (api::host(), OTHER_MACHINE, true),
            (api::host(), "", true),
        ] {
            let (sessions, server) = instance(&host, machine).await;
            let refused = PlanError::OtherComputer {
                host: host.clone(),
                same_name,
            };
            // also when the values name this computer: the plan as it is counts
            let values = PlanValues {
                host: api::host(),
                machine: this_machine(),
                ..PlanValues::of(&plan()).unwrap()
            };
            assert_eq!(update(&sessions, 3, &values).await, Err(refused.clone()));
            assert_eq!(delete(&sessions, 3).await, Err(refused.clone()));
            assert_eq!(writes(&server).await, []);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plan_of_this_computer_is_changed_and_deleted_and_stays_of_it() {
        // another host name: the computer was renamed, its machine ID stays
        let (sessions, server) = instance("old-name", &this_machine()).await;
        // values that name another computer do not move the plan to it
        let values = PlanValues {
            host: "another".to_string(),
            machine: OTHER_MACHINE.to_string(),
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
        assert_eq!(writes[0].1["machine"], json!(this_machine()));
    }
}
