//! what restic of a backup gets besides its environment: the paths on its standard input, the
//! excludes in a file only the user reads

use sak_desktop_shared::private::Temporary;
use std::io::Write;

/// gives `paths` to restic, one a line (`--files-from-verbatim -`), on a thread: restic may not read
/// them all before it writes. The end of the input is the end of the list, so one that was not
/// given as a whole must fail the run: its snapshot would miss the rest, and the expiry could then
/// remove the last ones that have it
pub(crate) fn give_paths(
    mut stdin: impl Write + Send + 'static,
    paths: &[String],
) -> std::thread::JoinHandle<std::io::Result<()>> {
    let mut lines = String::new();
    for path in paths {
        lines.push_str(path);
        lines.push('\n');
    }
    std::thread::spawn(move || {
        stdin.write_all(lines.as_bytes())?;
        stdin.flush()
    })
}

/// the excludes of a plan as the file restic reads them from, only the user reads it, restic takes
/// them from no standard input; none without a pattern
pub(crate) fn exclude_file(
    excludes: &crate::core::excludes::Excludes,
) -> std::io::Result<Option<Temporary>> {
    if excludes.lines().is_empty() {
        return Ok(None);
    }
    let lines: Vec<String> = excludes.patterns.lines().map(String::from).collect();
    Temporary::with_lines("sak-backup", "excludes", &lines).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_that_are_not_given_as_a_whole_are_an_error() {
        /// takes `0` bytes, then fails, as a pipe whose reader is gone
        struct Breaks(usize);
        impl Write for Breaks {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                let taken = bytes.len().min(self.0);
                self.0 -= taken;
                Ok(taken)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let paths = ["/home/anna/a b".to_string(), "/etc".to_string()];
        assert!(give_paths(Breaks(100), &paths).join().unwrap().is_ok());
        let error = give_paths(Breaks(15), &paths).join().unwrap().unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
}
