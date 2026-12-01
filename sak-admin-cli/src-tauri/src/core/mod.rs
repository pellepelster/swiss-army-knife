//! what the window and the command line share. Nothing in here knows tauri or clap

pub mod ansible_roles;
pub mod backup;
pub mod checks;
pub mod cleanup;
pub mod config;
pub mod container;
pub mod deployments;
pub mod dns_mode;
pub mod encoding;
pub mod error;
pub mod events;
pub mod i18n;
pub mod images;
pub mod instances;
pub mod keys;
pub mod local;
pub mod maintenance;
pub(crate) mod private;
pub mod progress;
pub mod providers;
pub mod provision;
pub mod roles;
pub mod runs;
pub mod runtime;
pub mod sak_backend;
pub mod smtp;
pub mod ssh;
pub mod ssh_config;

/// the version of SAK this sakadmin is (`VERSION` of the build, `build.rs`), the tag of the images
/// it pulls and deploys; `latest` for a build that is no release
pub const VERSION: &str = sak_desktop_shared::VERSION;

/// the identifier of sakadmin: the config directory of the window and of the command line
pub const IDENTIFIER: &str = "io.pelle.sak.cli";

/// sakadmin as its release has it, what its update looks for (sak_desktop_shared::update)
pub const APP: sak_desktop_shared::update::App =
    sak_desktop_shared::update::App::new("sakadmin", "sak-admin-cli");

/// the variable that sets another tag of the images than the version, e.g. `<version>-rc` to test
/// the images of a release before it is released
pub const IMAGE_TAG_VARIABLE: &str = "SAK_DOCKER_IMAGE_TAG";

/// the tag of the images sakadmin runs and the server pulls: `SAK_DOCKER_IMAGE_TAG` when it is set,
/// else the version
pub fn image_tag() -> &'static str {
    static TAG: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        std::env::var(IMAGE_TAG_VARIABLE)
            .ok()
            .map(|tag| tag.trim().to_string())
            .filter(|tag| !tag.is_empty())
            .unwrap_or_else(|| VERSION.to_string())
    });
    &TAG
}

#[cfg(test)]
mod tests {
    /// what the deployments are made of does not know them: they use it, never the other way
    #[test]
    fn what_the_deployments_use_does_not_know_them() {
        let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core");
        for module in [
            "ansible_roles",
            "dns_mode",
            "events",
            "progress",
            "provision",
            "roles",
            "runs",
            "smtp",
            "ssh",
        ] {
            for file in [format!("{module}.rs"), format!("{module}/tests.rs")] {
                let source = match std::fs::read_to_string(core.join(&file)) {
                    Ok(source) => source,
                    Err(_) if file.ends_with("tests.rs") => continue,
                    Err(error) => panic!("{file}: {error}"),
                };
                assert!(!source.contains("core::deployments"), "{file}");
            }
        }
    }

    /// each file of the deployments says what it uses
    #[test]
    fn no_file_of_the_deployments_takes_all_of_another() {
        let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core");
        for entry in std::fs::read_dir(core.join("deployments")).unwrap() {
            let path = entry.unwrap().path();
            let tests = path.file_name().is_some_and(|name| name == "tests.rs");
            if path.extension().is_some_and(|extension| extension == "rs") && !tests {
                let source = std::fs::read_to_string(&path).unwrap();
                assert!(!source.contains("use super::*;"), "{}", path.display());
            }
        }
    }

    /// the boundary: the shared code names neither the window nor the command line
    #[test]
    fn core_knows_neither_tauri_nor_clap() {
        // every file below src/core, so a new one is checked too
        fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    found.push(path);
                }
            }
        }
        let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/core");
        let mut found = Vec::new();
        sources(&core, &mut found);
        assert!(found.len() > 20, "{found:?}");
        // this file names the words, in its doc and here
        for path in found
            .into_iter()
            .filter(|path| *path != core.join("mod.rs"))
        {
            let source = std::fs::read_to_string(&path).unwrap();
            for word in ["tauri", "clap"] {
                assert!(
                    !source.contains(word),
                    "{} mentions {word}",
                    path.strip_prefix(&core).unwrap().display()
                );
            }
        }
    }
}
