---
title: "Review: the desktop apps sakadmin and sakbackup"
linkTitle: "Desktop apps"
description: "The review of the two desktop apps (sakadmin, sakbackup) and of what they share (sak-desktop-shared), with their windows, their command lines, their core, their build and their release: their architecture, code that is there twice, what can be simpler and what is wrong."
weight: 12
---

# Review: the desktop apps sakadmin and sakbackup

**Created:** 2026-11-23

Scope: sakadmin (`sak-admin-cli/src-tauri`, `sak-admin-cli/ui`), sakbackup (`sak-backup/src-tauri`, `sak-backup/ui`),
what both share (`sak-desktop-shared`), and what is around them: the tasks of `mise.toml`, the workflow
`swiss-army-knife.yml`, the cargo files and the docs. The questions: what is there twice and belongs in one place;
what can be simpler; what is wrong.

How sure a finding is: **read** (traced in the code by a reviewer, not run), **suspected** (depends on how a
library, the webview or a runner behaves). Nothing was built or started for a review: a finding about the layout of
a window comes from the order of the elements and the stylesheets.

**First pass**, 2026-11-23, the working tree with sakbackup newly published and the update moved to the shared crate.
Fixed since, in the history of git: the three found while it ran (the window of sakadmin without the texts of the
shared footer, a restart of sakbackup during a restore or a delete of a snapshot, the footer above the sign-in view),
the defects `DA-2` to `DA-11`, what was there twice, `DA-12` to `DA-18`, the fields of `App` that never differed
(`DA-20`) and the tests that checked little (`DA-25`). Two of them are fixed in part:

- `DA-9`: the token of a repository is still in `RESTIC_REPOSITORY` (suspected to matter only when restic prints its
  address)
- `DA-11`: every build and test runs cargo with `--locked`, but there is no workspace: each app still has a lockfile
  of its own, with versions that differ

**Second pass**, 2026-11-23, at `c085ee78`: the architecture of both apps, their window, their command line and their
core (most of the core of sakadmin was not reviewed in the first pass), and the shared crate with its boundary to the
apps. Since the first pass came: excludes with presets, the throughput and the file of a run, a tray icon with the
progress, the look of a running plan, the deb, rpm and AppImage of linux with an update by install kind. Its findings
are `DA-26` to `DA-62`. The most serious claims were checked in the code before they were written down (`DA-26`,
`DA-27`, `DA-34`, `DA-36`, `DA-39`, `DA-41`, `DA-42`); the others are as the reviewers read them.

**Checked again:** 2026-11-23, after the fixes below: every finding listed is still open, the texts follow the code
(some lines named moved since).

Fixed since the second pass: `DA-1`, the sign-in that other users of the machine could take over off linux. There
the url the browser is started with has a secret of its sign-in now (`START_SECRET` in `session.rs`), and every other
request of the start page is answered 404 and ends nothing; it rests on macOS and windows showing the arguments of a
process to its user and an admin only, which was not tried on either. `DA-26` and `DA-27`: the plan says whether it deletes or
replaces something (`destroys`, computed in core, read by both faces); the window asks after the plan with what goes,
also for a destroy, and every apply of the window names the plan it showed (`apply_checked`), so a project that
changed since is refused (`SakadminPlanTest`). `DA-28`: `stop_runs` counts its stops, and a provisioning that sees a stop
since it was handed to its thread starts no container, also when the stop came before its run was tracked. `DA-29`: closed while a SAK instance changes, the window of sakadmin stays and
asks; a yes stops the work as cancel does and quits. Found on the way: a change of `locales/` alone rebuilt none of the
three desktop crates, so a build kept old texts; their build scripts name `locales` now. `DA-32`: a backup is one run from its
start to its end (`Runs::begin`), so a cancel while the instance is asked or the password looked up stops it before
restic, and one during the expiry kills forget or prune; the snapshot is done then and the expiry says it was
cancelled. `DA-34`: the tray says nothing runs again after a backup, a restore or a delete of a
snapshot, whatever it showed. `DA-35`: closed during a run without a tray, the window asks as the tray's Quit does. Both
were not tried with a tray, the tests of the window have none. `DA-33`: a backup, a restore and a delete of a snapshot are one run at a time
(`Runs::begin`), and each locks its repository for every other sakbackup of the user (a lock file in the config
directory, `try_lock`), so the command line next to the window is refused with its own text; the snapshots page offers
no delete while a run goes on. Left: a restore can not be cancelled, and the app has no single instance (the lock makes
a second window harmless). `DA-43`: a cancel or a sign-out while the token is exchanged ends the sign-in: the
flag is checked after the exchange and after `who_am_i`, and under the lock of the session after the keychain, which
forgets the token again when it was stopped; the window remembers the instance with the api the sign-in returns. `DA-48`:
the backup and the restore of sakadmin are `core::backup::perform_backup` and `perform_restore`; the command line keeps
its lines and its confirmation (checked by the unit tests and the build; the run itself is in the e2e tests on
Hetzner, which did not run). `DA-24`: all of it; `UX-13` points to the new `DESKTOP-4`, the footer is made by `update.js`,
the icon of sakadmin's views by its `app.js`, and `$`, `invoke`, `Channel` and `element` come from `views.js`. `DA-31`: the messages of a
failed call of the provider have the causes of the error (`with_causes`), also those of the check of a token and the
error of a deployment that can not be compared. `DA-51`: the
modules are split, the code only moved (compared line by line), but for the rows of a plan, which are built in
`plan.rs` from one base row: `queries.rs`, `prepare.rs` and `apply.rs` of sakadmin's deployments; `args.rs`,
`progress.rs` and `messages.rs` of sakbackup's command line, `runs.rs` and `progress.rs` of its core; `address.rs`,
`loopback.rs` and `install.rs` (the part of `DA-50`) of the shared crate. Left as they are: sakadmin's `provision.rs`,
`maintenance.rs`, `ssh.rs`, `cli/args.rs` and `create.js`, large but each about one thing. `DA-41`: `desktop:ui`
gives each app its own images; the `icon.svg` of sakbackup is `web/icons/backups.svg`, which its other icons are
rendered from, and it gets no logos of the providers. `DA-45`: the core of
sakbackup uses tokio and prints nothing; a keychain that fails in a run goes to what the window or the command line
gives (`PasswordStore::keychain`), a failed "Forget the password" is an error (this part of `DA-37`). An error of
sakadmin names its `Hint`, also the one of a pending reboot, and the command line and the window each say it
(`hint_text`); core has no text of `cli.*`. `ssh_config.rs` stays in core (`DESKTOP-6`), with texts of `common.*`. The
shared crate builds without its default feature `tauri`, which `admin-cli:test:unit` checks; its commands are in
`commands.rs` and `window.rs`. `DA-46`: `core::plans` has the values of a plan (`PlanValues`, `Keeps`), when the excludes go
along and `ExcludesUnsupported`; an update reads the plan first, so the excludes are sent to every SAK instance that
answers them. A file of excludes is read in core with its limits (`excludes::read_file`), also for `--exclude-file`, and
a preset is added in core (`presets::add`), only what is missing. Left: the window counts the patterns itself while
the user types (`patternLines`). `DA-49`: the deployments are in sakadmin (`core/deployments/model`), `sak-cloud`
knows nothing of them. It gets the keys of the labels of a server that it keeps (`ManagedLabels`, no default); sakadmin
gives them in one place (`model::provider`), and `model/pinned.rs` has them written out: an existing deployment has no
changes, also with the full hashes of an older sakadmin. The tests against Hetzner did not run; the one of the
discovery is now in `model/e2e.rs`. `DA-30`: `PlanResponse` has `changes`, how many resources the apply
changes by their action (`PlanAction::changes`); the window shows this count and enables its buttons by it, so an old
DNS record alone can be deployed and a second server alone is nothing to deploy. A second server no longer changes the
instance status of the list either, it is still listed (glossary, "instance status"). `DA-36`: core
refuses to change or delete a backup plan of another computer (`api::own_host`, as for a run; `PlanError::OtherComputer`),
by the host of the plan on the SAK instance, which a save never changes; the command line and the window say it.
`DA-37`: a secret counts as kept only when it was read back (`secrets::write_checked`, shared by the session tokens, the
passwords of sakbackup and the `config.json` of sakadmin); what can not be kept is undone, and an entry that can not be
read is never overwritten. A password to remember is checked by restic and kept before restic starts its work, the one
of a new repository before it is created, apart from the kept one (`PasswordStore::create`, `BK-6`); what stops in
between is taken up by the next use. The window tells a keychain it can not read from one without a password, asks
before it creates a repository then, and says when the password of a deleted repository may still be there. A deploy of
sakadmin with a password of a mail server stops before it changes anything when its settings are not kept. The keychain
of linux was tried (`the_keychain_of_this_computer_keeps_a_secret`), the ones of macOS and windows were not. `DA-38`:
core tells the backup plan of a snapshot (`plan_id`) by its tag, without one by the rule of a restore
(`Snapshot::may_be_of`) and only when one plan can be it; the page looks it up by its id. Its button waits for the
plans now: pressed before, no snapshot had a name. Every new snapshot has the
tag `sak` too, so the expiry no longer groups by tags.

## What is good

- **One core for both faces.** sakadmin has a test that keeps tauri and clap out of its core; sakbackup's `back_up`,
  `restore` and `snapshots` serve the command line and the window unchanged. The command line of sakadmin plans and
  applies the same `Planned`, and its check numbers keep an old check from being applied after a newer one.
- **The update** is https only, with a list of hosts for the first address and for each redirect, the sha-256 and
  then the signature for the tag of the version, a newer version only, and nothing replaced when a step fails. The
  install kinds are handled cleanly: a package downloads nothing, an AppImage gets its own asset, the zip replaces the
  other binaries first and the running one last; each kind has a test.
- **The sign-in** follows its design: PKCE, a state that is not on the command line, the token moved off the URL, a
  second `/start` ends it, other users refused on linux and kept out by a secret of the start page elsewhere, no
  redirects followed, the token only to the api recorded at the sign-in. The keychain is reached through `spawn_blocking` and never logs the token.
- **Secrets:** `SECURITY-1` and `SECURITY-2` hold (the client key reaches only `ssh-add -` over stdin, nothing derived
  is stored). The run directory of sakadmin has a random name, 0700/0400, and is removed on drop, stop and signal.
  sakbackup hands the token and the password to restic only through its environment, with the competing
  `RESTIC_*_FILE`/`_COMMAND` removed, and its paths and excludes in 0600 files removed on drop.
- **Backups of sakadmin** are written to a `.partial` file, decrypted whole as a check, then renamed; a restore checks
  the whole file before the server changes anything.
- **The windows** have one static `innerHTML` and the CSP `default-src 'self'`; no text is written in the code;
  `command_tests!` ties each `invoke` to a registered command with its arguments, and the window fixtures are built
  from the real types and texts.
- **The release:** artifacts are signed where they are built and verified before the release against the trusted root
  the apps embed; the actions are pinned by SHA; the tools of the AppImage are pinned, also after the patch of their
  magic bytes; cargo runs with `--locked` everywhere.


## Should fix

### sakadmin

### sakbackup

#### `DA-39` "Restore where the files were" can not work on windows (read, checked)

The target defaults to `/` in the window (`gui/commands.rs:206`) and on the command line (`cli/mod.rs:60`); `restore`
refuses a target that is not absolute (`core/restore.rs:22`), and `/` is not absolute on windows. What restic wants
there was not verified.

Fix: the target an `Option<PathBuf>` in core, `None` for in place, the root of the platform decided there once.

#### `DA-40` restic's error is its last line, which is often a hint (suspected)

`error_of` (`core/restic.rs:217-223`) takes the last line of stderr. For a locked repository restic ends with "the
`unlock` command can be used to remove stale locks", which then reaches the user as the reason and invites unlocking
a live lock; since `DA-33` a second sakbackup is refused before restic runs, so the lock is one of another restic
client or a stale one.

Fix: the last line starting with `Fatal:` or `unable to`, else the last one; a `Locked` `RunError` with its own text;
a test with restic's output of a lock.

### Shared

#### `DA-42` An inherited `$APPIMAGE` makes the update overwrite another program (read, checked)

`Install::of` takes any absolute `$APPIMAGE` as the app's own AppImage (`sak-desktop-shared/src/update.rs:44-55`). The
variable is inherited: a zip binary started from a shell or an IDE that runs from an AppImage, or by the other app's
AppImage, sees that file. The update then downloads the AppImage asset and renames it over that other program
(`update.rs:441-443`), and the desktop entry starts it (`desktop.rs:31-37`).

Fix: an AppImage only when `current_exe()` lies below `$APPDIR`, the mount the runtime sets; a test with `$APPIMAGE` set
and the binary in `~/.local/bin`, expecting `Binary`.

#### `DA-44` A late 401 signs out the new session (suspected)

`api::call` signs out on any 401 (`api.rs:58-61`), whichever session is current, and cancels a sign-in in progress. A
request made with the old token whose 401 arrives after a new sign-in removes the new session and its keychain entry.

Fix: `request()` hands out the generation of the session; `call` signs out only when the 401 is of the current one and
never cancels a sign-in.

## Could fix

### Architecture

#### `DA-47` The windows get errors in several shapes (read)

sakbackup: `ApiError`, `RunError` (with `Api` nested) and plain `String` (`pick_paths`, `read_excludes`, `restart`,
`run_checks`), handled by `message()`, `runFailure` and `String(failure)`; a new `RunError` kind has no check on the JS
side, and an `expire_failed` that is a sign-out drops the "backup done" text (`run.js:173-176`). sakadmin:
`SakadminError` serializes to its message only (`error.rs:56-60`), and commands mix it with `String`; the window can not
tell cancelled, changed since the check, `NotOwned` or `RecreateRefused` apart, so it can not offer "check again".

Fix: one error type per window with a code (`{message, code}` for sakadmin), and a test that lists the kinds against
the JS that renders them, as `command_tests!` does for the invokes.

#### `DA-50` Half of the shared crate is sakbackup's only (read)

`session`, `window`, `api`, `secrets`, `instances` and the session part of `cli` are used by sakbackup only; sakadmin
compiles keyring with zbus for nothing, and its page gets `login.js` and all `ui.login.*` texts (its command tests list
`login.js` as unused, `sak-admin-cli/src-tauri/src/gui/mod.rs:95`).

Fix: a feature `sign-in` that sakbackup enables, and `DESKTOP-5`/the README saying so.

### Size and duplication

#### `DA-52` Small things written twice (read)

- sakadmin: "the first Hetzner token or `no_provider`" three times (`manager.rs:359-364`, `:457-462`, `:985-995`); the
  default location `nbg1` three times (`cli/args.rs:407`, `gui/deployments.rs:208-218`, `input.rs:175`, the command line
  rejects a bad `SAK_LOCATION`, the window takes nbg1); the default sender twice (`create.js:40`, `input.rs:99`);
  `backup_key` and `local_settings_key` line for line (`keys.rs:191-212`).
- sakbackup: the percent of the same progress is floored by the tray (`tray.rs:88`) and rounded by the window and the
  command line (`run.js:137`, `cli/mod.rs:749`), so the tray says 99% where the row says 100%; the whole percent belongs
  in `RunEvent::Progress`.

### Smaller defects

#### `DA-53` sakadmin: blocking work where it holds others up (suspected)

`cancel_apply`, `quit_working` and `restart` are synchronous commands and run `docker rm --force` on the main thread
(`stop_runs` in `provision.rs`, `gui/deployments.rs`, `gui/update.rs`); argon2 with 256 MiB runs in async commands, and the password view
starts a new check after each pause of typing, so checks can overlap with 256 MiB each.

Fix: async commands or `spawn_blocking`; one derivation of the same key at a time.

#### `DA-54` sakadmin: running the checks again fails on a known token (suspected)

`gui/checks.rs:42-44` adds the token of `HCLOUD_TOKEN` with `?`, and `ProviderTokens::add` refuses a duplicate: a reload
of the page ends on the splash screen with "duplicate", and only quit is left.

Fix: a duplicate is no error there.

#### `DA-55` sakadmin: secrets left in memory (read; small)

`encode_private_key` (`keys.rs:263-299`) leaves the private key in unwiped buffers, `expand` returns plain arrays, the
secrets of `backup_key` and `local_settings_key` are plain strings, and the password of a `DeploymentRequest` is a
plain `String`. `let _ = delete_settings` hides a failure after a destroy with its data (`manager.rs:740`).

Fix: `Zeroizing` buffers and one `age_identity(name, password, purpose)`; the failure of `delete_settings` reported.

#### `DA-56` sakbackup: smaller things (read; C7 suspected)

- the ids of plans are `u32` in the commands (`gui/commands.rs`: `update_plan`, `delete_plan`, `run_backup`,
  `restore_backup`), `u64` everywhere else
- a sign-out during a run is allowed (`app.js`, the entry of the menu); after a sign-in at another instance, `runningPlan()` can mark a
  plan with the same id there as running
- the progress lines of the command line take `COLUMNS`, which shells seldom export, so on a narrow terminal they wrap
  and the rewrite breaks (`cli/mod.rs:703-710`); the width belongs from the terminal (`TIOCGWINSZ`)
- a Ctrl-C of `sakbackup run` and the tray's Quit leave the private file of the paths in `/tmp` (no handler; `exit`
  right after `cancel`)
- `has_tray()` makes a synchronous D-Bus call with a timeout of 500 ms in a window event (`tray.rs:208-234`)
- the check of restic reports its version but asks for no minimum, although `--files-from-verbatim` and the exit code
  3 need 0.17 (`core/checks.rs`)
- the command line has no command to forget a kept password; the window has

#### `DA-57` Shared: smaller things (read)

- the staged file of an update has a fixed name (`target.with_extension("update")`) and is written with
  `std::fs::write`, which follows a symlink; a window install and a command line update at the same time write the same
  file (`update.rs:672-689`). Fix: `create_new` with a random suffix, mode 0755 at creation.
- `request()` would send the token to any absolute URL given as a path (`session.rs:472-480`); no caller does today,
  but it is public. Fix: refuse a path that is not relative.
- the `Exec` of the desktop entry does not escape `%` as `%%` (`desktop.rs:73-81`), so a path with `%` breaks the
  launcher.
- dead public api: `SessionManager::with_timeout`, `update::is_release` (tests only), `update::check` and `install`
  (`pub`, used in their file only).

### Tests and plumbing

#### `DA-58` A missing text or a stale copy of the shared UI shows only at runtime (read)

`text(key)` falls back to the key (`ui/views.js:19`); no test checks the keys of `text('…')` and `data-text` against
`ui_texts()`. `ui/shared/` is a copy that `tauri::generate_context!` embeds as it is; a `cargo build` or `cargo test`
without mise takes an old copy without a word.

Fix: `text_tests!` next to `command_tests!`; each app's `build.rs` compares or copies `sak-desktop-shared/ui` and
reruns when it changes.

#### `DA-59` The tests run on linux only, and some never in CI (read)

`test-unit` is the only job that runs the tests of the desktop crates; the `cfg(windows)` and `cfg(macos)` paths
(`App::binaries` with `-cli.exe`, `write_beside` of the other exe, `config_dir`, `platform()`) never run. Neither
`backup:test:window` nor clippy nor fmt run in CI.

Fix: the shared crate's tests in the macOS and windows legs of `desktop-apps`, which build there anyway;
`backup:test:window` in CI; clippy with `-D warnings` in `admin-cli:test:unit`.

#### `DA-60` Gaps of the tests (read)

- sakadmin: the apply has no unit test (`apply_prepared`, `apply_resources`, `destroy`, `after_provisioning`, the order
  of `keep_settings`, `delete_settings`); `maintenance::perform` beyond its lines; `gui/checks.rs`, `providers.rs`,
  `update.rs`. End to end never: maintenance (update, restart, reboot), `ssh`, `ssh-config`, a destroy that keeps the
  data followed by a create of the same name, a cancel. The window: one happy path on fixtures and `SakadminPlanTest`
  (the question before a plan that deletes or replaces, the one before a close during work); no destroy, config
  deploy, maintenance, cancel or error.
- sakbackup: a restore or delete next to a backup (`DA-33` has a test of the lock only), the tray after a restore
  (`DA-34`), restic's output of a
  lock (`DA-40`); in the window: restore, the snapshots page and its delete, the texts of
  `runFailure`, a plan of another computer read only.
- shared: a late 401 (`DA-44`), an inherited `$APPIMAGE` (`DA-42`),
  a parallel install (`DA-57`).

#### `DA-61` Fragile spots of the release (read; the first suspected)

- the guard against unpinned tools of the AppImage reads tauri's log for `Downloading https://` (`desktop:build`); a
  change of wording or colour lets a download through. Fix: check the three pinned files again after the build and
  fail on any other file in tauri's cache.
- a tag that is not a plain `x.y.z` (`v1.2.0-rc.1`) still builds, with packages of version 0.1.0 under names that say
  otherwise, and `gh release create` marks nothing as a pre-release, so the update serves it. Fix: on a tag,
  `desktop:build` fails unless the version is plain semver, or the full semver goes to tauri and the release is
  `--prerelease`.
- the linux leg of `desktop-apps` runs on ubuntu-24.04 while the others are on 26.04; presumably the glibc floor of the
  packages, which the workflow does not say, so an update of the runner silently raises the oldest distribution.
- an updated AppImage keeps its file name with the old version; it works, the docs could suggest a name without one.
- `targets: "all"` in `tauri.conf.json` still configures dmg, msi and nsis, which no task builds (from `DA-23`).

#### `DA-62` sakbackup: a race in the test of a cancelled run (suspected)

`a_cancelled_run_leaves_a_repository_that_the_next_run_and_a_check_take` (`core/run.rs:775`) failed once under the load
of the whole suite: `restic check` found a lock 3 s old after the next backup. It passed alone three times and in the
suite again. It failed the same way once more under load after `DA-32`, and passed on the next run. Not traced: the lock
names the process of the second backup, which had ended. Once more on 2026-11-30 in the whole suite, next to other
builds; then it passed 16 times alone and 4 times in the suite, half of each before and after `DA-37`. And once more
in the whole suite that day: the lock was 3 s old again.

#### `DA-63` A sign-out does not say that its token may still be in the keychain (read)

`SessionManager::forget` only prints a failed removal to the standard error (`session.rs`), so a sign-out looks done
while the token, valid for up to 30 days, can still be there. The removal itself is checked since `DA-37`. A sign-in
whose token can not be kept has the same gap: when the keychain also refuses to remove the token of the sign-in before,
the next start can take that one up.

Fix: `forget` answers a `Result`; the window says it after a sign-out, with a button that tries again, and after such a
sign-in.

## Earlier findings still open

### `DA-19` The command lines differ where they need not (read)

- no password and no terminal: sakadmin ends with 2 (`cli/secrets.rs:41-42`), sakbackup with 1
- `EXIT_UPDATE_AVAILABLE = 7` twice (`sak-admin-cli/src-tauri/src/core/error.rs:26`,
  `sak-backup/src-tauri/src/cli/mod.rs:74`): next to `update::run` in the shared crate
- sakadmin prints each line with the time and a level and lists its exit codes in `--help`; sakbackup prints plain
  lines and has its exit codes in a comment of the code
- the help of `sakadmin update` says "after checking its sha-256", the one of sakbackup also names the signature
- `sakbackup` answers the update before `command()` and has an `unreachable!` arm for it there; sakadmin has the shape
  without one

Unchanged in the second pass.

### `DA-21` What is still of sakadmin in the shared update (read)

- the trusted root is `sak-admin-cli/src-tauri/trusted_root.json`, read by the test of the update and by `mise.toml`
  (now three places: `desktop:sign`, `admin-cli:release` and another); move it to `sak-desktop-shared/`
- the names of the tests (`an_up_to_date_sakadmin_downloads_nothing`,
  `the_trusted_root_of_the_repository_is_the_one_sakadmin_embeds`), and the new test of the AppImage uses
  `sakadmin.AppImage`
- the comment that names `mise run admin-cli:release`

Wider in the second pass.

### `DA-22` Random bytes and hex made outside of `encoding.rs` (read)

`sak-desktop-shared/src/session.rs:601-605` (`random_base64`, which reports a failure as "could not listen"),
`sak-backup/src-tauri/src/core/restic.rs:339-342` (`private_file`, now for the paths and the excludes). `getrandom`
and `hmac` in `sak-admin-cli/src-tauri/Cargo.toml` have no use in its sources. Unchanged in the second pass.

### `DA-23` Names and docs that say sakadmin and mean both (read)

Fixed since: the README of sakbackup no longer says "a window for now"; `docs:data` writes the checksums of
sakbackup too; the installers of linux that `tauri.conf.json` configures are built. Still open:

- `admin-cli:release` publishes both apps, `admin-cli:test:unit` runs all four crates and `admin-cli:test:integration`
  the two apps, `admin-cli:install` installs the tauri command line of both
- `sak-backup/README.md:14-15` says the lists "are empty for now"
- `components/BACKUP.md`: "Nothing goes to a third party." An update asks github.com when the user asks; BACKUP.md has
  no rule for the update, `SAKADMIN-8` names sakadmin only
- `ACCEPTED-RISKS.md`: the trusted root "is built into sakadmin"

## Not reviewed

`sak-admin-cli/cloud` beyond what the core of sakadmin uses; the german texts; the windows in a running app
(only in chromium on fixtures); whether a ruleset of the repository names the jobs of `desktop-apps`; the size of the
caches of the workflow; whether tauri's `restart()` starts an AppImage again through `$APPIMAGE`; whether the name of
the deb's desktop file matters for the icon of the taskbar on wayland.
