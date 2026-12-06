//! files and directories that only the user can use: private from the start, never made private
//! after they were there for others

use crate::encoding::random_hex;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// what the user may do with a file; nobody else may do anything
#[derive(Clone, Copy)]
pub enum Access {
    Read,
    ReadWrite,
}

/// a new file, private from the start; never one that is there already, also a link
pub fn new_file(path: &Path, access: Access) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(
        &mut options,
        match access {
            Access::Read => 0o400,
            Access::ReadWrite => 0o600,
        },
    );
    #[cfg(not(unix))]
    let _ = access;
    options.open(path)
}

/// a new directory, private from the start; one that is there is an error
pub fn new_dir(path: &Path) -> std::io::Result<()> {
    builder().create(path)
}

/// the directory and those above it that are not there, each private; those that are there stay
pub fn dirs(path: &Path) -> std::io::Result<()> {
    builder().recursive(true).create(path)
}

fn builder() -> DirBuilder {
    #[allow(unused_mut)]
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

/// a file of the temporary folder only the user reads; it goes when it is dropped
pub struct Temporary(PathBuf);

impl Temporary {
    /// a new one with `lines`, `<prefix>-<random>.<kind>`, e.g. the excludes a program reads
    pub fn with_lines(prefix: &str, kind: &str, lines: &[String]) -> std::io::Result<Temporary> {
        let name = random_hex::<16>().map_err(std::io::Error::other)?;
        let path = std::env::temp_dir().join(format!("{prefix}-{name}.{kind}"));
        let mut file = new_file(&path, Access::ReadWrite)?;
        let temporary = Temporary(path);
        for line in lines {
            writeln!(file, "{line}")?;
        }
        file.sync_all()?;
        Ok(temporary)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(test: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "sak-private-{test}-{}-{}",
            std::process::id(),
            random_hex::<4>().unwrap()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        directory
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn directories_are_only_for_the_user_and_those_that_are_there_stay() {
        let top = directory("dirs");
        let below = top.join("a").join("b");
        dirs(&below).unwrap();
        // there already: fine for `dirs`, an error for `new_dir`
        dirs(&below).unwrap();
        assert!(new_dir(&below).is_err());
        new_dir(&top.join("c")).unwrap();
        #[cfg(unix)]
        for path in [&top, &top.join("a"), &below, &top.join("c")] {
            assert_eq!(mode(path), 0o700, "{}", path.display());
        }
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn a_file_is_only_for_the_user_from_the_start_and_never_one_that_is_there() {
        let top = directory("files");
        dirs(&top).unwrap();
        let (read, write) = (top.join("read"), top.join("write"));
        new_file(&read, Access::Read).unwrap();
        new_file(&write, Access::ReadWrite).unwrap();
        #[cfg(unix)]
        {
            assert_eq!(mode(&read), 0o400);
            assert_eq!(mode(&write), 0o600);
        }
        let again = new_file(&write, Access::ReadWrite).unwrap_err();
        assert_eq!(again.kind(), std::io::ErrorKind::AlreadyExists);
        // a link is not followed
        #[cfg(unix)]
        {
            let link = top.join("link");
            std::os::unix::fs::symlink(top.join("elsewhere"), &link).unwrap();
            assert!(new_file(&link, Access::ReadWrite).is_err());
            assert!(!top.join("elsewhere").exists());
        }
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn a_temporary_file_has_its_lines_is_only_for_the_user_and_goes_when_dropped() {
        let lines = [
            "/home/anna/Documents".to_string(),
            "/home/anna/a b".to_string(),
        ];
        let temporary = Temporary::with_lines("sak-test", "excludes", &lines).unwrap();
        let path = temporary.path().to_path_buf();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("sak-test-") && name.ends_with(".excludes"),
            "{name}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "/home/anna/Documents\n/home/anna/a b\n"
        );
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        drop(temporary);
        assert!(!path.exists());
    }
}
