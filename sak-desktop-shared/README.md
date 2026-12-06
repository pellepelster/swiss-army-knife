# sak-desktop-shared

What the desktop apps of SAK (sakadmin, sakbackup) share: the sign-in through the browser, its window, the update
from the GitHub release, the texts and the desktop entry of linux. The architecture is in
[SYSTEM.md](../docs/development/architecture/SYSTEM.md#desktop-apps) (`DESKTOP-5`).

## Its modules

- `session`: the sign-in through the browser and the session (`SessionManager`).
- `address`: the address of a SAK instance (`Address`).
- `loopback`: the server on `127.0.0.1` that the browser of a sign-in comes back to.
- `window`: the tauri commands of the sign-in. An app manages a `SessionManager` and an `InstanceStore` and
  lists the commands in its `generate_handler!`.
- `instances`: the SAK addresses of the sign-ins (`InstanceStore`).
- `secrets`: the one way a secret is kept. `write_checked` writes it, reads it back and compares; `Secrets` does this
  for the keychain of the system (session tokens, the passwords of sakbackup) and undoes what it can not keep. The test
  of a real keychain runs on request: `cargo test --features sign-in the_keychain_of_this_computer -- --ignored`.
- `i18n`: the language of the system and the texts of the window; its own texts are `desktop_shared` of
  texts.yml.
- `desktop`: the desktop entry of linux.
- `checks`: the checks at the start of an app (`Check<F>`, `run_all`) for its splash screen and its command line;
  an app has its own checks and what they find.
- `update`: the update of an app to the newest release on GitHub, for its `App` (name, zip, binaries, version):
  `run` for the command `update` of its command line, the rest for the footer of its window.
- `commands`: the tauri commands of the footer (`version`, `check_update`, `install_update`) and of the splash
  screen (`quit`). An app manages its `App`, lists the commands in its `generate_handler!` and has a command
  `restart` of its own.
- `install`: how the app was installed (`Install`), and the files the update writes. Each app calls
  `forget_inherited_appimage` first in its `main`.
- `sigstore`: who signs what a release has (the workflow of the repository at a tag or a branch), the check of a
  cosign signature against the trusted root of sigstore built into the app, and the http client that follows a
  redirect only to the hosts its caller allows. The update checks the zip of a release with it, sakadmin its images.
- `api`: a call of the api of the SAK instance with the session of the app, for the pages of a desktop app: the body
  and the answer as json, the errors as the api gives them (API-1).
- `cli`: what the command lines of the desktop apps share: when the arguments ask for the command line, where the app
  keeps its files, the session of a command (from two variables, else the sign-in of the window in the keychain,
  DESKTOP-1), a secret typed on the terminal (`prompt_secret`), the command `update` (`update`), a size for people
  (`size`) and the texts of what failed.
- `exit`: the exit codes that both desktop apps have.
- `signals`: the signals that end an app (Ctrl-C, on unix also a termination and a hangup), the ones the app was
  started to ignore left out (`nohup`, a job in the background).
- `process`: how the apps start other programs on windows, without a console window for each.
- `body`: the body of an answer of a SAK instance, read up to a limit (SEC-61).
- `command_tests`: the test that every `invoke` of the page of an app names a command of its `generate_handler!`
  with the arguments the command takes, and that every command that fails does so with an `ErrorResponse`; an app
  calls the macro `command_tests!` in its tests.
- `source_tests`: the tests that read the sources of an app: its core names neither tauri nor clap (`core_tests!`),
  its stylesheet has no color of its own (`stylesheet_tests!`); an app calls the macros in its tests. The crate checks
  the stylesheets of `ui/` itself.
- `private`: the files and the directories that only the user can use, private from the start (`new_file`,
  `new_dir`, `dirs`), and a file of the temporary folder that goes when it is dropped (`Temporary`).
- `response`: the one answer of every command that fails (`ErrorResponse`), the codes of the apps (`error_codes!`) and
  the test that the page names each code it must act on and no other (`error_code_tests!`). `ui/errors.js` reads it.
- `encoding`, `errors`: hex and random bytes, an error with its causes.
- `VERSION`: the version of SAK of the build (`build.rs`).
- `ui/`: the views with their base stylesheet (`views.js`, `views.css`), the rows of the lists with their menu (`rows.js`, `rows.css`), the view of the sign-in, the footer of the
  update (`update.js`, `update.css`), the confirm dialog (`confirm-dialog.js`), the menu (`menu.js`) and the splash screen with the checks (`checks.js`,
  `checks.css`). `mise run desktop:ui` copies them to `ui/shared/` of each app,
  next to the theme in `ui/theme/`.

`session`, `loopback`, `window`, `api`, `instances`, `address`, the keychain of `secrets` and the session of `cli`
need the feature `sign-in`, which only sakbackup enables; `write_checked` of `secrets` is always there (DA-95).
`commands`, `window` and the macro `ui_text_commands!` need the feature `tauri`, which is on by default; the other
modules build without it.

## Working on it

- `cargo test --features sign-in` runs its tests, `cargo test --no-default-features --features sign-in` the ones
  that need no tauri.
- `ui/` is copied into `ui/shared/` of each app by `mise run desktop:ui`.
- `locales/` is generated from `desktop_shared` of `i18n/texts.yml` (`mise run i18n:generate`).
