//! the commands of the repositories: create, list, and forget the password of one

use super::*;

pub(super) async fn repo(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    command: RepoCommand,
) -> Result<(), Failure> {
    match command {
        RepoCommand::Create { description } => create_repository(sessions, &description).await,
        RepoCommand::List => list_repositories(sessions).await,
        RepoCommand::ForgetPassword { name } => {
            say!("{}", forget_password(sessions, passwords, &name).await?);
            Ok(())
        }
    }
}

/// creates a repository
async fn create_repository(sessions: &SessionManager, description: &str) -> Result<(), Failure> {
    let created = api::create_repository(sessions, description)
        .await
        .map_err(|error| api_message(&error))?;
    say!(
        "{}",
        t!(
            "cli.repository_created",
            description = text(&created["description"]),
            name = text(&created["name"]),
            url = text(&created["url"])
        )
    );
    Ok(())
}

/// the repositories, a line for each
async fn list_repositories(sessions: &SessionManager) -> Result<(), Failure> {
    let repositories = api::repositories(sessions)
        .await
        .map_err(|error| api_message(&error))?;
    for repository in repositories {
        say!(
            "{}\t{}\t{}\t{}",
            text(&repository["name"]),
            repository["size"],
            text(&repository["url"]),
            text(&repository["description"])
        );
    }
    Ok(())
}

/// forgets the password of the repository `name`, as its menu in the window does; what it says once
/// the keychain has none any more, checked, also when it had none
async fn forget_password(
    sessions: &SessionManager,
    store: &PasswordStore,
    name: &str,
) -> Result<String, String> {
    let id = id_of(sessions, REPOSITORIES, name, "cli.unknown_repository").await?;
    passwords::forget(sessions, store, id)
        .await
        .map_err(|error| {
            t!("cli.not_forgotten", name = name, error = message(&error)).to_string()
        })?;
    Ok(t!("cli.forgot", name = name).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sak_desktop_shared::address::Address;
    use sak_desktop_shared::secrets::{Memory, Secrets};
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// with a keychain of the test, never the one of this computer
    #[tokio::test(flavor = "multi_thread")]
    async fn a_password_is_forgotten_with_the_one_of_a_creation_that_stopped() {
        let server = MockServer::start().await;
        let repository = |id: u64, name: &str| json!({ "id": id, "name": name });
        for (at, answer) in [
            (
                "/.well-known/sak.json",
                json!({ "api": format!("{}/api/v1", server.uri()) }),
            ),
            (
                "/api/v1/auth/who-am-i",
                json!({ "username": "admin", "name": null, "expiresAt": null, "roles": ["admin"] }),
            ),
            (
                "/api/v1/restic/repositories",
                json!({
                    "items": [repository(1, "photos"), repository(2, "music")],
                    "pagination": { "offset": 0, "limit": 100, "total": 2 },
                }),
            ),
        ] {
            Mock::given(method("GET"))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(answer))
                .mount(&server)
                .await;
        }
        let sessions = SessionManager::default();
        let address = Address::parse_with(&server.uri(), true).unwrap();
        sessions
            .use_token(address, "token".to_string())
            .await
            .unwrap();
        let account = |id: u64| format!("{}/restic/{id}/", server.uri());
        let keychain = Arc::new(Memory::default());
        for entry in [account(1), format!("{}#new", account(1)), account(2)] {
            let mut entries = keychain.tokens.lock().unwrap();
            entries.insert(entry, "a secret password".to_string());
        }
        let store = PasswordStore::new(Secrets::new(keychain.clone()), |_| {});

        let unknown = forget_password(&sessions, &store, "videos").await;
        assert!(unknown.unwrap_err().contains("videos"));
        assert_eq!(keychain.tokens.lock().unwrap().len(), 3);
        // again when there is none any more
        for _ in 0..2 {
            let said = forget_password(&sessions, &store, "photos").await.unwrap();
            assert_eq!(
                said,
                "This computer no longer remembers the password of photos."
            );
            let entries = keychain.tokens.lock().unwrap();
            assert_eq!(entries.keys().collect::<Vec<_>>(), [&account(2)]);
        }

        let failing = Arc::new(Memory {
            failing: true,
            ..Memory::default()
        });
        let store = PasswordStore::new(Secrets::new(failing), |_| {});
        let failed = forget_password(&sessions, &store, "photos").await;
        let said = failed.unwrap_err();
        assert!(
            said.contains("password of photos may still be") && said.contains("no keychain"),
            "{said}"
        );
    }
}
