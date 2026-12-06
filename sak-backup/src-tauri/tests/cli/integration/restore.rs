//! a restore where the files were, and into another folder

use super::*;

#[test]
fn a_folder_is_backed_up_into_the_first_repository_and_restored_after_it_was_removed() {
    let instance = Instance::start("first");
    // the sign-in made the first repository (BACKUP-7)
    assert_eq!(
        instance.repositories().into_keys().collect::<Vec<_>>(),
        ["my-backups"]
    );
    let documents = instance.work.join("documents");
    let files = folder(&documents);

    instance.back_up("documents", "my-backups", &documents);
    std::fs::remove_dir_all(&documents).unwrap();
    instance.run(&["restore", "documents", "--in-place"]);
    assert_same(&files, &documents);
    // the repository holds the backup on the instance, encrypted
    assert!(instance.repositories()["my-backups"] > size(&files));
}

#[test]
fn a_folder_is_backed_up_into_a_new_repository_and_restored_after_it_was_removed() {
    let instance = Instance::start("new");
    instance.run(&["repo", "create", "laptop"]);
    assert_eq!(
        instance.repositories().into_keys().collect::<Vec<_>>(),
        ["laptop", "my-backups"]
    );
    let documents = instance.work.join("documents");
    let files = folder(&documents);

    instance.back_up("documents", "laptop", &documents);
    std::fs::remove_dir_all(&documents).unwrap();
    instance.run(&["restore", "documents", "--in-place"]);
    assert_same(&files, &documents);
    // the backup went into the repository of the plan only
    let sizes = instance.repositories();
    assert!(sizes["laptop"] > size(&files), "{sizes:?}");
    assert_eq!(sizes["my-backups"], 0, "{sizes:?}");
}

#[test]
fn a_folder_is_restored_into_another_folder_below_its_path() {
    let instance = Instance::start("target");
    let documents = instance.work.join("documents");
    let files = folder(&documents);
    instance.back_up("documents", "my-backups", &documents);
    let before = std::fs::read_dir(&documents).unwrap().count();

    let elsewhere = instance.work.join("elsewhere");
    instance.run(&[
        "restore",
        "documents",
        "--target",
        elsewhere.to_str().unwrap(),
    ]);
    // restic keeps the whole path of the folder below the target
    assert_same(
        &files,
        &elsewhere.join(documents.strip_prefix("/").unwrap()),
    );
    // the folder itself is as it was
    assert_same(&files, &documents);
    assert_eq!(std::fs::read_dir(&documents).unwrap().count(), before);
}

#[test]
fn a_restore_brings_back_a_missing_file_and_a_changed_one_and_keeps_a_new_one() {
    let instance = Instance::start("changed");
    let documents = instance.work.join("documents");
    let files = folder(&documents);
    instance.back_up("documents", "my-backups", &documents);

    std::fs::remove_file(documents.join("nested/random.bin")).unwrap();
    std::fs::write(documents.join("letter.txt"), "Dear restic, changed").unwrap();
    std::fs::write(documents.join("added.txt"), "after the backup").unwrap();
    instance.run(&["restore", "documents", "--in-place"]);
    assert_same(&files, &documents);
    // restic leaves a file the snapshot does not have
    assert_eq!(
        std::fs::read_to_string(documents.join("added.txt")).unwrap(),
        "after the backup"
    );
}

// a restore never deletes and never writes over a read-only file
#[test]
fn a_restore_keeps_what_it_does_not_know_and_reports_what_it_could_not_write() {
    let instance = Instance::start("keeps");
    let documents = instance.work.join("documents");
    folder(&documents);
    instance.back_up("documents", "my-backups", &documents);

    std::fs::create_dir_all(documents.join("new folder")).unwrap();
    std::fs::write(documents.join("new folder/new.txt"), "new").unwrap();
    // a folder with files where the file was: no restic replaces it. A read-only file would do
    // for 0.16 only, a newer one restores it
    let letter = documents.join("letter.txt");
    std::fs::remove_file(&letter).unwrap();
    std::fs::create_dir_all(&letter).unwrap();
    std::fs::write(letter.join("mine.txt"), "mine").unwrap();

    let said = instance.fail(&["restore", "documents", "--in-place"]);
    assert!(said.contains("letter.txt"), "{said}");
    assert!(said.contains("1 files could not be written"), "{said}");
    // restic gives the folder the permissions of the file, with which it can not be opened
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&letter, mode).unwrap();
    }
    for (path, content) in [
        ("new folder/new.txt", "new"),
        ("letter.txt/mine.txt", "mine"),
    ] {
        let kept = std::fs::read_to_string(documents.join(path)).unwrap();
        assert_eq!(kept, content);
    }
}

// a relative target is below the current folder, as the paths of `plan create` are (DA-87)
#[test]
fn a_restore_into_a_relative_target_is_below_the_current_folder() {
    let instance = Instance::start("relative");
    let documents = instance.work.join("documents");
    let files = folder(&documents);
    instance.back_up("documents", "my-backups", &documents);

    let said = instance.run(&["restore", "documents", "--target", "relative/./folder"]);
    let target = instance.work.join("relative/folder");
    assert!(said.contains(target.to_str().unwrap()), "{said}");
    assert_same(&files, &target.join(documents.strip_prefix("/").unwrap()));
}

// a restore in place writes over the files that are there: the command line asks for it (BK-10)
#[test]
fn a_restore_needs_a_target_or_in_place() {
    let instance = Instance::start("asks");
    let documents = instance.work.join("documents");
    let files = folder(&documents);
    instance.back_up("documents", "my-backups", &documents);
    std::fs::write(documents.join("letter.txt"), "Dear restic, changed").unwrap();

    let said = instance.end_with(2, REPO_PASSWORD, &["restore", "documents"]);
    assert!(
        said.contains("--target") && said.contains("--in-place"),
        "{said}"
    );
    let elsewhere = instance.work.join("elsewhere");
    let both = [
        "restore",
        "documents",
        "--in-place",
        "--target",
        elsewhere.to_str().unwrap(),
    ];
    instance.end_with(2, REPO_PASSWORD, &both);
    assert_eq!(
        std::fs::read_to_string(documents.join("letter.txt")).unwrap(),
        "Dear restic, changed"
    );
    assert!(!elsewhere.exists());

    instance.run(&["restore", "documents", "--in-place"]);
    assert_same(&files, &documents);
}
