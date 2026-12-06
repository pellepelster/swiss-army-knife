//! how a command of restic runs and what is read of its output

use crate::core::progress::Said;
use crate::core::run::{RunError, failed};
use sak_desktop_shared::encoding::lines;
#[cfg(test)]
use std::process::Stdio;
use std::process::{ChildStderr, ChildStdout, Command, Output};

/// runs a command of restic that no cancel stops
pub(crate) fn uncancelled(command: &mut Command) -> Result<Output, RunError> {
    command.output().map_err(failed)
}

/// gets each line of the standard error of a command first: the ones it takes are not in the
/// output (`read_all`)
pub(crate) type Take<'a> = &'a mut (dyn FnMut(&str) -> bool + Send);

/// runs a command with what `take` leaves of its standard error, e.g. a restore (`Restic::restore`)
pub(crate) type RunTaking<'a> = &'a dyn Fn(&mut Command, Take) -> Result<Output, RunError>;

/// `uncancelled` with what `take` leaves of the standard error
#[cfg(test)]
pub(crate) fn uncancelled_taking(command: &mut Command, take: Take) -> Result<Output, RunError> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    read_all(stdout, stderr, take, || child.wait().map_err(failed))
}

/// the output of a started command until `wait` gives its end: all of its standard output, of its
/// standard error the lines `take` does not take, the first and the last ones (`Said`). Neither
/// grows with what restic says of each file (BK-14)
pub(crate) fn read_all(
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    take: Take,
    wait: impl FnOnce() -> Result<std::process::ExitStatus, RunError>,
) -> Result<Output, RunError> {
    std::thread::scope(|scope| {
        let stdout = scope.spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = stdout {
                let _ = std::io::Read::read_to_end(&mut pipe, &mut bytes);
            }
            bytes
        });
        let stderr = scope.spawn(move || {
            let mut said = Said::default();
            for line in stderr.into_iter().flat_map(lines) {
                if !take(&line) {
                    said.push(line);
                }
            }
            said.text()
        });
        let status = wait();
        let stdout = stdout.join().unwrap_or_default();
        let stderr = stderr.join().unwrap_or_default();
        Ok(Output {
            status: status?,
            stdout,
            stderr: stderr.into_bytes(),
        })
    })
}
