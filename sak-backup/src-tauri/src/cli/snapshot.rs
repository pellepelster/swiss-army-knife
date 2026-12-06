//! the commands of the snapshots: list and delete one of a repository, restore the newest one of a
//! backup plan

use super::*;

/// the snapshots of a repository, a line for each
pub(super) async fn list_snapshots(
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
pub(super) async fn delete_snapshot(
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
pub(super) async fn restore_plan(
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
