//! the plans: their excludes, their snapshots and their computer

use super::*;

#[test]
fn a_backup_plan_leaves_out_its_excludes_and_the_cache_folders() {
    let instance = Instance::start("excludes");
    let documents = instance.work.join("documents");
    let files = folder(&documents);
    for (path, content) in [
        ("node_modules/m/index.js", b"js".as_slice()),
        ("notes.log", b"log"),
        (
            "cache/CACHEDIR.TAG",
            b"Signature: 8a477f597d28d172789f06886806bc55\n",
        ),
        ("cache/big.bin", b"cached"),
    ] {
        let file = documents.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }
    let path = documents.to_str().unwrap();
    instance.run(&[
        "plan",
        "create",
        "documents",
        "--repo",
        "my-backups",
        path,
        "--exclude",
        "node_modules",
        "--exclude",
        "*.log",
        "--exclude-caches",
    ]);
    // kept as given, the switch of the caches as a comment
    let excludes = instance.run(&["plan", "excludes", "documents"]);
    assert!(excludes.starts_with("node_modules\n*.log\n#"), "{excludes}");
    instance.run(&["run", "documents", "--init"]);

    let elsewhere = instance.work.join("elsewhere");
    instance.run(&[
        "restore",
        "documents",
        "--target",
        elsewhere.to_str().unwrap(),
    ]);
    let restored = elsewhere.join(documents.strip_prefix("/").unwrap());
    assert_same(&files, &restored);
    assert!(!restored.join("node_modules").exists());
    assert!(!restored.join("notes.log").exists());
    // restic keeps the CACHEDIR.TAG of a folder it leaves out, not what is in it
    assert!(restored.join("cache/CACHEDIR.TAG").exists());
    assert!(!restored.join("cache/big.bin").exists());

    // set replaces the excludes, keeps what is not given
    instance.run(&[
        "plan",
        "set",
        "documents",
        "--exclude",
        "nested",
        "--no-exclude-caches",
    ]);
    assert_eq!(
        instance.run(&["plan", "excludes", "documents"]).trim(),
        "nested"
    );
    let failed = instance.end_with(2, REPO_PASSWORD, &["plan", "set", "documents"]);
    assert!(failed.contains("to change the plan"), "{failed}");
}

#[test]
fn a_deleted_backup_plan_is_gone_its_repository_and_its_snapshots_stay() {
    let instance = Instance::start("plan-delete");
    let documents = instance.work.join("documents");
    folder(&documents);
    instance.back_up("documents", "my-backups", &documents);

    let said = instance.run(&["plan", "delete", "documents"]);
    assert!(said.contains("Deleted the plan documents"), "{said}");
    assert!(!instance.run(&["plan", "list"]).contains("documents"));
    // once only
    let failed = instance.fail(&["plan", "delete", "documents"]);
    assert!(failed.contains("You have no plan documents"), "{failed}");
    // the snapshot of its run is still in the repository
    let snapshots = instance.run(&["snapshot", "list", "--repo", "my-backups"]);
    assert!(
        snapshots.contains(documents.to_str().unwrap()),
        "{snapshots}"
    );
    // the name is free for a new plan
    instance.run(&[
        "plan",
        "create",
        "documents",
        "--repo",
        "my-backups",
        documents.to_str().unwrap(),
    ]);
    assert!(instance.run(&["plan", "list"]).contains("documents"));
}

// BK-1, BK-2 of the review
#[test]
fn plans_that_share_a_folder_keep_and_restore_their_own_snapshots() {
    let instance = Instance::start("shared");
    let (documents, photos) = (
        instance.work.join("documents"),
        instance.work.join("photos"),
    );
    folder(&documents);
    folder(&photos);
    let (documents_path, photos_path) = (documents.to_str().unwrap(), photos.to_str().unwrap());
    instance.run(&[
        "plan",
        "create",
        "documents",
        "--repo",
        "my-backups",
        "--keep-last",
        "1",
        documents_path,
    ]);
    instance.run(&[
        "plan",
        "create",
        "everything",
        "--repo",
        "my-backups",
        "--keep-all",
        documents_path,
        photos_path,
    ]);
    for round in 1..=3 {
        std::fs::write(
            documents.join("letter.txt"),
            format!("Dear restic, {round}"),
        )
        .unwrap();
        instance.run(&["run", "documents", "--init"]);
        // newer than the one of documents, and with its folder
        std::fs::write(
            documents.join("letter.txt"),
            format!("Dear restic, {round} and more"),
        )
        .unwrap();
        instance.run(&["run", "everything"]);
    }

    // the paths are the last column: documents keeps its last one, everything all three
    let listed = instance.run(&["snapshot", "list", "--repo", "my-backups"]);
    let with_paths = |paths: &str| {
        listed
            .lines()
            .filter(|line| line.rsplit('\t').next() == Some(paths))
            .count()
    };
    assert_eq!(with_paths(documents_path), 1, "{listed}");
    assert_eq!(
        with_paths(&format!("{documents_path} {photos_path}")),
        3,
        "{listed}"
    );

    // a restore of documents takes its own snapshot, not the newer one of everything
    let elsewhere = instance.work.join("elsewhere");
    instance.run(&[
        "restore",
        "documents",
        "--target",
        elsewhere.to_str().unwrap(),
    ]);
    let below = |folder: &Path| elsewhere.join(folder.strip_prefix("/").unwrap());
    assert_eq!(
        std::fs::read_to_string(below(&documents).join("letter.txt")).unwrap(),
        "Dear restic, 3"
    );
    assert!(!below(&photos).exists());
}

// a plan of another computer is shown, never run or restored here (BACKUP-5)
#[test]
fn a_plan_of_another_computer_does_not_run_here() {
    let instance = Instance::start("other");
    let port = instance.backend.as_ref().unwrap().port;
    let (status, body) = http(
        "GET",
        port,
        "/api/v1/restic/repositories",
        None,
        Some(&instance.token),
    );
    assert_eq!(status, 200, "{body}");
    let listed: serde_json::Value = serde_json::from_str(&body).unwrap();
    let repository = listed["items"][0]["id"].as_u64().unwrap();
    let (status, body) = http(
        "POST",
        port,
        "/api/v1/restic/plans",
        Some(&format!(
            r#"{{"name":"elsewhere","repositoryId":{repository},"host":"another-computer","machine":"fedcba9876543210fedcba9876543210","paths":["/home/anna"]}}"#
        )),
        Some(&instance.token),
    );
    assert_eq!(status, 201, "{body}");
    let listed = instance.run(&["plan", "list"]);
    assert!(listed.contains("another-computer"), "{listed}");
    for args in [
        &["run", "elsewhere"][..],
        &["restore", "elsewhere", "--in-place"][..],
    ] {
        let said = instance.fail(args);
        assert!(said.contains("another-computer"), "{said}");
    }
}

/// sakbackup as the computer of `machine` (SAK_BACKUP_TEST_MACHINE takes the place of the ID of the
/// system), with the host name of this one
fn on_machine(instance: &Instance, machine: &str, args: &[&str]) -> std::process::Output {
    let port = instance.backend.as_ref().unwrap().port;
    sakbackup_command(&instance.work, port, &instance.token, REPO_PASSWORD, args)
        .env("SAK_BACKUP_TEST_MACHINE", machine)
        .output()
        .unwrap()
}

/// two computers of one host name are told apart by their machine IDs (BK-12): the plan of one is
/// shown to the other as one of another computer of the name, and neither runs nor changes there
#[test]
fn a_plan_of_another_computer_of_the_same_host_name_does_not_run_here() {
    let instance = Instance::start("same-name");
    let documents = instance.work.join("documents");
    folder(&documents);
    let path = documents.to_str().unwrap();
    let created = on_machine(
        &instance,
        "computer-a",
        &["plan", "create", "documents", "--repo", "my-backups", path],
    );
    assert!(created.status.success(), "{created:?}");

    let said = |output: &std::process::Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };
    // the other computer of the name
    let listed = on_machine(&instance, "computer-b", &["plan", "list"]);
    assert!(
        said(&listed).contains("Another computer named "),
        "{}",
        said(&listed)
    );
    for args in [
        &["run", "documents", "--init"][..],
        &["plan", "set", "documents", "--keep-last", "3"],
        &["plan", "delete", "documents"],
    ] {
        let refused = on_machine(&instance, "computer-b", args);
        assert_eq!(
            refused.status.code(),
            Some(1),
            "{args:?}: {}",
            said(&refused)
        );
        assert!(
            said(&refused).contains("same host name as this one"),
            "{args:?}: {}",
            said(&refused)
        );
    }
    // its own computer
    let listed = on_machine(&instance, "computer-a", &["plan", "list"]);
    assert!(
        !said(&listed).contains("Another computer"),
        "{}",
        said(&listed)
    );
    let ran = on_machine(&instance, "computer-a", &["run", "documents", "--init"]);
    assert!(ran.status.success(), "{}", said(&ran));
    let deleted = on_machine(&instance, "computer-a", &["plan", "delete", "documents"]);
    assert!(deleted.status.success(), "{}", said(&deleted));
}
