use super::*;

#[test]
fn the_run_dir_is_private_has_a_random_name_and_is_gone_afterwards() {
    let (path, other) = {
        let dir = RunDir::create("true").unwrap();
        let other = RunDir::create("true").unwrap();
        assert_ne!(dir.path, other.path);
        assert_ne!(dir.container, other.container);
        dir.write("backend.env", "secret").unwrap();
        // a file is written once, never through what is there
        assert!(dir.write("backend.env", "other").is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir.path), 0o700);
            assert_eq!(mode(&dir.path.join("backend.env")), 0o400);
        }
        (dir.path.clone(), other)
    };
    assert!(!path.exists());
    // what stop_runs removes when no drop runs any more
    assert!(other.path.exists());
    stop_runs();
    assert!(!other.path.exists());
}

#[test]
fn a_stop_before_the_run_is_tracked_keeps_its_container_from_starting() {
    // the count from before the run went to its thread, then a cancel while the images are
    // verified: the run is tracked after it, not stopped, and still starts nothing
    let since = stops();
    stop_runs();
    let container = format!("{RUN_PREFIX}test-untracked-{}", std::process::id());
    track(PathBuf::new(), "podman-not-there", &container);
    assert!(!stopped(&container));
    assert!(!may_start(&container, since));
    // a run that began after the stop starts
    assert!(may_start(&container, stops()));
    if let Ok(mut runs) = RUNS.lock() {
        runs.retain(|run| run.container != container);
    }
}

/// a runtime that writes its arguments to the file it gives, then runs `then`
#[cfg(unix)]
fn fake_runtime(name: &str, then: &str) -> (PathBuf, String, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let id = format!("sakadmin-fake-{name}-{}", std::process::id());
    let dir = std::env::temp_dir().join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let (program, calls) = (dir.join("runtime"), dir.join("calls"));
    let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\n{then}\n", calls.display());
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    (dir, program.to_string_lossy().into_owned(), calls)
}

#[cfg(unix)]
#[test]
fn a_runtime_that_hangs_holds_up_no_stop_and_an_exit_only_once_for_all_containers() {
    let limit = Duration::from_secs(2);
    *SHORT_TIMEOUT.lock().unwrap() = Some(limit);
    let (files, runtime, calls) = fake_runtime("hangs", "exec sleep 60");
    let dir = RunDir::create(&runtime).unwrap();
    dir.write("backend.env", "secret").unwrap();
    track_container(&runtime, "sakadmin-ssh-hangs-1");
    track_container(&runtime, "sakadmin-ssh-hangs-2");
    let began = Instant::now();
    begin_stop();
    assert!(began.elapsed() < Duration::from_secs(1));
    assert!(!dir.path.exists(), "its secrets are gone at once");
    assert!(stopped(&dir.container) && stopped("sakadmin-ssh-hangs-2"));
    // what starts now is not stopped, however long the removals take
    track_container(&runtime, "sakadmin-ssh-hangs-new");
    assert!(may_start("sakadmin-ssh-hangs-new", stops()));
    wait_for_removals();
    assert!(!stopped("sakadmin-ssh-hangs-new"));
    untrack_container("sakadmin-ssh-hangs-new");
    // all at the same time, not one after the other
    let waited = began.elapsed();
    assert!(waited >= limit, "{waited:?}");
    assert!(waited < limit * 2, "{waited:?}");
    assert!(removals().going.is_empty());
    // the exit after a quit stops again: what took too long is not tried again
    let again = Instant::now();
    stop_runs();
    assert!(again.elapsed() < Duration::from_secs(1));
    let calls = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(calls.lines().count(), 3, "{calls}");
    untrack_container("sakadmin-ssh-hangs-1");
    untrack_container("sakadmin-ssh-hangs-2");
    std::fs::remove_dir_all(&files).unwrap();
}

#[cfg(unix)]
#[test]
fn an_exit_waits_for_the_removal_that_goes_on_also_when_its_run_is_over() {
    let (files, runtime, calls) = fake_runtime("slow", "sleep 0.5; touch \"$0.done\"");
    track_container(&runtime, "sakadmin-ssh-slow");
    begin_stop();
    begin_stop();
    untrack_container("sakadmin-ssh-slow");
    stop_runs();
    assert!(files.join("runtime.done").exists());
    // once, the second stop waited for the first
    let removed = || std::fs::read_to_string(&calls).unwrap();
    assert_eq!(removed(), "rm --force sakadmin-ssh-slow\n");
    // one that ended is done again: the container may have started since
    track_container(&runtime, "sakadmin-ssh-slow");
    stop_runs();
    assert_eq!(removed().lines().count(), 2);
    untrack_container("sakadmin-ssh-slow");
    std::fs::remove_dir_all(&files).unwrap();
}

#[test]
fn a_run_stopped_before_its_container_is_there_is_marked_until_it_is_gone() {
    let dir = RunDir::create("true").unwrap();
    track_container("true", "sakadmin-ssh-test");
    assert!(!stopped(&dir.container));
    // what registered but has no container yet: the stop marks it
    stop_runs();
    assert!(stopped(&dir.container));
    assert!(stopped("sakadmin-ssh-test"));
    // a run that starts afterwards is not stopped
    let next = RunDir::create("true").unwrap();
    assert!(!stopped(&next.container));
    let container = dir.container.clone();
    drop(dir);
    untrack_container("sakadmin-ssh-test");
    assert!(!stopped(&container));
    assert!(!stopped("sakadmin-ssh-test"));
}

#[test]
fn a_container_stopped_on_its_own_leaves_the_other_runs_going() {
    let dir = RunDir::create("true").unwrap();
    track_container("true", "sakadmin-ssh-one");
    track_container("true", "sakadmin-ssh-other");

    stop_container("true", "sakadmin-ssh-one");

    assert!(stopped("sakadmin-ssh-one"));
    assert!(!stopped("sakadmin-ssh-other"));
    assert!(!stopped(&dir.container));
    assert!(dir.path.exists());
    untrack_container("sakadmin-ssh-one");
    untrack_container("sakadmin-ssh-other");
}

#[test]
fn a_run_dir_is_never_created_where_something_is() {
    let base = std::env::temp_dir().join(format!(
        "sakadmin-test-{}",
        sak_desktop_shared::encoding::random_hex::<16>().unwrap()
    ));
    std::fs::create_dir(&base).unwrap();
    let taken = base.join("taken");
    std::fs::create_dir(&taken).unwrap();
    assert!(RunDir::create_at(taken.clone(), "true", "taken".into()).is_err());
    // a link another user put there, to a directory of the victim
    #[cfg(unix)]
    {
        let link = base.join("link");
        std::os::unix::fs::symlink(&taken, &link).unwrap();
        assert!(RunDir::create_at(link, "true", "link".into()).is_err());
        assert_eq!(std::fs::read_dir(&taken).unwrap().count(), 0);
    }
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn only_the_run_dirs_of_the_given_sakadmin_go() {
    let base = std::env::temp_dir().join(format!(
        "sakadmin-test-{}",
        sak_desktop_shared::encoding::random_hex::<16>().unwrap()
    ));
    std::fs::create_dir(&base).unwrap();
    let (ended, other) = ("a".repeat(32), "b".repeat(32));
    let gone = base.join(format!("{RUN_PREFIX}{ended}-ab"));
    let running = base.join(format!("{RUN_PREFIX}{other}-ab"));
    let foreign = base.join(format!("other-{ended}-ab"));
    for dir in [&gone, &running, &foreign] {
        std::fs::create_dir(dir).unwrap();
        std::fs::write(dir.join("backend.env"), "secret").unwrap();
    }
    remove_run_dirs(&base, &ended).unwrap();
    assert!(!gone.exists());
    assert!(running.exists());
    assert!(foreign.exists());
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_stop_deletes_the_tracked_files_and_no_other() {
    let base = std::env::temp_dir().join(format!(
        "sakadmin-test-{}",
        sak_desktop_shared::encoding::random_hex::<16>().unwrap()
    ));
    std::fs::create_dir(&base).unwrap();
    let (partial, finished) = (base.join("partial"), base.join("finished"));
    for file in [&partial, &finished] {
        std::fs::write(file, "data").unwrap();
    }
    let tracked = track_file(&partial);
    drop(track_file(&finished));
    begin_stop();
    assert!(!partial.exists());
    assert!(finished.exists());
    drop(tracked);
    std::fs::remove_dir_all(&base).unwrap();
}

/// the process of the test below: it listens as the command line does, and waits
#[test]
#[ignore = "the test below runs it in a process of its own"]
fn listens_and_waits() {
    stop_runs_on_signal();
    std::thread::sleep(Duration::from_secs(30));
}

/// `nohup sakadmin …`: the hangup stays ignored, a termination still stops the runs
#[cfg(target_os = "linux")]
#[test]
fn a_hangup_the_process_was_started_to_ignore_stays_ignored() {
    let mut child = std::process::Command::new("nohup")
        .arg(std::env::current_exe().unwrap())
        .args([
            "core::runs::tests::listens_and_waits",
            "--exact",
            "--ignored",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id().to_string();
    // the signals of the process that are ignored or caught, from its status
    let mask = |field: &str| {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let line = status.lines().find(|line| line.starts_with(field)).unwrap();
        u64::from_str_radix(line[field.len()..].trim(), 16).unwrap()
    };
    let bit = |signal: u32| 1u64 << (signal - 1);
    let (hangup, terminate) = (bit(1), bit(15));
    let deadline = Instant::now() + Duration::from_secs(10);
    while mask("SigCgt:") & terminate == 0 {
        assert!(Instant::now() < deadline, "it does not listen");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_ne!(mask("SigIgn:") & hangup, 0);
    assert_eq!(mask("SigCgt:") & hangup, 0);
    let kill = |signal: &str| {
        let killed = std::process::Command::new("kill")
            .args([signal, &pid])
            .status()
            .unwrap();
        assert!(killed.success());
    };
    kill("-HUP");
    std::thread::sleep(Duration::from_millis(300));
    assert!(child.try_wait().unwrap().is_none(), "the hangup ended it");
    kill("-TERM");
    let deadline = Instant::now() + Duration::from_secs(10);
    let code = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status.code();
        }
        assert!(Instant::now() < deadline, "the termination did not end it");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(code, Some(sak_desktop_shared::exit::EXIT_STOPPED));
}
