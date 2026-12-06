//! what the window and the command line of sakbackup share: the api of the instance for the
//! repositories and the backup plans, restic of this computer, the passwords of the repositories,
//! and the runs: backups, restores and the snapshots. Nothing here knows tauri or the
//! terminal; gui/ and cli/ are thin on top of it

pub mod api;
pub mod checks;
pub mod excludes;
pub mod machine;
pub mod passwords;
pub mod plans;
pub mod presets;
mod progress;
pub(crate) mod repository;
pub mod restic;
pub mod restore;
pub mod run;
pub mod runs;
pub mod snapshots;

/// sakbackup as its release has it, what its update looks for (sak_desktop_shared::update)
/// the identifier of tauri.conf.json: the config directory of the window and of the command line
pub const IDENTIFIER: &str = "io.pelle.sak.backup";

pub const APP: sak_desktop_shared::update::App =
    sak_desktop_shared::update::App::new("sakbackup", "sak-backup");

#[cfg(test)]
mod tests {
    // the boundary: the shared code names neither the window nor the command line
    sak_desktop_shared::core_tests!(
        core: concat!(env!("CARGO_MANIFEST_DIR"), "/src/core"),
        files: 15,
    );
}
