//! files and directories that only the user can use

use std::fs::{DirBuilder, File, OpenOptions};
use std::path::Path;

/// what the user may do with a file; nobody else may do anything
#[derive(Clone, Copy)]
pub(crate) enum Access {
    Read,
    ReadWrite,
}

/// a new file, private from the start; never one that is there already, also a link
pub(crate) fn new_file(path: &Path, access: Access) -> std::io::Result<File> {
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
pub(crate) fn new_dir(path: &Path) -> std::io::Result<()> {
    builder().create(path)
}

/// the directory and those above it that are not there, each private; those that are there stay
pub(crate) fn dirs(path: &Path) -> std::io::Result<()> {
    builder().recursive(true).create(path)
}

fn builder() -> DirBuilder {
    #[allow(unused_mut)]
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}
