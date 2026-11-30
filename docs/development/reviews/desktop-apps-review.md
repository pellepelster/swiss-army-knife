---
title: "Review: the desktop apps sakadmin and sakbackup"
linkTitle: "Desktop apps"
description: "The review of the two desktop apps (sakadmin, sakbackup), sak-cloud, what they share (sak-desktop-shared), their build and their release: what is open, and what was not tried."
weight: 12
---

# Review: the desktop apps sakadmin and sakbackup

**Created:** 2026-11-30, at commit `996e175d`. It replaces the review of 2026-11-23: every finding is new, the ones
of before are in the history of git.

Scope: sakadmin (`sak-admin-cli/src-tauri`, `sak-admin-cli/ui`), `sak-cloud` (`sak-admin-cli/cloud`), sakbackup
(`sak-backup/src-tauri`, `sak-backup/ui`), what both share (`sak-desktop-shared`), and what is around them: the
tasks of `mise.toml`, the workflow `swiss-army-knife.yml`, the cargo files and the docs. The questions: the
architecture; what is wrong; which edge case is not handled; what is there twice or can be simpler; which module or
function is too large; which test is missing.

How sure a finding is: **read** (traced in the code, not run), **suspected** (depends on how a library, restic, the
webview, the api of Hetzner or a runner behaves). The decisive lines of the findings `DA-66` to `DA-92` were read a
second time; the others were read once.

## Should fix

### sakadmin

#### `DA-66` A multi user deployment without an admin cannot be deployed while its backend is down (read)

The admin address is optional for multi user. `completed_from` (`core/deployments/detect.rs`) and `incomplete`
(`queries.rs`) still count a missing one as lacking. When the backend does not answer, the settings come from this
machine with `unread` set, and the deploy fails with `settings_unread`, although nothing is missing. This is the
deploy that repairs the deployment.

Fix: remove `admin_email.is_none()` from both. A test with local settings, `unread` and no admin.

#### `DA-67` A deploy that cannot read the acme ca takes production (read)

`users_and_acme_ca` (`prepare.rs`) has `deployment.acme_ca.unwrap_or_default()`, and `completed_from` does not look
at the acme ca. With a backend that does not answer and no settings on this machine, a deployment with staging
certificates is deployed with production.

Fix: for a deploy, an unknown acme ca with `unread` is lacking; only a create takes the default.

#### `DA-68` A deploy that stops after the provisioning never sets the version label (read)

`apply_prepared` (`apply.rs`) removes the stale dns records, then calls `after_provisioning` only when the roles ran.
When it fails or is cancelled in between, the next deploy finds the roles unchanged: the server keeps the version
label of before and nobody waits for the api, until a forced deploy.

Fix: set the label after `apply_resources`, or on each deploy when it is not the version of sakadmin.

#### `DA-69` A destroy with its data of a name that is not in the project deletes the local settings (read)

`location_of` (`prepare.rs`) accepts a destroy of a name it does not find, and checks the password only when records
with a hash are left. `apply_prepared` then deletes `~/.sak/<name>/config.json`. With the token of another project,
any password deletes the settings of a deployment that lives. They are the only copy of the password of the mail
server when the backend is down.

Fix: delete them only when the password opens them, or when something of the deployment was found.

#### `DA-70` The config form opens before the settings are loaded (read)

`loadConfig` (`ui/deployment.js`) sets `settings = null` and disables only check, deploy and force. A click on
"config…" in the up to 30 s that `deployment_settings` takes opens the form without a configuration, with user mode
single. Its plan can turn a multi user deployment into a single user one.

Fix: the button is disabled until the settings are there (`UX-8`).

#### `DA-71` `maintenance --json` prints log lines to the standard output (read)

`execute` (`cli/mod.rs`) runs the checks first, and `log` (`cli/log.rs`) prints each of their lines to the standard
output. `sakadmin maintenance status <name> --json | jq` fails (`SAKADMIN-19`).

Fix: the log goes to the standard error, or the checks say nothing with `--json`. A test of what `--json` prints.

#### `DA-72` A line that is not UTF-8 ends the reading of a pipe (read; how often, suspected)

`run_streaming` (`core/ssh.rs`), `pump_output` (`core/provision.rs`) and `run_restic_now` of sakbackup
(`core/run.rs`) read with `.lines().map_while(Result::ok)`. The first line that is not UTF-8 ends the loop, the pipe
fills, and the program on the other side blocks: a provisioning or an update until its limit of 45 minutes, a backup,
a restore and the read of the role markers for ever. sakbackup ends restic with an error that says nothing of it.

Fix: `read_until(b'\n')` and `from_utf8_lossy` in one function for all three.

#### `DA-73` Running the checks again fails on a token that is known (read; that the page does it, suspected)

`gui/checks.rs` adds each token it finds, and `ProviderTokens::add` refuses one it has. A second `run_checks` in the
same process ends the splash screen with that error. Nothing tests `gui/checks.rs`.

Fix: a duplicate is no error there.

#### `DA-74` What a killed sakadmin leaves (read)

- A backup that Ctrl-C or a signal stops leaves `<name>-<time>.age.sak.partial` (`core/backup.rs`): the process ends
  in the signal handler, the cleanup does not run, and no later backup has this name. It can be gigabytes.
- The container of an ssh session, `sakadmin-ssh-<pid>-…`, runs `ssh-agent -D` with the private client key
  (`core/ssh.rs`). After a kill or a crash it runs for ever: `remove_left_behind` removes only directories.
- A backup, a restore and the read of the role markers have no time limit, the maintenance has one (`limited`).

Fix: remove old partial files and the containers of dead processes at the start; the limit for all.

#### `DA-75` The ssh of the provisioning does not notice a connection that is gone (read; how long, suspected)

`core/ssh.rs` sets `ServerAliveInterval` and `ServerAliveCountMax`, the configuration that `core/provision.rs`
writes for ansible has only `ConnectTimeout`. A connection that drops holds the run for up to 45 minutes.
`ProvisionRun` copies the four fields of `SshTarget`, and `known_hosts` is there twice.

Fix: `ProvisionRun` has an `SshTarget`, and one function gives the options of ssh to both.

#### `DA-76` An update whose reboot fails loses what the update did (read)

`perform` (`core/maintenance.rs`) ends with the error of `reboot_and_wait` or `restart`. The packages are updated,
but the answer of the update is gone: `--json` prints nothing, and no line says what changed.

Fix: the answer keeps the update, with why the step after it failed.

### sak-cloud

#### `DA-77` A server that is off is up to date and is not started (read)

`diff` of the server (`hetzner/server/provisioner.rs`) does not read the status, only `apply` starts a server that
is off, and the registry does not call `apply` for a resource that is up to date. A server stopped in the console, or
left off by a failed assign of an address (`DA-78`), plans as up to date, and the roles then fail at ssh.

Fix: the diff has the power as a change.

#### `DA-78` A new address turns the power off at once (read)

`assign` of the server calls `power_off`, which `api/servers.rs` describes as "at once"; `shutdown` is there and not
used. A normal deploy with a changed primary ip cuts the power of a server with its data volume mounted and its
database running.

Fix: `shutdown`, wait until the server is off, `power_off` only after a limit.

#### `DA-79` The firewall is taken from the server before the new one is applied (read; the new server, suspected)

`update` of the firewall (`hetzner/firewall/provisioner.rs`) removes the selectors, then applies the new one. An
error between the two leaves the server without a firewall until the next deploy that ends. A new server is created
with `firewalls: vec![]` and gets its firewall by the label selector: its ports may be open while it starts first.

Fix: apply first, then remove. For the new server a decision: the firewall in the create of the server.

#### `DA-80` A larger data volume stops each deploy, a detached one recreates the server (read)

- A declared size above the one of the volume is a recreate (`hetzner/volume/provisioner.rs`), which the registry
  refuses for the data volume. Hetzner grows a volume in place, the client has no `resize`.
- A volume that is not attached, or another server type, is a recreate of the server. `VolumesApi::attach` and
  `ServersApi::change_type` are there, and no provisioner calls them.
- Only the server ignores a location this version does not know. A volume or an address in one plans a recreate,
  which is refused. Seven enums of the answers have no `#[serde(other)]`: a new value fails the whole lookup.

Fix: `resize` and `attach` as changes; one comparison of the location for all; `#[serde(other)]`.

#### `DA-81` A recreate deletes first (read)

`apply_plan` (`api/registry.rs`) destroys, then applies. When the create fails, for example because the server type
is sold out (`ResourceUnavailable`), the deployment has no server until it works again. The volume and the addresses
stay.

Fix: a check before the destroy, for example that the type is available at the location.

#### `DA-82` The create of a server waits for one action only (suspected)

`ServerCreated` has `action`, not the `next_actions` of the answer (the start, the attach of the volume). When the
attach fails or still runs, the apply is done and the roles run on a server without its data volume.

Fix: read `next_actions` and wait for them.

### sakbackup

#### `DA-83` A lock that a dead sakbackup left is never removed (read; restic, suspected)

`unlock` runs only after a cancel of sakbackup itself (`core/run.rs`). The window has no handler for the end of the
session or of the program (`gui/mod.rs`): after a sign-out of the desktop, a shutdown, a kill or a power cut, restic
leaves its lock. Each expiry and each delete of a snapshot then ends with `Locked`, and a timer fails each run. The
text says to run `restic unlock`, for which the user has no token.

Fix: on `Locked`, one `unlock` (it removes only locks that are not in use) and one more try; stop the run when the
window is asked to end.

#### `DA-84` On windows each restic may open a console window (suspected)

`sakbackup.exe` has no console. `Restic::command` (`core/restic.rs`) and `checks::version` set no
`CREATE_NO_WINDOW`; sakadmin does for its containers (`core/container/mod.rs`), but `core/ssh.rs` starts two commands
without it. A backup would keep a console open, and closing it stops restic with its lock.

Fix: one function of the shared crate that makes a command without a window, used by both apps. Try it on windows.

#### `DA-85` A restore in parts forgets its first parts when a later one fails (read)

`restore_newest` (`core/restore.rs`) runs one restic for each folder and ends at the first error with `?`. The
files of the parts before are written, but the user reads only "failed", without the files that were skipped.

Fix: an error that says that files were restored, with the skipped ones.

#### `DA-86` A cancel that comes after restic ended makes a backup that is done a cancelled one (read)

`backup` (`core/run.rs`) answers `Cancelled` when the run is cancelled, also when restic ended with a snapshot. The
expiry does not run, and the command line ends with 130 after it said "Backed up".

Fix: `Cancelled` only when restic did not end with a snapshot.

#### `DA-87` What changes a run of restic without a word (read; the variables, suspected)

- `Restic::command` removes three `RESTIC_*` variables. A `RESTIC_HOST` of the user filters the snapshots: the
  expiry removes nothing and a restore finds none, without an error.
- A path that is not UTF-8 is kept with a replacement character (`to_string_lossy` in `cli/mod.rs` and
  `gui/commands.rs`), so each run skips it. A path with a line break is two paths for `--files-from-verbatim`.
- `sakbackup restore <plan> --target <relative>` ends with `It failed: <path>` and 1: the command line does not
  make the target absolute, as `plan create` does.
- `error_of` takes the last line when no line starts with `Fatal: `: a stack trace of restic 0.16.4 shows as
  "It failed: runtime/asm_amd64.s:1695".

Fix: remove each `RESTIC_*` but a list; refuse such a path when the plan is made; an absolute target; the line of
`panic:` for a stack trace.

#### `DA-88` The window does not follow a run everywhere (read)

- `ui/snapshots.js` and `ui/repositories.js` set what a run disables when a row is built, and do not listen to
  `onRunsChanged` as `ui/plans.js` does: Delete stays disabled after the run ended.
- `isRunning` does not know the delete of a snapshot, and `delete_repository` does not ask `Runs`: a repository can
  be deleted while `forget --prune` runs on it.
- Each status line of restic goes to the page, up to 60 a second; the command line shows one a second.
- One `<li>` for each skipped file, with a layout each time. A restore spreads all of them into one call, which can
  throw above about 65,000, so a restore that worked in part shows as failed. core keeps each line of the errors.
- `ui/excludes-dialog.js` hides Cancel (`UX-8`); the keep fields are checked while they are typed (`UX-6`); the
  error of a row action goes to the status of the page (`UX-15`).

Fix: rows that listen to the runs; `delete_repository` refuses while one runs; one progress a second in core; a
limit of the skipped files with "and n more".

### Shared

#### `DA-89` No call of the Secret Service has a limit (read; the keychains, suspected)

`secrets/linux.rs` connects, unlocks and waits for the prompt without a limit, and zbus has none. With a locked
keychain and no prompt (ssh, a timer), `restore_session` does not return and no view shows; a sign-in hangs after
the browser said "signed in"; a command of `sakbackup` hangs. A change that hangs holds `changing`, so each later
one waits too.

Fix: a limit around each operation, with "the keychain did not answer".

#### `DA-90` A sign-out can leave its token, and says nothing (read)

- `forget` and `forget_token` (`session.rs`) print a failed removal to the standard error only, which
  `sakbackup.exe` does not have. The token is valid for up to 30 days.
- `logout` forgets the token of the session in memory only. One kept for an instance that did not answer at the
  start cannot be signed out.
- A cancelled sign-in calls `forget(&address)`: it removes the token of a second sign-in at the same address that
  ended meanwhile.
- The entry of the session has no lock among the processes, the passwords have one.
- On linux the entries that v0.1.78 wrote (with `username`) are not found, by decision. A sign-out and
  `forget-password` cannot remove them either: the user deletes them.

Fix: `forget` answers a `Result` that the window shows, with a button that tries again; `forget_token` for the
cancelled sign-in; `with_locks` for the sessions.

#### `DA-91` The update on its edges (read; windows, suspected)

- `admin-cli:release` creates the release, then uploads its files. Until the upload ends, `releases/latest` is a
  release without files, and each check for an update fails.
- The download has 300 s for all of it and is in memory twice. Below about 2.4 Mbit/s the AppImage (89 MB) never
  arrives.
- On windows two programs are replaced one after the other. A program that runs cannot be written over, and when
  the second one fails, the first one is new and nothing puts it back. No test runs this on windows.

Fix: a draft until all files are there; a limit for each read, written to the file; on windows both files staged
first, the old one moved away and put back on a failure.

#### `DA-92` A request of a connection that is gone counts as another user (read; how often, suspected)

`peer_user` (`loopback.rs`) answers `Other` when it does not find the socket. A request the browser dropped then
makes a plain time-out of the sign-in say that another user's program asked.

Fix: "not found" is not "another user".

## Could fix

### Architecture

#### `DA-93` `apply` of a provisioner decides again what the diff decided (read)

The registry chooses create, update or recreate by the diff. `apply` looks the resource up again and compares again:
the rules and selectors of the firewall, the protection, the ttl, the values and labels of a record are compared in
two places. They can differ (`DA-77`), and each new attribute has two places. A direct `apply` of a server writes the
new hash labels on the old server.

Fix: one `changes(resource, runtime)` for each kind, which the diff shows and the apply does.

#### `DA-94` Labels are checked nowhere, and a long one is a diff for ever (read)

`add_all` (`hetzner/labels.rs`) cuts a value of 64 to 124 characters into `key_0` and `key_1`, the diff of the
server compares the labels as declared. Nothing checks the characters or the 63 of a key and a value before the
first request: a label Hetzner refuses fails in the middle of an apply. The hashes are 60 characters now.

Fix: `Registry::add` refuses such a label; the cutting goes.

#### `DA-95` Half of the shared crate is for sakbackup only (read)

Only sakbackup uses `session`, `loopback`, `window`, `api`, `instances`, the keychain and `cli::session`. sakadmin
uses `write_checked` and `is_command_line`, but compiles all of it, on linux with secret-service and zbus. Its page
gets `login.js` and all `ui.login.*` texts.

Fix: a feature `sign-in` that sakbackup enables, with the packages of the keychain behind it.

#### `DA-96` Modules of sakadmin that know too much (read)

- `core/provision.rs` has the registry of all runs, the signals and the cleanup (about 350 lines). The ssh sessions,
  the maintenance and the window use them as `provision::…`.
- `core/deployments` and `core/ansible_roles`, `core/provision` use each other. Each file of `deployments` has
  `use super::*`, so its nine files are one namespace.
- `core/deployments/window_fixtures.rs` (521 lines) makes the answers of the window, in core. `left_out` of
  `model/state.rs` has english texts that the plan has as a text key.
- Each project command runs all checks: `list`, `config show` and `ssh-config` pull two images and create a key at
  Hetzner, and fail without docker. This is documented, so it needs a decision.
- The lists of the window have no row menu, and a token cannot be removed (`UX-12`); a cancel of the config form
  goes to the list and forgets the password.

Fix: `core/runs.rs`; the events and `Smtp` in a module both sides import; the fixtures next to the gui.

### Duplication and simplification

#### `DA-97` sakadmin (read)

- Dead: `apply_prepared` takes an `Option` that is always `Some`; `Prepared::registry` marks each resource of a
  destroy as recreatable, which only a test reads.
- A plan reads all zones and their records two to three times: `discover`, then `prepare` with `list_all`.
- `discover` has the same loop for the server, the key and the firewall, and takes the first one with the label,
  not the one named `sak-<name>` as for the volume and the addresses.
- "The runtime or `no_runtime`" five times; a new private file three times and a private directory three times
  (`provision.rs`, `local.rs`, `ssh_config.rs`); the key into an agent twice.
- The command line and the window each complete, prepare, plan and apply a deploy in their own way.
- `row()` (`ui/run.js`) and `resource()` (`ui/deployments.js`) build the same element; the object of the mail
  server twice in `ui/create.js`.
- The password and the token of the command line and the text of `backend.env` are a `String` that is not wiped;
  the window wipes them.
- Two imports that are not used: `core::backup` in `cli/mod.rs`, `CheckItem` in `core/checks/mod.rs`.

#### `DA-98` sak-cloud (read)

`update_labels` is the same in five kinds; unprotect and wait in three; `CreateAnswer` four times. `api/zones.rs`
(348 lines) builds list, get, update, delete and wait again, because a zone has a name and no id. All seven
provisioners keep `ManagedLabels`, only the server writes them. `shutdown`, `reboot`, `attach` and `change_type` of
the client are not used.

Fix: defaults in `HetznerKind`; `ResourceApi` with the type of the id.

#### `DA-99` sakbackup (read)

- Lock, check, `name_entry`, `choose` and `run_with` are in `run.rs`, `restore.rs` and `snapshots.rs`, each in
  another order.
- The texts of `RunError` are in `cli/messages.rs` and in `gui/errors.rs`, for the same keys.
- `ui/run.js` handles a sign-out in `expireFailed`, which core cannot send, and a window test keeps it.
- `run` and `restore` of `ui/run.js` share their start and their end.

#### `DA-100` Shared, and names that say sakadmin (read)

- `take_up` and `who_am_i` send the same request; the session manager is built in `window.rs` and in `cli.rs`;
  `cli::config_dir` writes the path of tauri again, and no test compares the two.
- Each sign-in forgets the tokens of up to 19 other addresses, each with two connections to the keychain; only the
  one used last can have one.
- `sak-admin-cli/src-tauri/trusted_root.json` is the copy of the trusted root for cosign; the apps have the one of
  `sigstore-verify`. A comment of `mise.toml` and the name of a test of `update.rs` say that the apps embed the file.
- `admin-cli:release`, `admin-cli:test:unit`, `admin-cli:test:integration` and `admin-cli:install` are for both
  apps.

### Size

#### `DA-101` Modules and functions that are too large (read)

Lines without the tests of the file:

| Where | Lines | Cut |
|---|---|---|
| `sak-backup` `cli/mod.rs::instance` | 281 | one function for each command |
| `sak-admin-cli` `cli/deploy.rs::plan_and_apply` | 118 | the plan, a line for each event, the end |
| `sak-cloud` `server/provisioner.rs::diff`, `apply` | 102, 96 | one function for each block; `create` |
| `sak-backup` `core/run.rs::run_restic_now`, `back_up` | 97, 93 | the start, the reader, the verdict; the create |
| `sak-desktop-shared` `session.rs::login_with` | 94 | listen, wait, exchange, keep |
| `sak-admin-cli` `model/discover.rs::discover`, `prepare.rs::prepare` | 94, 91 | `DA-97`; read, resolve, derive |
| `sak-backup` `ui/run.js::run` | 83 | with `restore`; the run of another user as a module |
| `sak-admin-cli` `core/provision.rs` | 1257 | `DA-96` |
| `sak-admin-cli` `core/deployments/tests.rs` | 1622 | one file for each module |
| `sak-backup` `tests/cli.rs` | 1353 | by command |
| `sak-cloud` `api/registry.rs`, `hetzner/api/tests.rs` | 1278, 957 | the tests in files of their own, by subject |
| `sak-desktop-shared` `session.rs`, `update.rs` | 1337, 1126 | half of each is tests: `session/tests.rs` |
| `sak-admin-cli` `ui/create.js` | 538 | the mail server, the root domain, the prefill |

`maintenance::perform` (67) repeats `limited` in four arms, and `reboot_and_wait` has nine arguments.

### Tests and release

#### `DA-102` What no test runs (read)

- sakadmin, the apply: nothing calls `apply`, `apply_resources`, `destroy`, `after_provisioning`, `keep_settings` or
  `remove_records`, so no test has their order. `location_of`, `check_records_in_the_way` and `laid_out` have none.
- sakadmin: `maintenance::perform`, `restart`, `reboot_and_wait`; `gui/checks.rs`, `gui/providers.rs`,
  `gui/update.rs`; `backup` and `restore` with their partial file; `run_streaming` without a real docker; what
  `--json` prints; `plan_and_apply`. End to end: no maintenance, `ssh` or `ssh-config`, no cancel.
- sak-cloud: no test with a mock of any `destroy`; of the `apply` of the firewall, the ssh key, the zone and the
  record; of the create of a server; of `api/zones.rs`. Only the tests with Hetzner cover them.
- sakbackup, the window: no `restore_backup`, `delete_snapshot`, `cancel_backup`, `create_plan`,
  `create_repository`. The tray: only its pure helpers. The command line: no typed password, no Ctrl-C on windows.
- sakbackup: each test with a release of restic has a local folder. What a release says over the REST backend has
  only a script that plays restic.
- Shared: the keychain of macOS and windows is compiled, never run; no test replaces a real program or AppImage.
- A text that is missing shows as its key (`ui/views.js`), and no test compares the keys of `text('…')` and
  `data-text` with the texts. `ui/shared/` is a copy: `cargo build` without mise takes an old one without a word.

#### `DA-103` What the workflow does not run (read)

Only the tests with the releases of restic run on macOS and windows. The window tests, the integration tests of the
apps, `desktop:test:keychain`, clippy and `cargo fmt --check` run in no job. A download of a tool that fails once
fails the job: the install of cosign and a tool of the AppImage failed on 2026-11-30 and passed when run again.

Fix: the tests of the shared crate in the macOS and windows jobs; the window, integration and keychain tests in a
job; clippy with `-D warnings`; `curl --retry` in `desktop:build`.

#### `DA-104` The linux apps need a glibc that their packages do not name (read)

Both apps of v0.1.78 need the glibc 2.39. Ubuntu 22.04 has 2.35 and Debian 12 has 2.36, both still supported: the
deb can be installed there, and the app does not start. The documentation says "for Debian and Ubuntu" and "Fedora
and openSUSE". `desktop:build` fails in the workflow when a program needs a newer one.

Fix: the deb depends on `libc6 (>= 2.39)`, the rpm on the same, and the documentation names the oldest releases. Or
build on an older system.

#### `DA-105` Docs that are not true any more (read)

- `sak-backup/README.md`: the plans, repositories and snapshots "are empty for now".
- `components/BACKUP.md`: "Nothing goes to a third party", but an update asks GitHub; it has no rule for the update.
- `ACCEPTED-RISKS.md`: the trusted root "is built into sakadmin".
- `docs/installation.md`: "It updates itself", and below "updates only when you ask".
- `sak-desktop-shared/README.md` lists its modules without `api`, `cli` and `exit`.
- Comments name `SEC-24`, which no document has.

## Not tried

- **An existing deployment:** the tests with Hetzner passed for v0.1.78, but they create their deployments. Before
  the next deploy, the plan of an existing deployment with the same version and settings must show no changes.
- **Since v0.1.78:** the tests with Hetzner did not run with the one lockfile and the changes of the labels.
- **Windows and macOS:** Ctrl-C on the command line of sakbackup on windows; the keychain; the update of two
  programs on windows (`DA-91`); a console window (`DA-84`); that another user cannot read the arguments of a
  process, which the sign-in needs there (`START_SECRET`).
- **The real apps:** quit, restart and the tray; a D-Bus, docker or podman that does not answer; an AppImage, also
  its restart through `$APPIMAGE`.
- **restic:** a kill or a power cut (`DA-83`); the file of the excludes; the REST backend with each release.

## Not reviewed

The bodies of most tests (their names only); `ui/style.css` of both apps; `sak-backup` `core/presets.rs`; the
live tests and the example of sak-cloud; the german texts; the ansible roles; the jobs of the workflow that are not
of the desktop apps; whether a ruleset of the repository names the jobs of `desktop-apps`.
