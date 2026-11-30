//! what a run of a backup plan leaves out (the excludes of the plan, kept on the instance with it):
//! the patterns of restic, one a line as the user wrote them with comments, and whether the folders
//! marked as caches go too. A run hands them to restic (`--exclude-file`, `--iexclude-file` where the
//! file system ignores the case, `--exclude-caches`)

use rust_i18n::t;
use serde_json::Value;
use std::io::Read;
use std::path::Path;

/// the bytes of excludes a backup plan takes (ResticBackupPlanService of sak-backend)
const MAX_BYTES: usize = 65536;

/// the excludes of a backup plan
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Excludes {
    /// the patterns as the user wrote them, with comments and blank lines
    pub patterns: String,
    /// the folders marked as caches by a CACHEDIR.TAG are left out
    pub caches: bool,
}

impl Excludes {
    /// the excludes of a backup plan of the api
    pub fn of(plan: &Value) -> Excludes {
        Excludes {
            patterns: plan["excludes"].as_str().unwrap_or_default().to_string(),
            caches: plan["excludeCaches"].as_bool().unwrap_or_default(),
        }
    }

    /// the patterns restic reads: a line without its spaces, none for a blank line or a comment
    pub fn lines(&self) -> Vec<&str> {
        lines(&self.patterns)
    }

    /// the arguments of restic for them, with the file of the patterns (`patterns_file`)
    pub fn arguments(&self, patterns_file: Option<&Path>) -> Vec<std::ffi::OsString> {
        let mut arguments = Vec::new();
        if let Some(file) = patterns_file {
            arguments.push(
                if IGNORE_CASE {
                    "--iexclude-file"
                } else {
                    "--exclude-file"
                }
                .into(),
            );
            arguments.push(file.as_os_str().to_owned());
        }
        if self.caches {
            arguments.push("--exclude-caches".into());
        }
        arguments
    }
}

/// the patterns restic reads of `text`: a line without its spaces, none for a blank line or a
/// comment
pub fn lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect()
}

/// the excludes of a file, e.g. one of restic of before: a text of at most the size a plan takes,
/// else why it is none
pub fn read_file(path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    // never more than it takes to know that the file is too large
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| {
            t!(
                "common.excludes.file_unreadable",
                file = path.display().to_string(),
                error = error.to_string()
            )
            .to_string()
        })?;
    if bytes.len() > MAX_BYTES {
        return Err(t!("common.excludes.file_too_large", max = MAX_BYTES).to_string());
    }
    String::from_utf8(bytes).map_err(|_| t!("common.excludes.file_not_text").to_string())
}

/// no excludes, for the plans of the tests
#[cfg(test)]
pub static NO_EXCLUDES: Excludes = Excludes {
    patterns: String::new(),
    caches: false,
};

/// the file systems of macOS and windows ignore the case of a name, so do the excludes there
pub const IGNORE_CASE: bool = cfg!(any(target_os = "macos", windows));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_are_the_file_of_the_patterns_and_the_caches() {
        let excludes = Excludes {
            patterns: "node_modules".to_string(),
            caches: true,
        };
        let arguments = excludes.arguments(Some(Path::new("/tmp/x")));
        let option = if IGNORE_CASE {
            "--iexclude-file"
        } else {
            "--exclude-file"
        };
        assert_eq!(
            arguments,
            [option, "/tmp/x", "--exclude-caches"].map(std::ffi::OsString::from)
        );
        assert!(NO_EXCLUDES.arguments(None).is_empty());
    }

    #[test]
    fn a_file_of_excludes_is_a_text_of_the_size_a_plan_takes() {
        let path = std::env::temp_dir().join(format!("sakbackup-excludes-{}", std::process::id()));
        std::fs::write(&path, "a".repeat(MAX_BYTES)).unwrap();
        assert_eq!(read_file(&path).unwrap().len(), MAX_BYTES);
        std::fs::write(&path, "a".repeat(MAX_BYTES + 1)).unwrap();
        assert!(read_file(&path).unwrap_err().contains("65536"));
        std::fs::write(&path, [0xff, 0xfe]).unwrap();
        assert_eq!(
            read_file(&path),
            Err("The file is not a text file.".to_string())
        );
        std::fs::remove_file(&path).unwrap();
        let gone = read_file(&path).unwrap_err();
        assert!(gone.contains(&path.display().to_string()), "{gone}");
    }
}
