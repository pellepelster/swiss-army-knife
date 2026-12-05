//! the backups of a deployment. `sak-backend backup` on the server writes all data as one tar
//! stream, compressed with zstd and encrypted with age to the recipient of the backup key; sakadmin
//! stores the bytes as they come in `~/.sak/<name>/backups/<name>-<UTC time>.age.sak` and decrypts
//! them once to check them. A restore decrypts a backup and streams it, still compressed, into
//! `sak-backend restore`, which checks it before it replaces the data. The plain data is never on
//! the disk of the user, the secret half of the key never on the server

use crate::core::keys::BackupKey;
use crate::core::local::{create_private_dir, create_private_file};
use crate::core::sak_backend::{self, Command};
use crate::core::ssh::{SshTarget, Stream, while_active};
use rust_i18n::t;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// a backup whose server sends neither data nor a message for this long is stopped
const STALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// the most bytes of a backup sakadmin writes to the disk (SEC-61): 16 TiB. A backup holds the data
/// of the data volume only, compressed; the largest volume of hetzner has 10 TB (10 240 GB). The
/// margin is for the headers of tar, zstd and age, which add less than 1% to data that does not
/// compress. More than this is no backup of the server, its writing stops
const MAX_BACKUP_BYTES: u64 = 16 << 40;
// more than the largest volume and half of it again
const _: () = assert!(MAX_BACKUP_BYTES > 10_240 * (1 << 30) * 3 / 2);

/// a writer that takes at most `left` more bytes; one more is an error
struct Limited<W> {
    writer: W,
    left: u64,
}

impl<W: Write> Write for Limited<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() as u64 > self.left {
            return Err(std::io::Error::other(
                t!("common.backup.too_large", max = MAX_BACKUP_BYTES >> 40).to_string(),
            ));
        }
        let written = self.writer.write(bytes)?;
        self.left -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}

/// what a backup ends with: its file and its size in bytes
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    pub size: u64,
}

/// `~/.sak/<name>/backups`, where the backups of a deployment are, next to its settings
pub fn directory(name: &str) -> Result<PathBuf, String> {
    Ok(crate::core::local::directory(name)?.join("backups"))
}

/// `<name>-<UTC time>.age.sak`, e.g. `alpha-20261029T080000Z.age.sak`
pub fn file_name(name: &str, time: chrono::DateTime<chrono::Utc>) -> String {
    format!("{name}-{}.age.sak", time.format("%Y%m%dT%H%M%SZ"))
}

/// the plain stream of a backup, as `sak-backend backup` wrote it before age: still compressed
fn decrypted(path: &Path, key: &BackupKey) -> Result<impl Read + Send + use<>, String> {
    let file = File::open(path).map_err(|error| {
        t!(
            "common.backup.not_read",
            path = path.display(),
            error = error
        )
        .to_string()
    })?;
    let decryptor = age::Decryptor::new_buffered(BufReader::new(file)).map_err(|error| {
        t!(
            "common.backup.not_decrypted",
            path = path.display(),
            error = error
        )
        .to_string()
    })?;
    decryptor
        .decrypt(std::iter::once(key.identity() as &dyn age::Identity))
        .map_err(|error| {
            t!(
                "common.backup.not_decrypted",
                path = path.display(),
                error = error
            )
            .to_string()
        })
}

/// decrypts the whole backup and throws the plain bytes away: age authenticates each chunk and
/// marks the last one, so a changed, a truncated or another key's backup fails here. The size
/// of the plain stream
pub fn check(path: &Path, key: &BackupKey) -> Result<u64, String> {
    let mut plain = decrypted(path, key)?;
    std::io::copy(&mut plain, &mut std::io::sink()).map_err(|error| {
        t!(
            "common.backup.not_decrypted",
            path = path.display(),
            error = error
        )
        .to_string()
    })
}

/// `<file>.<instance>.partial`, the file while the sakadmin `instance` writes it (`instances`)
fn partial(path: &Path, instance: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{instance}.partial"));
    PathBuf::from(name)
}

/// removes the partial backups of the sakadmin `instance`, which ended; `deployments` is `~/.sak`
pub(crate) fn remove_partial_files(deployments: &Path, instance: &str) -> Result<(), String> {
    let suffix = format!(".age.sak.{instance}.partial");
    let entries = |directory: &Path| std::fs::read_dir(directory).into_iter().flatten().flatten();
    for deployment in entries(deployments) {
        for file in entries(&deployment.path().join("backups")) {
            if file.file_name().to_string_lossy().ends_with(&suffix) {
                std::fs::remove_file(file.path())
                    .map_err(|error| format!("{}: {error}", file.path().display()))?;
            }
        }
    }
    Ok(())
}

/// a backup of the deployment of `target` to `path` (`directory` and `file_name`), its
/// directories made when they are not there; each message of the server goes to `on_line`. A
/// backup that fails leaves no file
pub fn backup(
    runtime: &str,
    target: &SshTarget,
    key: &BackupKey,
    path: &Path,
    on_line: &mut (dyn FnMut(String) + Send),
) -> Result<Backup, String> {
    if let Some(directory) = path.parent() {
        create_private_dir(directory)?;
    }
    let path = path.to_path_buf();
    let partial = partial(&path, crate::core::instances::id()?);
    // a signal ends the process before anything below can delete it
    let _tracked = crate::core::runs::track_file(&partial);
    let result = (|| {
        let mut file = std::io::BufWriter::new(create_private_file(&partial)?);
        let recipient = key.recipient();
        let mut limited = Limited {
            writer: &mut file,
            left: MAX_BACKUP_BYTES,
        };
        // no limit of time in all, a backup can be large; the check below is not part of it
        while_active(STALL_TIMEOUT, |activity| {
            sak_backend::run(
                runtime,
                target,
                Command::Backup {
                    recipient: &recipient,
                },
                Stream::Out(&mut activity.watch(&mut limited)),
                &mut |line| {
                    activity.seen();
                    on_line(line);
                },
            )
        })?;
        file.into_inner()
            .map_err(|error| error.to_string())?
            .sync_all()
            .map_err(|error| error.to_string())?;
        check(&partial, key)?;
        std::fs::rename(&partial, &path).map_err(|error| {
            t!(
                "common.backup.not_written",
                path = path.display(),
                error = error
            )
            .to_string()
        })?;
        let size = std::fs::metadata(&path)
            .map_err(|error| error.to_string())?
            .len();
        Ok(Backup {
            path: path.clone(),
            size,
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// replaces the data of the deployment with the backup at `path`, checked first in full, so
/// a wrong password or a damaged file fails before the server changes. `sak-backend restore` checks
/// the name of the deployment and the database before it replaces anything
pub fn restore(
    runtime: &str,
    target: &SshTarget,
    key: &BackupKey,
    path: &Path,
    on_line: &mut (dyn FnMut(String) + Send),
) -> Result<(), String> {
    check(path, key)?;
    let mut plain = decrypted(path, key)?;
    sak_backend::run(
        runtime,
        target,
        Command::Restore,
        Stream::In(&mut plain),
        on_line,
    )
}
/// a backup of the deployment `name` to `~/.sak/<name>/backups/`, its password checked first:
/// the server is found, the key derived, the file named; then `backup`. Each step and each line of
/// the server go to `on_line`. The command line and the window share it, each says the rest in its
/// own words (DA-48)
pub async fn perform_backup(
    manager: &crate::core::deployments::DeploymentManager,
    tokens: crate::core::providers::Tokens,
    container: &crate::core::container::ContainerRuntime,
    name: &str,
    password: &str,
    mut on_line: impl FnMut(String) + Send + 'static,
) -> Result<Backup, crate::core::error::SakadminError> {
    let name = name.trim().to_string();
    let target = manager.ssh_target(tokens, &name, password).await?;
    let runtime = runtime_of(container)?;
    let key = crate::core::keys::backup_key(&name, password)?;
    let path = directory(&name)?.join(file_name(&name, chrono::Utc::now()));
    on_line(
        t!(
            "common.backup.started",
            name = name,
            host = target.host.as_str()
        )
        .to_string(),
    );
    tokio::task::spawn_blocking(move || backup(runtime, &target, &key, &path, &mut on_line))
        .await
        .map_err(|error| error.to_string())?
        .map_err(Into::into)
}

/// replaces the data of the deployment `name` with the backup in `file`, its password checked
/// first; `confirm` is asked with the name before anything changes, the face asks the user there
/// (the command line: the name typed, or --yes). Each step and each line go to `on_line` (DA-48)
// the parts of a restore as a face has them, as `maintenance::perform` takes them
#[allow(clippy::too_many_arguments)]
pub async fn perform_restore(
    manager: &crate::core::deployments::DeploymentManager,
    tokens: crate::core::providers::Tokens,
    container: &crate::core::container::ContainerRuntime,
    name: &str,
    password: &str,
    file: &Path,
    confirm: impl FnOnce(&str) -> Result<(), crate::core::error::SakadminError>,
    mut on_line: impl FnMut(String) + Send + 'static,
) -> Result<(), crate::core::error::SakadminError> {
    let name = name.trim().to_string();
    let target = manager.ssh_target(tokens, &name, password).await?;
    let runtime = runtime_of(container)?;
    let key = crate::core::keys::backup_key(&name, password)?;
    confirm(&name)?;
    on_line(
        t!(
            "common.backup.restore_started",
            name = name,
            host = target.host.as_str(),
            path = file.display()
        )
        .to_string(),
    );
    let path = file.to_path_buf();
    tokio::task::spawn_blocking(move || restore(runtime, &target, &key, &path, &mut on_line))
        .await
        .map_err(|error| error.to_string())?
        .map_err(Into::into)
}

/// the container runtime the backup runs its tools in
fn runtime_of(
    container: &crate::core::container::ContainerRuntime,
) -> Result<&'static str, crate::core::error::SakadminError> {
    Ok(container.needed()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::keys::backup_key;
    use chrono::TimeZone;

    fn key() -> BackupKey {
        backup_key("alpha", "a password of sixteen").unwrap()
    }

    /// what `age -r <recipient>` on the server writes, with the crate
    fn encrypted(key: &BackupKey, plain: &[u8]) -> Vec<u8> {
        use std::str::FromStr;
        let recipient = age::x25519::Recipient::from_str(&key.recipient()).unwrap();
        let encryptor =
            age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
                .unwrap();
        let mut out = Vec::new();
        let mut writer = encryptor.wrap_output(&mut out).unwrap();
        writer.write_all(plain).unwrap();
        writer.finish().unwrap();
        out
    }

    fn temp_dir(test: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sakadmin-backup-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_backup_is_named_after_the_deployment_and_the_time_in_utc() {
        let time = chrono::Utc.with_ymd_and_hms(2026, 10, 29, 8, 0, 0).unwrap();
        assert_eq!(file_name("alpha", time), "alpha-20261029T080000Z.age.sak");
        assert!(
            directory("alpha")
                .unwrap()
                .ends_with(Path::new(".sak/alpha/backups"))
        );
    }

    #[test]
    fn a_backup_decrypts_only_complete_unchanged_and_with_its_own_key() {
        let dir = temp_dir("check");
        // more than one chunk of 64 KiB
        let plain: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let bytes = encrypted(&key(), &plain);
        let path = dir.join("alpha.age.sak");
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(check(&path, &key()).unwrap(), plain.len() as u64);
        let mut read = Vec::new();
        decrypted(&path, &key())
            .unwrap()
            .read_to_end(&mut read)
            .unwrap();
        assert_eq!(read, plain);

        // truncated at a chunk boundary and in the middle of one
        for length in [bytes.len() - 17, bytes.len() / 2] {
            std::fs::write(&path, &bytes[..length]).unwrap();
            assert!(check(&path, &key()).is_err(), "truncated to {length}");
        }
        let mut changed = bytes.clone();
        let middle = changed.len() / 2;
        changed[middle] ^= 1;
        std::fs::write(&path, &changed).unwrap();
        assert!(check(&path, &key()).is_err());

        std::fs::write(&path, &bytes).unwrap();
        let other = backup_key("alpha", "another password here").unwrap();
        assert!(check(&path, &other).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_backup_larger_than_the_most_is_not_written_further() {
        let mut written = Vec::new();
        let mut limited = Limited {
            writer: &mut written,
            left: 10,
        };
        limited.write_all(b"0123456789").unwrap();
        let error = limited.write_all(b"x").unwrap_err();
        assert_eq!(
            error.to_string(),
            t!("common.backup.too_large", max = 16).to_string()
        );
        assert_eq!(written, b"0123456789");
    }

    #[test]
    fn a_partial_file_is_only_for_the_user_and_never_replaces_one() {
        let dir = temp_dir("partial");
        let nested = dir.join("backups").join("alpha");
        create_private_dir(&nested).unwrap();
        let path = partial(&nested.join("alpha-20261029T080000Z.age.sak"), "1a2b");
        assert!(path.ends_with("alpha-20261029T080000Z.age.sak.1a2b.partial"));
        create_private_file(&path).unwrap();
        assert!(create_private_file(&path).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&nested), 0o700);
            assert_eq!(mode(&path), 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
