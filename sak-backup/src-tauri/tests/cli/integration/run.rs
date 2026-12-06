//! a run, what it keeps of the snapshots, and the snapshots

use super::*;

#[test]
fn a_snapshot_is_listed_and_deleted_the_other_one_stays() {
    let instance = Instance::start("snapshots");
    let documents = instance.work.join("documents");
    folder(&documents);
    instance.back_up("documents", "my-backups", &documents);
    std::fs::write(documents.join("letter.txt"), "Dear restic, again").unwrap();
    instance.run(&["run", "documents"]);

    // the newest first: an id, the time, the computer and the paths
    let ids = |listed: &str| -> Vec<String> {
        listed
            .lines()
            .map(|line| line.split('\t').next().unwrap().to_string())
            .collect()
    };
    let listed = instance.run(&["snapshot", "list", "--repo", "my-backups"]);
    assert!(listed.contains(documents.to_str().unwrap()), "{listed}");
    let before = ids(&listed);
    assert_eq!(before.len(), 2, "{listed}");

    instance.run(&["snapshot", "delete", &before[1], "--repo", "my-backups"]);
    let after = ids(&instance.run(&["snapshot", "list", "--repo", "my-backups"]));
    assert_eq!(after, [before[0].clone()]);
    // the newest is what a restore brings back
    std::fs::remove_dir_all(&documents).unwrap();
    instance.run(&["restore", "documents", "--in-place"]);
    assert_eq!(
        std::fs::read_to_string(documents.join("letter.txt")).unwrap(),
        "Dear restic, again"
    );
}

#[test]
fn a_run_keeps_the_snapshots_its_plan_keeps_and_removes_the_older_ones() {
    let instance = Instance::start("keep");
    let documents = instance.work.join("documents");
    folder(&documents);
    let path = documents.to_str().unwrap();
    // without --keep-* a plan keeps 7 daily, 4 weekly and 12 monthly snapshots
    instance.run(&["plan", "create", "documents", "--repo", "my-backups", path]);
    instance.run(&["plan", "set", "documents", "--keep-last", "2"]);
    let snapshots = || {
        instance
            .run(&["snapshot", "list", "--repo", "my-backups"])
            .lines()
            .count()
    };
    for round in 1..=3 {
        std::fs::write(
            documents.join("letter.txt"),
            format!("Dear restic, {round}"),
        )
        .unwrap();
        let said = instance.run(&["run", "documents", "--init"]);
        assert_eq!(
            said.contains("Deleted 1 older snapshots."),
            round == 3,
            "{said}"
        );
    }
    assert_eq!(snapshots(), 2);
    // the newest stays
    std::fs::remove_dir_all(&documents).unwrap();
    instance.run(&["restore", "documents", "--in-place"]);
    assert_eq!(
        std::fs::read_to_string(documents.join("letter.txt")).unwrap(),
        "Dear restic, 3"
    );
    // keeping all, a run removes none
    instance.run(&["plan", "set", "documents", "--keep-all"]);
    instance.run(&["run", "documents"]);
    assert_eq!(snapshots(), 3);
}

// BK-6 of the review: a new repository only with --init; one with keys and data but no config is
// never initialized over
#[test]
fn a_repository_is_initialized_only_when_asked_and_never_over_its_data() {
    let instance = Instance::start("init");
    let documents = instance.work.join("documents");
    folder(&documents);
    let path = documents.to_str().unwrap();
    instance.run(&["plan", "create", "documents", "--repo", "my-backups", path]);
    let said = instance.fail(&["run", "documents"]);
    assert!(said.contains("use --init"), "{said}");
    assert!(instance.restic_dirs().is_empty());
    instance.run(&["run", "documents", "--init"]);

    // the config is gone, e.g. a fault of the instance: no new repository over the old data
    let [repository] = instance.restic_dirs().try_into().unwrap();
    std::fs::remove_file(repository.join("config")).unwrap();
    let said = instance.fail(&["run", "documents", "--init"]);
    assert!(!said.is_empty());
    assert!(!repository.join("config").exists());
    assert!(std::fs::read_dir(repository.join("keys")).unwrap().count() > 0);
    assert!(
        std::fs::read_dir(repository.join("snapshots"))
            .unwrap()
            .count()
            > 0
    );
}

// BK-13 of the review: an empty folder, e.g. a disk that is not mounted, removes no older snapshot
#[test]
fn an_empty_snapshot_fails_the_run_and_removes_nothing() {
    let instance = Instance::start("empty");
    let documents = instance.work.join("documents");
    folder(&documents);
    let path = documents.to_str().unwrap();
    instance.run(&[
        "plan",
        "create",
        "documents",
        "--repo",
        "my-backups",
        "--keep-last",
        "1",
        path,
    ]);
    instance.run(&["run", "documents", "--init"]);

    std::fs::remove_dir_all(&documents).unwrap();
    std::fs::create_dir_all(&documents).unwrap();
    for _ in 0..2 {
        let said = instance.fail(&["run", "documents"]);
        assert!(said.contains("has no file"), "{said}");
    }
    // the newest first: the two empty ones and the one with data, which a keep of 1 would have removed
    let ids: Vec<String> = instance
        .run(&["snapshot", "list", "--repo", "my-backups"])
        .lines()
        .map(|line| line.split('\t').next().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 3, "{ids:?}");
    for id in &ids[..2] {
        instance.run(&["snapshot", "delete", id, "--repo", "my-backups"]);
    }
    std::fs::remove_dir_all(&documents).unwrap();
    instance.run(&["restore", "documents", "--in-place"]);
    assert!(documents.join("letter.txt").is_file());
}

// root reads every file, so these run as a user only
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_ends_a_run_with_3_and_a_failed_expiry_with_1() {
    use std::os::unix::fs::PermissionsExt;
    let instance = Instance::start("left-out");
    let documents = instance.work.join("documents");
    folder(&documents);
    instance.back_up("documents", "my-backups", &documents);
    let letter = documents.join("letter.txt");
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    mode(&letter, 0o000);
    if std::fs::read(&letter).is_ok() {
        return;
    }
    let said = instance.end_with(3, REPO_PASSWORD, &["run", "documents"]);
    assert!(said.contains("letter.txt"), "{said}");
    assert!(said.contains("some files were left out"), "{said}");

    // another restic backs up into the repository: a backup works beside it, the expiry needs the
    // repository for itself. That it failed is worse than the file
    instance.run(&["plan", "set", "documents", "--keep-last", "1"]);
    let [repository] = instance.restic_dirs().try_into().unwrap();
    let locks = || std::fs::read_dir(repository.join("locks")).map_or(0, Iterator::count);
    assert_eq!(locks(), 0);
    let mut other = Command::new("restic")
        .args(["backup", "--stdin"])
        .env("RESTIC_REPOSITORY", &repository)
        .env("RESTIC_PASSWORD", REPO_PASSWORD)
        .env("RESTIC_CACHE_DIR", instance.work.join("cache-other"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if locks() > 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let locked = locks();
    let port = instance.backend.as_ref().unwrap().port;
    let output = sakbackup_output(
        &instance.work,
        port,
        &instance.token,
        REPO_PASSWORD,
        &["run", "documents"],
    );
    // before anything is checked, so it never outlives the test
    other.kill().unwrap();
    other.wait().unwrap();
    mode(&letter, 0o600);
    assert!(locked > 0, "the other restic has no lock");
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains("letter.txt"), "{said}");
    assert!(said.contains("restic"), "{said}");
    assert!(!said.contains("some files were left out"), "{said}");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("Backed up"), "{said}");
}

// a path of the plan that is gone: the run backs up the others, the expiry and a restore go on
#[test]
fn a_plan_with_a_path_that_is_gone_backs_up_expires_and_restores_the_others() {
    let instance = Instance::start("gone");
    let (documents, music) = (instance.work.join("documents"), instance.work.join("music"));
    let files = folder(&documents);
    folder(&music);
    instance.run(&[
        "plan",
        "create",
        "both",
        "--repo",
        "my-backups",
        "--keep-last",
        "1",
        documents.to_str().unwrap(),
        music.to_str().unwrap(),
    ]);
    instance.run(&["run", "both", "--init"]);
    std::fs::remove_dir_all(&music).unwrap();
    // the snapshot is made and the older one goes, the exit code still says that a path is missing
    let port = instance.backend.as_ref().unwrap().port;
    let output = sakbackup_output(
        &instance.work,
        port,
        &instance.token,
        REPO_PASSWORD,
        &["run", "both"],
    );
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("Deleted 1 older snapshots."), "{said}");
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{said}");
    assert!(said.contains(music.to_str().unwrap()), "{said}");
    assert!(said.contains("some files were left out"), "{said}");
    assert_eq!(
        instance
            .run(&["snapshot", "list", "--repo", "my-backups"])
            .lines()
            .count(),
        1
    );
    std::fs::remove_dir_all(&documents).unwrap();
    instance.run(&["restore", "both", "--in-place"]);
    assert_same(&files, &documents);
    assert!(!music.exists());
}
