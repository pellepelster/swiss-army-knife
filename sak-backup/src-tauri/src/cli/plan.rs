//! the commands of the backup plans: create, change, list, delete and run one

use super::*;

pub(super) async fn plan(sessions: &SessionManager, command: PlanCommand) -> Result<(), Failure> {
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
pub(super) async fn run_plan(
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
