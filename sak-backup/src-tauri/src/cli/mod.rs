//! the command line of sakbackup: with a command as the first argument it runs without a window,
//! on the same instance, repositories and backups as the window. Its session is the one of
//! SAK_BACKUP_ADDRESS and SAK_BACKUP_SESSION_TOKEN when both are set (scripts and tests), else the
//! sign-in of the window kept in the keychain for the SAK address used last (DESKTOP-1). The
//! password of a repository comes from SAK_BACKUP_REPO_PASSWORD, the keychain or is typed, never from
//! an argument (BACKUP-3). What it does is core/, as for the window. Its exit codes are in its help
//! (`args::EXIT_CODES`)

mod args;
mod messages;
mod progress;
mod signals;

#[cfg(unix)]
pub(crate) use signals::ignored;

use crate::core::api::{self, PLANS, REPOSITORIES, host};
use crate::core::passwords::{Given, PasswordStore};
use crate::core::plans::{Keeps, PlanValues};
use crate::core::run::{RunError, RunEvent};
use crate::core::{passwords, plans, restore, run, snapshots};
pub use args::{Cli, Command};
use args::{
    EXIT_LEFT_OUT, ExcludeArgs, InstanceCommand, KeepArgs, PlanCommand, RepoCommand,
    SnapshotCommand,
};
use messages::{api_message, message, plan_message};
use progress::ProgressLine;
use rust_i18n::t;
use sak_desktop_shared::cli::SessionError;
use sak_desktop_shared::encoding::printable_lines;
use sak_desktop_shared::exit::{EXIT_FAILED, EXIT_OK, EXIT_STOPPED, EXIT_USAGE};
use sak_desktop_shared::session::SessionManager;
use sak_desktop_shared::update::EXIT_UPDATE_AVAILABLE;
use serde_json::Value;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// the identifier of the app, its config directory and its entry in the keychain (tauri.conf.json)
use crate::core::IDENTIFIER;

/// prints a line to stdout, `tell!` to stderr: the one way the command line prints. What the SAK
/// instance answered is in many lines (names, urls, excludes, errors, the host of a backup plan): the
/// line is `printable_lines`, so a server that is taken over sends no escape sequence to the terminal,
/// e.g. one that sets the clipboard or hides a line (SEC-54)
macro_rules! say {
    ($($arg:tt)*) => { println!("{}", shown(&format!($($arg)*))) };
}

macro_rules! tell {
    ($($arg:tt)*) => { eprintln!("{}", shown(&format!($($arg)*))) };
}

/// a line as `say!` and `tell!` print it
fn shown(line: &str) -> String {
    printable_lines(line)
}

pub use crate::core::restic::{ADDRESS_VARIABLE, SESSION_VARIABLE};

/// runs the command, its exit code
pub fn run(cli: Cli) -> i32 {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            tell!("{}", sak_desktop_shared::cli::failed_message(error));
            return EXIT_FAILED;
        }
    };
    let code = runtime.block_on(async {
        match cli.command {
            Command::Update { check } => update(check).await,
            Command::Instance(command) => instance(command).await.map(|()| EXIT_OK),
        }
    });
    let code = code.unwrap_or_else(|failure| {
        tell!("{}", failure.message);
        failure.code
    });
    exit_code(signals::stopped(), code)
}

/// `code`, or `EXIT_STOPPED` for a command that a signal stopped: not for one that did all its work
/// before it, also a backup that left files out
fn exit_code(stopped: bool, code: i32) -> i32 {
    match code {
        EXIT_OK | EXIT_LEFT_OUT => code,
        _ if stopped => EXIT_STOPPED,
        _ => code,
    }
}

/// why a command failed: what it says and the exit code it ends with
#[derive(Debug)]
struct Failure {
    message: String,
    code: i32,
}

impl Failure {
    /// an input that is wrong or missing, as a wrong argument ends
    fn usage(message: impl ToString) -> Failure {
        Failure {
            message: message.to_string(),
            code: EXIT_USAGE,
        }
    }
}

/// a text alone is what failed
impl From<String> for Failure {
    fn from(message: String) -> Failure {
        Failure {
            message,
            code: EXIT_FAILED,
        }
    }
}

/// asks github, not the SAK instance: it needs no sign-in
async fn update(check: bool) -> Result<i32, Failure> {
    let newer =
        sak_desktop_shared::update::run(&crate::core::APP, check, &|line| say!("{line}")).await?;
    Ok(match newer {
        true => EXIT_UPDATE_AVAILABLE,
        false => EXIT_OK,
    })
}

async fn instance(command: InstanceCommand) -> Result<(), Failure> {
    let sessions = session().await?;
    let passwords = PasswordStore::keychain(|error| tell!("the keychain failed: {error}"));
    match command {
        InstanceCommand::Repo(command) => repo(&sessions, &passwords, command).await,
        InstanceCommand::Plan(command) => plan(&sessions, command).await,
        InstanceCommand::Run { plan, init } => run_plan(&sessions, &passwords, plan, init).await,
        InstanceCommand::Snapshot(SnapshotCommand::List { repo }) => {
            list_snapshots(&sessions, &passwords, &repo).await
        }
        InstanceCommand::Snapshot(SnapshotCommand::Delete { id, repo }) => {
            delete_snapshot(&sessions, &passwords, id, repo).await
        }
        // clap takes either of them, never both: without a target the paths go where they were
        InstanceCommand::Restore {
            plan,
            target,
            in_place: _,
        } => restore_plan(&sessions, &passwords, plan, target).await,
    }
}

async fn repo(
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

async fn plan(sessions: &SessionManager, command: PlanCommand) -> Result<(), Failure> {
    match command {
        PlanCommand::Create {
            name,
            repo,
            paths,
            keep,
            excludes,
        } => create_plan(sessions, name, repo, paths, keep, excludes).await,
        PlanCommand::Set {
            name,
            keep,
            excludes,
        } => set_plan(sessions, name, keep, excludes).await,
        PlanCommand::Excludes { name } => list_excludes(sessions, &name).await,
        PlanCommand::Presets => {
            list_presets();
            Ok(())
        }
        PlanCommand::Delete { name } => delete_plan(sessions, name).await,
        PlanCommand::List => list_plans(sessions).await,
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

/// creates a backup plan of this computer
async fn create_plan(
    sessions: &SessionManager,
    name: String,
    repo: String,
    paths: Vec<PathBuf>,
    keep: KeepArgs,
    excludes: ExcludeArgs,
) -> Result<(), Failure> {
    let repository = by_name(sessions, REPOSITORIES, &repo, "cli.unknown_repository").await?;
    let paths: Vec<String> = paths
        .iter()
        .map(|path| {
            std::path::absolute(path).map(|path| normalized(&path).to_string_lossy().into_owned())
        })
        .collect::<Result<_, _>>()
        .map_err(|error| error.to_string())?;
    let host = host();
    let values = PlanValues {
        name,
        repository_id: id(&repository)?,
        host: host.clone(),
        // plans::create puts in the one of this computer
        machine: String::new(),
        paths,
        keeps: keep.keeps().unwrap_or(Keeps::NEW_PLAN),
        excludes: excludes.excludes()?.unwrap_or_default(),
        exclude_caches: excludes.caches().unwrap_or(false),
    };
    let created = plans::create(sessions, &values)
        .await
        .map_err(|error| plan_message(&error))?;
    say!(
        "{}",
        t!(
            "cli.plan_created",
            name = text(&created["name"]),
            repository = repo,
            host = host
        )
    );
    Ok(())
}

/// changes a backup plan
async fn set_plan(
    sessions: &SessionManager,
    name: String,
    keep: KeepArgs,
    excludes: ExcludeArgs,
) -> Result<(), Failure> {
    let keeps = keep.keeps();
    if keeps.is_none() && excludes.is_empty() {
        return Err(Failure::usage(t!("cli.no_change")));
    }
    let plan = by_name(sessions, PLANS, &name, "cli.unknown_plan").await?;
    // what is not given stays as it is
    let mut values = PlanValues::of(&plan).map_err(|error| api_message(&error))?;
    if let Some(keeps) = keeps {
        values.keeps = keeps;
    }
    if let Some(patterns) = excludes.excludes()? {
        values.excludes = patterns;
    }
    if let Some(caches) = excludes.caches() {
        values.exclude_caches = caches;
    }
    plans::update(sessions, id(&plan)?, &values)
        .await
        .map_err(|error| plan_message(&error))?;
    say!("{}", t!("cli.plan_changed", name = name));
    Ok(())
}

/// what a backup plan leaves out
async fn list_excludes(sessions: &SessionManager, name: &str) -> Result<(), Failure> {
    let plan = by_name(sessions, PLANS, name, "cli.unknown_plan").await?;
    let excludes = crate::core::excludes::Excludes::of(&plan);
    if !excludes.patterns.is_empty() {
        say!("{}", excludes.patterns);
    }
    if excludes.caches {
        say!("# {}", t!("cli.excludes_caches_on"));
    }
    Ok(())
}

/// the presets of excludes of this system
fn list_presets() {
    for preset in crate::core::presets::presets(crate::core::presets::System::this()) {
        say!("{}\t{}", preset.id, preset.name);
        for pattern in preset.patterns {
            say!("\t{pattern}");
        }
    }
}

/// deletes a backup plan; its snapshots stay
async fn delete_plan(sessions: &SessionManager, name: String) -> Result<(), Failure> {
    let plan = by_name(sessions, PLANS, &name, "cli.unknown_plan").await?;
    plans::delete(sessions, id(&plan)?)
        .await
        .map_err(|error| plan_message(&error))?;
    say!("{}", t!("cli.plan_deleted", name = name));
    Ok(())
}

/// the backup plans, a line for each
async fn list_plans(sessions: &SessionManager) -> Result<(), Failure> {
    let plans = api::plans(sessions)
        .await
        .map_err(|error| api_message(&error))?;
    let machine = crate::core::machine::machine().ok();
    let this_host = host();
    for plan in plans {
        let paths: Vec<String> = plan["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .map(text)
            .collect();
        let host = text(&plan["host"]);
        // a plan of another computer of the host name of this one says so (BK-12)
        let own = machine.is_some() && plan["machine"].as_str() == machine.as_deref();
        let computer = match !own && host == this_host {
            true => t!("common.other_computer_same_name", host = host).to_string(),
            false => host,
        };
        say!("{}\t{}\t{}", text(&plan["name"]), computer, paths.join(" "));
    }
    Ok(())
}

/// runs a backup plan and shows its progress
async fn run_plan(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    plan: String,
    init: bool,
) -> Result<(), Failure> {
    let id = id_of(sessions, PLANS, &plan, "cli.unknown_plan").await?;
    let runs = signals::stoppable_run();
    let line = ProgressLine::new();
    let left_out = Arc::new(AtomicBool::new(false));
    let summary = with_password(|given, typed_init| {
        run::back_up(sessions, &runs, passwords, id, given, typed_init || init, {
            let (line, left_out) = (line.clone(), left_out.clone());
            move |event| match event {
                RunEvent::Initializing => {
                    line.clear();
                    say!("{}", t!("cli.initializing"))
                }
                RunEvent::Expiring => {
                    line.clear();
                    say!("{}", t!("cli.expiring"))
                }
                RunEvent::Skipped { message } => {
                    left_out.store(true, Ordering::SeqCst);
                    line.clear();
                    tell!("{}", t!("common.run.skipped", message = message))
                }
                progress @ RunEvent::Progress { .. } => line.show(&progress),
                // the command line says each path (`SkippedLimit` is the window's)
                RunEvent::SkippedMore { .. } => {}
            }
        })
    })
    .await;
    line.clear();
    let summary = summary?;
    say!(
        "{}",
        t!(
            "cli.backed_up",
            new = summary.files_new,
            changed = summary.files_changed,
            added = summary.data_added,
            snapshot = summary.snapshot_id.chars().take(8).collect::<String>()
        )
    );
    // the snapshot is there, but the command fails: no older one went (BK-13)
    if summary.empty {
        return Err(t!(
            "cli.empty",
            snapshot = summary.snapshot_id.chars().take(8).collect::<String>()
        )
        .to_string()
        .into());
    }
    if summary.removed > 0 {
        say!("{}", t!("cli.removed", count = summary.removed));
    }
    // the backup is done, the command still fails
    if let Some(error) = summary.expire_failed {
        return Err(run::texts::not_expired(&error, &message(&error)).into());
    }
    // last: what failed above is worse
    if left_out.load(Ordering::SeqCst) {
        return Err(Failure {
            message: t!("cli.left_out").to_string(),
            code: EXIT_LEFT_OUT,
        });
    }
    Ok(())
}

/// the snapshots of a repository, a line for each
async fn list_snapshots(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    repo: &str,
) -> Result<(), Failure> {
    let id = id_of(sessions, REPOSITORIES, repo, "cli.unknown_repository").await?;
    let listed =
        with_password(|given, _| snapshots::snapshots(sessions, passwords, id, given)).await?;
    for snapshot in listed.snapshots {
        say!(
            "{}\t{}\t{}\t{}",
            snapshot.short_id,
            snapshot.time,
            snapshot.hostname,
            snapshot.paths.join(" ")
        );
    }
    Ok(())
}

/// deletes a snapshot of a repository
async fn delete_snapshot(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    id: String,
    repo: String,
) -> Result<(), Failure> {
    let repository = id_of(sessions, REPOSITORIES, &repo, "cli.unknown_repository").await?;
    let runs = signals::stoppable_run();
    with_password(|given, _| {
        snapshots::delete(sessions, &runs, passwords, repository, id.clone(), given)
    })
    .await?;
    say!("{}", t!("cli.snapshot_deleted", id = id, repository = repo));
    Ok(())
}

/// restores the last snapshot of a backup plan
async fn restore_plan(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    plan: String,
    target: Option<PathBuf>,
) -> Result<(), Failure> {
    let id = id_of(sessions, PLANS, &plan, "cli.unknown_plan").await?;
    // restic takes a relative target below its own folder of the moment: below the current one,
    // as the paths of `plan create` (DA-87)
    let target = target
        .map(|target| std::path::absolute(&target).map(|target| normalized(&target)))
        .transpose()
        .map_err(|error| error.to_string())?;
    let shown = match &target {
        Some(target) => target.display().to_string(),
        None => "/".to_string(),
    };
    let in_place = shown == "/";
    let runs = signals::stoppable_run();
    let skipped = with_password(|given, _| {
        restore::restore(sessions, &runs, passwords, id, target.clone(), given)
    })
    .await?;
    // the others are restored, the command still fails; the first ones only (BK-14)
    for file in &skipped.first {
        tell!("{}", t!("common.run.skipped", message = file));
    }
    if skipped.more > 0 {
        tell!("{}", t!("cli.skipped_more", count = skipped.more));
    }
    if !skipped.is_empty() {
        let count = skipped.count();
        let said = match in_place {
            true => t!("cli.restored_in_place_partly", plan = plan, count = count),
            false => t!(
                "cli.restored_partly",
                plan = plan,
                target = shown,
                count = count
            ),
        };
        return Err(said.to_string().into());
    }
    let said = match in_place {
        true => t!("cli.restored_in_place", plan = plan),
        false => t!("cli.restored", plan = plan, target = shown),
    };
    say!("{said}");
    Ok(())
}

/// calls `call` first with the password of SAK_BACKUP_REPO_PASSWORD or the kept one, then, when it
/// needs one, with one typed on the terminal: twice for a new repository, which `call` initializes
/// with it then
async fn with_password<T, Call>(call: impl Fn(Given, bool) -> Call) -> Result<T, Failure>
where
    Call: Future<Output = Result<T, RunError>>,
{
    let typed = |password| Given {
        typed: Some(password),
        remember: false,
    };
    match call(Given::default(), false).await {
        Err(RunError::NoPassword) => call(typed(password(false)?), false).await,
        Err(RunError::NeedsInit) => call(typed(password(true)?), true).await,
        result => result,
    }
    .map_err(|error| message(&error).into())
}

/// an absolute path as restic keeps it in a snapshot: no separator at its end, no `.` or `..` part
/// (BK-11); the server normalizes it the same way
fn normalized(path: &std::path::Path) -> PathBuf {
    use std::path::Component;
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                if clean.parent().is_some() {
                    clean.pop();
                }
            }
            Component::CurDir => {}
            other => clean.push(other),
        }
    }
    clean
}

/// the session of the variables, else the one the window kept (sak-desktop-shared)
async fn session() -> Result<SessionManager, Failure> {
    sak_desktop_shared::cli::session(IDENTIFIER, ADDRESS_VARIABLE, SESSION_VARIABLE)
        .await
        .map_err(|error| match error {
            SessionError::InvalidAddress(address) => {
                Failure::usage(t!("cli.invalid_address", address = address))
            }
            SessionError::NotSignedIn => t!("cli.not_signed_in").to_string().into(),
            SessionError::Restore(error) => {
                sak_desktop_shared::session::restore_message(&error).into()
            }
        })
}

/// a password of a repository typed on the terminal, twice for a new repository. Without a terminal
/// an input is missing, a typed one that is empty or differs failed
fn password(new: bool) -> Result<String, Failure> {
    if !std::io::stdin().is_terminal() {
        return Err(Failure::usage(t!("cli.no_password")));
    }
    let typed = rpassword::prompt_password(t!("cli.password_prompt").as_ref())
        .map_err(|error| error.to_string())?;
    if new {
        let repeated = rpassword::prompt_password(t!("cli.password_repeat").as_ref())
            .map_err(|error| error.to_string())?;
        if repeated != typed {
            return Err(t!("common.password.differ").to_string().into());
        }
    }
    if typed.is_empty() {
        Err(t!("cli.no_password").to_string().into())
    } else {
        Ok(typed)
    }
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

/// the id of the repository or the backup plan of the name
async fn id_of(
    sessions: &SessionManager,
    path: &str,
    name: &str,
    unknown: &str,
) -> Result<u64, String> {
    id(&by_name(sessions, path, name, unknown).await?)
}

/// the id of a repository or a backup plan as the api answered it; an answer without one is no 0
fn id(answer: &Value) -> Result<u64, String> {
    answer["id"]
        .as_u64()
        .ok_or_else(|| sak_desktop_shared::cli::failed_message("the SAK instance answered no id"))
}

async fn by_name(
    sessions: &SessionManager,
    path: &str,
    name: &str,
    unknown: &str,
) -> Result<Value, String> {
    api::by_name(sessions, path, name)
        .await
        .map_err(|error| api_message(&error))?
        .ok_or_else(|| t!(unknown, name = name).to_string())
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sak_desktop_shared::address::Address;
    use sak_desktop_shared::api::ApiError;
    use sak_desktop_shared::secrets::{Memory, Secrets};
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
    use serde_json::json;

    #[test]
    fn a_signal_after_the_work_is_no_stopped_command() {
        for code in [EXIT_OK, EXIT_LEFT_OUT] {
            assert_eq!(exit_code(true, code), code);
        }
        assert_eq!(exit_code(true, EXIT_FAILED), EXIT_STOPPED);
        for code in [EXIT_OK, EXIT_LEFT_OUT, EXIT_FAILED, EXIT_USAGE] {
            assert_eq!(exit_code(false, code), code);
        }
    }

    #[test]
    fn what_the_sak_instance_answers_reaches_the_terminal_without_control_characters() {
        // OSC 52 sets the clipboard, CSI clears the screen or moves up a line (SEC-54)
        let created = t!(
            "cli.repository_created",
            description = text(&json!("work")),
            name = text(&json!("laptop\u{1b}]52;c;aGk=\u{7}")),
            url = text(&json!("https://sak.example.org/restic/1"))
        );
        assert_eq!(
            shown(&created),
            created.replace(['\u{1b}', '\u{7}'], "\u{FFFD}")
        );
        let refused = api_message(&ApiError::Refused {
            status: 422,
            errors: vec![sak_desktop_shared::api::ApiErrorMessage {
                code: "x".to_string(),
                message: "\u{1b}[2Jno".to_string(),
            }],
        });
        let other = message(&RunError::OtherComputer {
            host: "pc\u{1b}[1A".to_string(),
            same_name: false,
        });
        for line in [shown(&refused), shown(&other)] {
            assert!(!line.contains('\u{1b}'), "{line:?}");
        }
        // the excludes of a plan keep their lines
        assert_eq!(shown("*.tmp\nnode_modules"), "*.tmp\nnode_modules");
    }

    #[test]
    fn an_answer_without_an_id_fails_it_is_no_0() {
        assert_eq!(id(&json!({ "id": 7, "name": "laptop" })), Ok(7));
        assert_eq!(
            id(&json!({ "name": "laptop" })),
            Err("It failed: the SAK instance answered no id".to_string())
        );
        assert!(id(&json!({ "id": "7" })).is_err());
    }

    #[test]
    fn a_path_is_normalized_as_restic_keeps_it() {
        for (given, expected) in [
            ("/home/anna/Documents/", "/home/anna/Documents"),
            ("/home//anna/./Documents", "/home/anna/Documents"),
            ("/home/anna/../bert/", "/home/bert"),
            ("/..", "/"),
            ("/", "/"),
        ] {
            assert_eq!(
                normalized(std::path::Path::new(given)),
                PathBuf::from(expected),
                "{given}"
            );
        }
    }

    #[test]
    fn the_identifier_is_the_one_of_the_window() {
        let config: Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        assert_eq!(config["identifier"], IDENTIFIER);
    }
}
