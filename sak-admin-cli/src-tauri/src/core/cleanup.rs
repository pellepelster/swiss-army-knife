//! removes what a sakadmin that was killed left on this machine: its containers (one has the client
//! key in an agent), its run directories and its partial backups. Only what has the id of a sakadmin
//! that ended (`instances::ended`) goes: never a container of another machine, of another sakadmin
//! that runs, or without the labels

use crate::core::container::{self, RUNTIMES};
use crate::core::{backup, instances, local, runs};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// how long a container that is being removed may still be listed
const GONE_TIMEOUT: Duration = Duration::from_secs(5);

/// cleans up after every sakadmin that ended; what could not be removed is tried again the next
/// time. The errors, none of which keeps sakadmin from its work
pub fn clean_up() -> Vec<String> {
    let Some(directory) = instances::directory() else {
        return Vec::new();
    };
    clean_up_in(&directory, RUNTIMES, &runs::bases(), local::root().ok())
}

fn clean_up_in(
    directory: &Path,
    known: &[&str],
    bases: &[PathBuf],
    deployments: Option<PathBuf>,
) -> Vec<String> {
    instances::ended(directory, |id, runtimes| {
        // the containers first, one may have a key; a runtime that fails keeps no file here
        let containers: Vec<_> = runtimes
            .iter()
            // only a runtime of sakadmin is ever run
            .filter(|runtime| known.contains(&runtime.as_str()))
            .map(|runtime| remove_containers(runtime, id))
            .collect();
        for base in bases {
            runs::remove_run_dirs(base, id)?;
        }
        if let Some(deployments) = &deployments {
            backup::remove_partial_files(deployments, id)?;
        }
        containers.into_iter().collect()
    })
}

fn remove_containers(runtime: &str, id: &str) -> Result<(), String> {
    for container in container::of_instance(runtime, id)? {
        runs::remove_container(runtime, &container);
    }
    let deadline = Instant::now() + GONE_TIMEOUT;
    loop {
        let left = container::of_instance(runtime, id)?;
        if left.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("{runtime}: {}", left.join(", ")));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests;
