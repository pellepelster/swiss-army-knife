use super::*;

fn temp_dir() -> PathBuf {
    std::env::temp_dir().join(format!(
        "sakadmin-instances-{}",
        random_hex::<16>().unwrap()
    ))
}

#[test]
fn only_an_instance_that_ended_is_cleaned_up_with_its_runtimes() {
    let dir = temp_dir();
    let running = Instance::register(&dir).unwrap();
    let ended_one = Instance::register(&dir).unwrap();
    for runtime in ["docker", "docker", "podman"] {
        ended_one.uses(runtime).unwrap();
    }
    let id = ended_one.id.clone();
    let lock = |id: &str| dir.join(format!("{id}{SUFFIX}"));

    // both run
    let errors = ended(&dir, |_, _| panic!("an instance that runs is cleaned up"));
    assert_eq!(errors, Vec::<String>::new());

    drop(ended_one);
    let mut cleaned = Vec::new();
    // what failed is tried again
    let errors = ended(&dir, |id, runtimes| {
        cleaned.push((id.to_string(), runtimes.to_vec()));
        Err("no answer".to_string())
    });
    assert_eq!(errors, ["no answer"]);
    assert!(lock(&id).exists());
    let errors = ended(&dir, |id, runtimes| {
        cleaned.push((id.to_string(), runtimes.to_vec()));
        // another sakadmin does not clean up the same at the same time
        assert!(ended(&dir, |_, _| panic!("cleaned up twice")).is_empty());
        Ok(())
    });
    assert_eq!(errors, Vec::<String>::new());
    let once = (id.clone(), vec!["docker".to_string(), "podman".to_string()]);
    assert_eq!(cleaned, [once.clone(), once]);
    assert!(!lock(&id).exists());
    assert!(lock(&running.id).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_new_file_that_a_cleanup_took_is_not_owned() {
    let dir = temp_dir();
    create_private_dir(&dir).unwrap();
    let path = dir.join("new");
    let file = create_private_file(&path).unwrap();
    // the cleanup holds it, then it deleted it
    let cleanup = OpenOptions::new().write(true).open(&path).unwrap();
    cleanup.try_lock().unwrap();
    assert!(!own(&file, &path).unwrap());
    std::fs::remove_file(&path).unwrap();
    drop(cleanup);
    assert!(!own(&file, &path).unwrap());

    let path = dir.join("other");
    assert!(own(&create_private_file(&path).unwrap(), &path).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_that_is_no_lock_of_an_instance_stays() {
    let dir = temp_dir();
    create_private_dir(&dir).unwrap();
    let names = [
        "..lock",
        "1234.lock",
        "notes",
        &format!("{}.lock", "x".repeat(32)),
    ];
    for name in names {
        std::fs::write(dir.join(name), "docker\n").unwrap();
    }
    assert!(ended(&dir, |_, _| panic!("cleaned up")).is_empty());
    for name in names {
        assert!(dir.join(name).exists(), "{name}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn each_of_many_instances_that_register_during_a_cleanup_keeps_its_own_lock() {
    let dir = temp_dir();
    let done = std::sync::atomic::AtomicBool::new(false);
    let registered = std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    ended(&dir, |_, _| Ok(()));
                }
            });
        }
        let registered: Vec<_> = (0..100).map(|_| Instance::register(&dir)).collect();
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        registered
    });
    ended(&dir, |_, _| Ok(()));
    for instance in &registered {
        let id = &instance.as_ref().map_err(Clone::clone).unwrap().id;
        assert!(dir.join(format!("{id}{SUFFIX}")).exists());
    }
    drop(registered);
    std::fs::remove_dir_all(&dir).unwrap();
}
