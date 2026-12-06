//! what the command line says when it fails, and its exit codes

use super::*;

// the messages of the command line when it fails: each ends it with 1, an input that is missing
// or wrong with 2
#[test]
fn the_command_line_says_why_it_failed() {
    let instance = Instance::start("failures");
    let documents = instance.work.join("documents");
    folder(&documents);
    instance.back_up("documents", "my-backups", &documents);

    let said = instance.fail_with("not the password", &["run", "documents"]);
    assert!(
        said.contains("not the password of the repository"),
        "{said}"
    );
    // no password and no terminal to type it
    for args in [
        &["run", "documents"][..],
        &["restore", "documents", "--in-place"],
        &["snapshot", "list", "--repo", "my-backups"],
    ] {
        let said = instance.end_with(2, "", args);
        assert!(
            said.contains("password of the repository is needed"),
            "{said}"
        );
    }
    let said = instance.end_with(2, REPO_PASSWORD, &["plan", "set", "documents"]);
    assert!(said.contains("--keep-*"), "{said}");
    instance.end_with(2, REPO_PASSWORD, &["run"]);
    let said = instance.fail(&["run", "nothing"]);
    assert!(said.contains("no plan nothing"), "{said}");
    let said = instance.fail(&["snapshot", "list", "--repo", "nothing"]);
    assert!(said.contains("no repository nothing"), "{said}");
    let said = instance.fail(&["snapshot", "delete", "deadbeef", "--repo", "my-backups"]);
    assert!(said.contains("no snapshot with this ID"), "{said}");

    // a plan whose snapshot is not there yet
    instance.run(&[
        "plan",
        "create",
        "later",
        "--repo",
        "my-backups",
        documents.to_str().unwrap(),
    ]);
    let said = instance.fail(&[
        "restore",
        "later",
        "--target",
        instance.work.join("x").to_str().unwrap(),
    ]);
    assert!(said.contains("no snapshot yet"), "{said}");

    // before the keychain of this computer is used
    let said = instance.fail(&["repo", "forget-password", "nowhere"]);
    assert!(said.contains("nowhere"), "{said}");

    // a session the instance refuses
    let port = instance.backend.as_ref().unwrap().port;
    let output = sakbackup_output(
        &instance.work,
        port,
        "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ4In0.c2lnbmF0dXJl",
        REPO_PASSWORD,
        &["repo", "list"],
    );
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("The session expired"), "{said}");
}

// no instance is asked: the address is none, nobody is signed in, the help needs neither
#[test]
fn a_wrong_address_is_a_wrong_input_and_the_update_needs_no_sign_in() {
    let work = std::env::temp_dir().join(format!("sakbackup-cli-input-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();
    let repositories = &["repo", "list"];

    let output = sakbackup_command(&work, 1, "token", REPO_PASSWORD, repositories)
        .env("SAK_BACKUP_ADDRESS", "not an address")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{said}");
    assert!(said.contains("not an address"), "{said}");

    let signed_out = |args: &[&str]| {
        sakbackup_command(&work, 1, "", REPO_PASSWORD, args)
            .env_remove("SAK_BACKUP_ADDRESS")
            .env_remove("SAK_BACKUP_SESSION_TOKEN")
            .output()
            .unwrap()
    };
    assert_eq!(signed_out(repositories).status.code(), Some(1));
    let help = signed_out(&["update", "--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&help.stdout).contains("--check"));
    std::fs::remove_dir_all(&work).unwrap();
}

/// also without the checks of the window, e.g. in a timer: before it does anything
#[cfg(unix)]
#[test]
fn a_restic_that_is_too_old_is_refused_before_it_does_anything() {
    use std::os::unix::fs::PermissionsExt;
    let instance = Instance::start("old-restic");
    let documents = instance.work.join("documents");
    folder(&documents);
    instance.back_up("documents", "my-backups", &documents);
    let listed = instance.run(&["snapshot", "list", "--repo", "my-backups"]);
    let id = listed.split('\t').next().unwrap();

    let bin = instance.work.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = instance.work.join("calls");
    let script = format!(
        "#!/bin/sh\necho \"$1\" >> '{}'\necho 'restic 0.15.2 compiled with go1.20'\n",
        calls.display()
    );
    std::fs::write(bin.join("restic"), script).unwrap();
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(bin.join("restic"), mode).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let port = instance.backend.as_ref().unwrap().port;
    for args in [
        &["run", "documents"][..],
        &["restore", "documents", "--in-place"],
        &["snapshot", "list", "--repo", "my-backups"],
        &["snapshot", "delete", id, "--repo", "my-backups"],
    ] {
        let mut command =
            sakbackup_command(&instance.work, port, &instance.token, REPO_PASSWORD, args);
        let output = command.env("PATH", &path).output().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {said}");
        let old = "restic 0.15.2 on this computer is too old. Update it to 0.16.0 or newer.";
        assert!(said.contains(old), "{args:?}: {said}");
    }
    let calls = std::fs::read_to_string(&calls).unwrap();
    assert!(calls.lines().all(|call| call == "version"), "{calls}");
}

/// a snapshot is named by its id or the start of it, which must name one only; the restic of the
/// machine makes no two ids with the same start, a restic of the test lists them
#[cfg(unix)]
#[test]
fn a_start_of_an_id_that_names_two_snapshots_deletes_none() {
    use std::os::unix::fs::PermissionsExt;
    let instance = Instance::start("ambiguous");
    let documents = instance.work.join("documents");
    folder(&documents);
    instance.back_up("documents", "my-backups", &documents);

    let bin = instance.work.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = instance.work.join("calls");
    let snapshot = |id: &str| {
        format!(
            r#"{{"id":"{id}","short_id":"{}","time":"2026-11-30T10:00:00Z","hostname":"laptop","paths":["/a"],"tags":["sak-plan-1"]}}"#,
            &id[..8]
        )
    };
    let listed = format!(
        "[{},{}]",
        snapshot(&format!("abcdef01{}", "1".repeat(56))),
        snapshot(&format!("abcdef01{}", "2".repeat(56)))
    );
    let script = format!(
        "#!/bin/sh\necho \"$1\" >> '{}'\ncase \"$1\" in\n\
         version) echo 'restic 0.17.3 compiled with go1.23' ;;\n\
         snapshots) echo '{listed}' ;;\n\
         cat | forget) ;;\n\
         *) exit 1 ;;\nesac\n",
        calls.display()
    );
    std::fs::write(bin.join("restic"), script).unwrap();
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(bin.join("restic"), mode).unwrap();
    let port = instance.backend.as_ref().unwrap().port;
    let args = ["snapshot", "delete", "abcdef01", "--repo", "my-backups"];
    let output = sakbackup_command(&instance.work, port, &instance.token, REPO_PASSWORD, &args)
        .env("PATH", &bin)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains("no snapshot with this ID"), "{said}");
    let called = std::fs::read_to_string(&calls).unwrap();
    assert!(called.lines().all(|call| call != "forget"), "{called}");
    // the longer id names one
    let one = format!("abcdef01{}", "2".repeat(8));
    let args = ["snapshot", "delete", &one, "--repo", "my-backups"];
    let output = sakbackup_command(&instance.work, port, &instance.token, REPO_PASSWORD, &args)
        .env("PATH", &bin)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let calls = std::fs::read_to_string(&calls).unwrap();
    assert!(calls.lines().any(|call| call == "forget"), "{calls}");
}

/// restic is looked for on the path and where the packages put it; a build of the tests looks in
/// the folders of SAK_BACKUP_TEST_PACKAGES instead, none here, so that this machine has none
#[test]
fn without_restic_each_command_that_needs_it_says_so() {
    let instance = Instance::start("no-restic");
    let documents = instance.work.join("documents");
    folder(&documents);
    instance.back_up("documents", "my-backups", &documents);
    let listed = instance.run(&["snapshot", "list", "--repo", "my-backups"]);
    let id = listed.split('\t').next().unwrap();

    let empty = instance.work.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let port = instance.backend.as_ref().unwrap().port;
    for args in [
        &["run", "documents"][..],
        &["restore", "documents", "--in-place"],
        &["snapshot", "list", "--repo", "my-backups"],
        &["snapshot", "delete", id, "--repo", "my-backups"],
    ] {
        let output = sakbackup_command(&instance.work, port, &instance.token, REPO_PASSWORD, args)
            .env("PATH", &empty)
            .env("SAK_BACKUP_TEST_PACKAGES", "")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {said}");
        assert!(
            said.contains("restic is not installed on this computer. Install it, e.g. with the package manager."),
            "{args:?}: {said}"
        );
    }
    // the snapshot is still there
    assert!(
        instance
            .run(&["snapshot", "list", "--repo", "my-backups"])
            .contains(id)
    );
}
