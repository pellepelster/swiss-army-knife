//! the cargo workspace of the desktop apps (Cargo.toml of the repository): one lockfile that every
//! task uses as it is, and the profiles where cargo reads them

use std::path::{Path, PathBuf};

const MEMBERS: [&str; 4] = [
    "sak-admin-cli/cloud",
    "sak-admin-cli/src-tauri",
    "sak-backup/src-tauri",
    "sak-desktop-shared",
];

/// what starts cargo in a task: cargo itself, and tauri, which hands on what follows `--`
const STARTS: [&str; 10] = [
    "cargo build",
    "cargo check",
    "cargo clippy",
    "cargo nextest run",
    "cargo run",
    "cargo test",
    "tauri build",
    "tauri dev",
    "tauri.js build",
    "tauri.js dev",
];

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(path: &str) -> String {
    std::fs::read_to_string(repository().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// the commands of the tasks that start cargo, each up to the next command
fn commands(tasks: &str) -> Vec<&str> {
    tasks
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(|line| line.split([';', '|']).flat_map(|part| part.split("&&")))
        .filter(|command| STARTS.iter().any(|start| command.contains(start)))
        .collect()
}

fn unlocked(tasks: &str) -> Vec<&str> {
    commands(tasks)
        .into_iter()
        .filter(|command| !command.contains("--locked"))
        .collect()
}

#[test]
fn every_task_runs_cargo_with_the_lockfile_as_it_is() {
    let tasks = read("mise.toml");
    assert!(commands(&tasks).len() > 15, "the tasks are not found");
    assert_eq!(unlocked(&tasks), Vec::<&str>::new());
}

#[test]
fn each_command_of_a_line_needs_its_own_locked() {
    assert_eq!(
        unlocked("run = 'cargo build --locked && cargo test'\n# cargo run"),
        [" cargo test'"]
    );
    assert_eq!(
        unlocked("if x; then tauri dev; else tauri dev -- --locked; fi").len(),
        1
    );
}

#[test]
fn the_crates_have_one_lockfile_and_the_profiles_are_at_the_root() {
    let root = read("Cargo.toml");
    assert!(repository().join("Cargo.lock").is_file());
    for member in MEMBERS {
        assert!(root.contains(&format!("\"{member}\"")), "{member}");
        assert!(
            !repository().join(member).join("Cargo.lock").exists(),
            "{member} has a lockfile of its own"
        );
        assert!(
            !read(&format!("{member}/Cargo.toml")).contains("[profile"),
            "cargo ignores the profiles of {member}"
        );
    }
    for profile in ["[profile.release]", "[profile.dev.package.argon2]"] {
        assert!(root.contains(profile), "{profile}");
    }
}
