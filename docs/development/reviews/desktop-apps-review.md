---
title: "Review: the desktop apps sakadmin and sakbackup"
linkTitle: "Desktop apps"
description: "The review of the two desktop apps (sakadmin, sakbackup), what they share (sak-desktop-shared), their build and their release: what is still open, and what was not tried."
weight: 12
---

# Review: the desktop apps sakadmin and sakbackup

**Created:** 2026-11-23

**Checked again:** 2026-11-30, each finding against the code. Only the open findings are listed; the fixed ones are in
the history of git.

Scope: sakadmin (`sak-admin-cli/src-tauri`, `sak-admin-cli/ui`), sakbackup (`sak-backup/src-tauri`, `sak-backup/ui`),
what both share (`sak-desktop-shared`), and what is around them: the tasks of `mise.toml`, the workflow
`swiss-army-knife.yml`, the cargo files and the docs. The questions: what is there twice and belongs in one place;
what can be simpler; what is wrong.

How sure a finding is: **read** (traced in the code, not run), **suspected** (depends on how a library, the webview or
a runner behaves).

## Could fix

### Architecture

#### `DA-11` Each desktop crate has a lockfile of its own (read)

There is no cargo workspace: the two apps, `sak-cloud` and the shared crate have four lockfiles, whose versions can
differ. `docs:window` and the tasks that only run or build sakadmin call cargo without `--locked`.

Fix: one workspace, or a check that the shared dependencies have the same version; `--locked` in these tasks.

#### `DA-50` Half of the shared crate is sakbackup's only (read)

Only sakbackup uses `session`, `window`, `api`, `instances`, the keychain of `secrets` and the session part of `cli`.
sakadmin uses `write_checked` and `is_command_line` of the last two, but compiles keyring with zbus too. Its page gets
`login.js` and all `ui.login.*` texts; its tests list `login.js` as unused (`gui/mod.rs`, `gui/errors.rs`).

Fix: a feature `sign-in` that sakbackup enables, and `DESKTOP-5` and the README that say so.

### Duplication and names

#### `DA-19` The command lines differ where they need not (read)

- No password and no terminal: sakadmin ends with 2 (`cli/secrets.rs`), sakbackup with 1.
- `EXIT_UPDATE_AVAILABLE` is in `core/error.rs` of sakadmin and in `cli/mod.rs` of sakbackup. It belongs next to
  `update::run` in the shared crate.
- sakadmin prints each line with the time and a level, and lists its exit codes in `--help`. sakbackup prints plain
  lines, and its exit codes are in a comment of the code only.
- The help of `sakadmin update` names the checksum only, the one of sakbackup also names the signature.
- sakbackup answers the update before `command()`, which has an `unreachable!` for it. sakadmin needs none.

#### `DA-21` What is still of sakadmin in the shared update (read)

- The trusted root is `sak-admin-cli/src-tauri/trusted_root.json`. The test of the shared update and three tasks of
  `mise.toml` (`desktop:sign`, `admin-cli:release`, `image:sign`) read it there. It belongs in `sak-desktop-shared/`.
- Tests of `update.rs` name sakadmin and mean both apps, for example
  `the_trusted_root_of_the_repository_is_the_one_sakadmin_embeds`. A comment there names `mise run admin-cli:release`.

#### `DA-23` Names and docs that say sakadmin and mean both (read)

- `admin-cli:release` publishes both apps. `admin-cli:test:unit` tests all four crates, `admin-cli:test:integration`
  both apps. `admin-cli:install` installs the tauri command line of both.
- `sak-backup/README.md` says that the plans, repositories and snapshots "are empty for now".
- `components/BACKUP.md` says "Nothing goes to a third party", but an update asks GitHub when the user starts it. It has
  no rule for the update; `SAKADMIN-8` names sakadmin only.
- `ACCEPTED-RISKS.md` says that the trusted root "is built into sakadmin"; sakbackup has it too.

#### `DA-52` Small things written twice (read)

- sakadmin: "the first Hetzner token or `no_provider`" three times (`queries.rs` twice, `prepare.rs`).
- sakadmin: the default location `nbg1` four times (`cli/args.rs`, `gui/deployments.rs`, `input.rs`, `model/spec.rs`).
  The command line rejects a wrong `SAK_LOCATION`, the window takes `nbg1` without a word.
- sakadmin: the default sender `noreply@<root domain>` three times (`input.rs`, `create.js`, `deployment.js`).
- sakbackup: the tray rounds the percent of a run down (`gui/tray.rs`), the window and the command line round it to the
  nearest one, so the tray can say 99% when the row says 100%. The whole percent belongs in `RunEvent::Progress`.

### Smaller defects

#### `DA-9` The token of a repository is in `RESTIC_REPOSITORY` (suspected)

restic gets its repository in the environment, and the address has the token of the repository
(`core/restic.rs`). Only the user reads the environment. It matters only when restic prints the address as it is.

Fix: check what restic prints. If it prints the token, remove it from each text of restic that sakbackup shows.

#### `DA-54` sakadmin: running the checks again fails on a known token (suspected)

`gui/checks.rs` adds the token of `HCLOUD_TOKEN`, and `ProviderTokens::add` refuses a duplicate. When the page loads
again, the splash screen ends with that error, and the user can only quit.

Fix: a duplicate is no error there.

#### `DA-55` sakadmin: secrets left in memory, and a failure that is hidden (read)

- `encode_private_key` (`core/keys.rs`) leaves the private key in buffers that are not wiped: `private`, `secret`,
  `blob` and `encoded`.
- After a destroy with its data, `let _ = delete_settings` (`deployments/apply.rs`) hides that the local settings are
  still there.

Fix: `Zeroizing` buffers; say that the settings could not be deleted.

#### `DA-57` Shared: smaller things (read)

- The staged file of an update has a fixed name (`target.with_extension("update")`), and `std::fs::write` follows a
  symlink. Two updates at the same time write the same file (`install.rs`, `write_beside`). Fix: `create_new` with a
  random suffix and the mode 0755 at creation.
- `SessionManager::request` joins its path to the api, so an absolute URL would get the token. No caller gives one, but
  the function is public. Fix: refuse a path that is not relative.
- The `Exec` of the desktop entry does not write `%` as `%%` (`desktop.rs`), so a path with `%` breaks the launcher.
- Public, but used in their own file or its tests only: `SessionManager::with_timeout`, `update::is_release`,
  `update::check` and `update::install`.

#### `DA-63` A sign-out does not say that its token may still be in the keychain (read)

`SessionManager::forget` and `forget_token` only print a failed removal to the standard error. A sign-out looks
done while the token can still be there; it is valid for up to 30 days. A sign-in whose token cannot be kept has
the same gap: when the keychain also keeps the token of the sign-in before, the next start can use that one.

Fix: `forget` answers a `Result`. After a sign-out, and after such a sign-in, the window says it, with a button that
tries again.

### Tests and release

#### `DA-58` A missing text or an old copy of the shared UI shows only at runtime (read)

`text(key)` shows the key when there is no text (`ui/views.js`). No test checks the keys of `text('…')` and
`data-text` against `ui_texts()`. `ui/shared/` is a copy that the build embeds as it is; `cargo build` or `cargo test` without mise
takes an old copy without a word.

Fix: `text_tests!` next to `command_tests!`. The `build.rs` of each app compares or copies `sak-desktop-shared/ui`, and
runs again when it changes.

#### `DA-59` The tests run on linux only, and some never in CI (read)

Only `test-unit` runs the tests of the desktop crates, on linux: the code for windows and macOS is built, but never
tested. `backup:test:window`, `backup:test:restic`, the integration tests of the apps, clippy and fmt do not run in CI.

Fix: the tests of the shared crate in the macOS and windows jobs of `desktop-apps`; the tests of the window and the
integration tests in CI; clippy with `-D warnings` and `cargo fmt --check` in `admin-cli:test:unit`.

#### `DA-60` Gaps of the tests (read)

- sakadmin, unit tests: none of the apply (`apply_prepared`, `apply_resources`, `destroy`, `after_provisioning` and the
  order of `keep_settings` and `delete_settings`), of `maintenance::perform`, or in `gui/checks.rs`,
  `gui/providers.rs` and `gui/update.rs`.
- sakadmin, end to end: no maintenance, `ssh` or `ssh-config`, no cancel, and no create with the same name after a
  destroy that keeps the data.
- sakadmin, window: no change of the config, no maintenance and no cancel of a run.
- sakbackup: no tray. In the window: no restore that ends, and no delete of a snapshot.
- shared: no two updates at the same time (`DA-57`).

#### `DA-61` Fragile spots of the release (read; the first suspected)

- `desktop:build` finds a tool of the AppImage that is not pinned by `Downloading https://` in the log of tauri. When
  tauri changes this text or its color, the download is not found. Fix: after the build, check the pinned files again
  and fail on any other file in the cache of tauri.
- A tag that is not a plain `x.y.z` (`v1.2.0-rc.1`) is built too: its packages have the version 0.1.0 and a name that
  says another one. `gh release create` does not mark it as a pre-release, so the update offers it. Fix: on a tag,
  `desktop:build` fails unless the version is plain, or tauri gets the whole version and the release is
  `--prerelease`.
- The linux job of `desktop-apps` runs on ubuntu-24.04, the other linux jobs on 26.04. Its glibc decides where the
  apps start (`DA-64`), but the workflow does not say so. An update of the runner would raise it without a word.
- An updated AppImage keeps its file name with the old version. The docs could suggest a name without a version.
- `"targets": "all"` in both `tauri.conf.json` also configures dmg, msi and nsis, which no task builds.

#### `DA-64` The linux apps need a glibc that their packages do not name (read)

The sakbackup of v0.1.77 needs the glibc 2.38 (`__isoc23_strtol`, read with `objdump`). Ubuntu 22.04 has 2.35 and Debian
12 has 2.36, both still supported, so it cannot start there. The deb names no `libc6`, so it can be installed there. The
documentation says "for Debian and Ubuntu". The rpm, the AppImage and sakadmin were not checked; they are built on the
same runner.

Fix: the deb depends on `libc6 (>= 2.38)`, the rpm on the same glibc, and the documentation names the oldest releases.
Or build on an older system, when these releases must be supported.

## Not tried

These parts are tested only as far as the tests of linux go:

- **An existing deployment** (the labels of `core/deployments/model`): the tests with Hetzner did not run since the
  code moved, nor those of `sakadmin backup` and `restore` since they moved to core. Before the next deploy, the plan of
  an existing deployment with the same version and settings must show no changes.
- **Windows:** a restore where the files were; Ctrl-C on the command line of sakbackup.
- **macOS and windows:** the keychain, and that another user of the computer cannot read the arguments of a process,
  which the sign-in needs there (`START_SECRET`).
- **The real apps:** quit, restart and the tray; a D-Bus, docker or podman that does not answer; an AppImage, also its
  restart through `$APPIMAGE`.
- **restic:** the releases of `sak-backup/restic-versions.txt` on linux only (`mise run backup:test:restic`). A kill or
  a power cut can leave a lock, which needs `restic unlock`, and the file of the excludes.

## Not reviewed

`sak-admin-cli/cloud` beyond what the core of sakadmin uses; the german texts; whether a ruleset of the repository names
the jobs of `desktop-apps`; the size of the caches of the workflow; whether the name of the desktop file of the deb
matters for the icon of the taskbar on wayland.
