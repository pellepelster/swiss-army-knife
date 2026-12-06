//! each sakadmin that runs, known by a random id: its containers, its run directories and its partial
//! backups carry it. It holds the lock of a file of its own, `<id>.lock`, until it ends, however it
//! ends: the system releases the lock also after a crash. A file that is there and not locked is one
//! of a sakadmin that ended on this machine. A process id would not tell that: it is used again, and
//! on another machine with the same container runtime it is another process

use crate::core::local::{create_private_dir, create_private_file};
use sak_desktop_shared::encoding::random_hex;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

const SUFFIX: &str = ".lock";

/// where the lock files are. A test has none, unless it names a directory for its processes
pub(crate) fn directory() -> Option<PathBuf> {
    if cfg!(test) {
        return std::env::var_os("SAK_TEST_INSTANCES").map(PathBuf::from);
    }
    Some(sak_desktop_shared::cli::config_dir(crate::core::IDENTIFIER).join("instances"))
}

/// a sakadmin with its locked file
pub(crate) struct Instance {
    pub id: String,
    /// the locked file and the container runtimes it names
    file: Mutex<(File, Vec<String>)>,
}

impl Instance {
    pub fn register(directory: &Path) -> Result<Self, String> {
        create_private_dir(directory)?;
        // a cleanup can take a file before it is locked here: then another one
        for _ in 0..10 {
            let id = random_hex::<16>()?;
            let path = directory.join(format!("{id}{SUFFIX}"));
            let file = create_private_file(&path)?;
            match own(&file, &path) {
                Ok(true) => {
                    return Ok(Instance {
                        id,
                        file: Mutex::new((file, Vec::new())),
                    });
                }
                Ok(false) => {}
                Err(error) => {
                    let _ = std::fs::remove_file(&path);
                    return Err(error.to_string());
                }
            }
        }
        Err(format!("no lock in {}", directory.display()))
    }

    /// names the runtime in the file, before a container starts with it: the cleanup asks it
    pub fn uses(&self, runtime: &str) -> Result<(), String> {
        let mut file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !file.1.iter().any(|known| known == runtime) {
            writeln!(file.0, "{runtime}").map_err(|error| error.to_string())?;
            file.1.push(runtime.to_string());
        }
        Ok(())
    }
}

/// locks the new `file` at `path`; false when a cleanup took it before. A cleanup deletes a file only
/// while it holds its lock, so one that is locked here and still there stays
fn own(file: &File, path: &Path) -> std::io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(path.exists()),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// this sakadmin: its id, and its file. Without a file (the directory cannot be written) nothing of
/// it is ever cleaned up, it works all the same
static CURRENT: LazyLock<Result<(String, Option<Instance>), String>> =
    LazyLock::new(
        || match directory().map(|directory| Instance::register(&directory)) {
            Some(Ok(instance)) => Ok((instance.id.clone(), Some(instance))),
            _ => Ok((random_hex::<16>()?, None)),
        },
    );

/// the id of this sakadmin
pub(crate) fn id() -> Result<&'static str, String> {
    match &*CURRENT {
        Ok((id, _)) => Ok(id),
        Err(error) => Err(error.clone()),
    }
}

/// the id of this sakadmin for a container that starts with `runtime`
pub(crate) fn id_for(runtime: &str) -> Result<&'static str, String> {
    if let Ok((_, Some(instance))) = &*CURRENT {
        instance.uses(runtime)?;
    }
    id()
}

/// `clean` with the id and the runtimes of each sakadmin that ended; its file goes when nothing of it
/// is left. Its file is locked meanwhile, so no other sakadmin cleans up the same. The errors
pub(crate) fn ended(
    directory: &Path,
    mut clean: impl FnMut(&str, &[String]) -> Result<(), String>,
) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut errors = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(SUFFIX).filter(|id| is_id(id)) else {
            continue;
        };
        let path = entry.path();
        // gone meanwhile, or not ours to read
        let Ok(mut file) = OpenOptions::new().read(true).write(true).open(&path) else {
            continue;
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => continue,
            Err(TryLockError::Error(error)) => {
                errors.push(error.to_string());
                continue;
            }
        }
        let mut runtimes = String::new();
        let cleaned = file
            .read_to_string(&mut runtimes)
            .map_err(|error| error.to_string())
            .and_then(|_| {
                let runtimes: Vec<String> = runtimes.lines().map(str::to_string).collect();
                clean(id, &runtimes)
            });
        match cleaned {
            Ok(()) => {
                let _ = std::fs::remove_file(&path);
            }
            Err(error) => errors.push(error),
        }
    }
    errors
}

/// an id is part of the names of what is deleted, so it is nothing else
fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests;
