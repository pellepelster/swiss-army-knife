---
title: "Review: architecture, module size and simplifications"
linkTitle: "Architecture"
description: "The review of the backend, the web frontend and the desktop apps for their architecture, the size of their modules and what can be simpler."
weight: 14
---

# Review: architecture, module size and simplifications

**Created:** 2026-12-06, at commit `9bb619a1`.

Scope: the backend (`sak-backend` and the modules it is made of), the web frontend (`sak-frontend`) and the desktop
apps (sakadmin, sak-cloud, sakbackup, sak-desktop-shared and their pages), against
[SYSTEM.md](../architecture/SYSTEM.md), [components/INDEX.md](../architecture/components/INDEX.md) and the UI rules.
The questions: does the code keep the layers and modules the architecture names; which file or function is too large
for what it does; what is there twice or can be simpler. What [desktop-apps-review.md](desktop-apps-review.md),
[data-model-review.md](data-model-review.md) and [security-review.md](security-review.md) have already is not repeated.

How sure a finding is: **read** (traced in the code), **suspected** (the effect was not tried). Effort: S, M, L.

What is good: the backend keeps LAYER-1 (routes never use repositories, `LayerTest` checks it) and MODEL-2 (only
`sak-model` knows jOOQ); no service imports Ktor; the list apps share `ListTable`, `ListRepository` and `Lists`. The
frontend libraries import only `@sak/core` (`boundaries.spec.ts` checks it), and the list apps share `ListsPage`,
`ListSettingsForm`, `OpenList`, `ListChanges`, `pagedList`, `RowError` and the delete confirmation. The desktop apps
keep core free of tauri and clap (DESKTOP-6), share the update, the sign-in, the texts and the error codes, and have
no production function above about 80 lines. All three have next to no dead code (`SettingRepository.ofUser` and
`HetznerVolume::with_format` have no caller but a test).

Sizes that are earned: `GroceryRepository` (808 lines, one aggregate), `S3Routes`, `LocalStorageS3Backend`,
`FilesystemLocalStorage`, `NoteRepository`, `TokenService`; `grocery-list-form.ts`, `notes-store.ts` (one job each);
`server/provisioner.rs`, `keys.rs`, `spec.rs`, `update.rs`, `session.rs`. Much of the length of the large route
functions (`Route.grocery` 615 lines, `Route.todo` 314) is the description of the api for OpenAPI.

## Should fix

### `AR-1` sakadmin stops a run that `nohup` protects (read; at the terminal, suspected)

`stop_runs_on_signal` (`sak-admin-cli/src-tauri/src/core/runs.rs:302`) listens to SIGHUP, SIGTERM and Ctrl-C without a
check whether the signal is ignored; a handler of tokio replaces `SIG_IGN`, so `nohup sakadmin deploy … &` ends with
130 when the terminal closes. sakbackup checks it (`cli/signals.rs:90 ignored`), twice (`cli/signals.rs` and
`gui/mod.rs:128`), and its window calls `crate::cli::ignored`.

Fix: `sak_desktop_shared::signals` (`ignored`, the listening, the process group) for both apps and both faces.
Effort S–M.

### `AR-2` sakbackup keeps the password of a repository in a plain `String` (read)

sakadmin takes its password as `Zeroizing<String>`, in its commands and its prompt. sakbackup holds the password of a
repository, the key of all its snapshots, in `String`: `Given.typed` (`core/passwords.rs:331`), the `password`
arguments of its commands (`gui/commands.rs`), its prompt (`cli/mod.rs:578`). The prompt with its repeat and its error
without a terminal is written twice (`sak-admin-cli/.../cli/secrets.rs:39`, `sak-backup/.../cli/mod.rs:578`).

Fix: `sak_desktop_shared::cli::prompt_secret(prompt, repeat) -> Zeroizing<String>`, `Zeroizing` in `Given` and in the
commands. Effort S.

### `AR-3` A change in todo is cancelled when the page is left, in grocery it is not (suspected)

Grocery sends a change also when its page goes (`grocery-page.ts:1309 send`, "what was done is sent also when the
page is left"); todo pipes its changes through `takeUntilDestroyed` (`todo-page.ts:609, 752`): a task checked and Back
at once can abort the request, and the change never reaches the backend.

Fix: the rule of grocery for both, in the shared code of `AR-11`. Effort S.

### `AR-4` The pages of sakbackup take an answer that came late (suspected)

sakadmin guards each load with `currentVisit()`/`isCurrent()` of the shared `views.js`. The shell of sakbackup changes
pages with `shell.page()`, which counts no visit, and `showRepositories`, `showPlans` and the snapshots
(`repositories.js:42`, `plans.js:66`, `snapshots.js:105`) check nothing: an answer of before can replace a newer list,
also after a sign-out and the sign-in of another user, which `run.js` otherwise keeps apart.

Fix: `shell.page()` counts the visit, the loads check `isCurrent`. Effort S.

### `AR-5` Code against WEB-8 (read)

`DestroyRef.onDestroy(() => ….unsubscribe())` and `new Subscription()`, which WEB-8 rules out: `bucket-store.ts:27`
(its polling `timer` also without `takeUntilDestroyed`), `redirect-store.ts:21`, `favicon.service.ts:30`,
`manifest.service.ts:35`, `notes-store.ts:165`.

Fix: one `Subscription` field with `.pipe(takeUntilDestroyed(this.destroyRef))`, as `pagedList` and `OpenList` have
it. Effort S.

## Could fix

### Backend

#### `AR-6` The storage types are in `sak-api`, and `sak-model` depends on `sak-api` without a use (read)

`sak-api/src/main/kotlin/io/pelle/sak/api/storage/` (`BlobStore`, `LocalStorage`, `RemoteStorage`, `RemoteBlobStore`,
`KeyOrderWalk`, `BlobPath`, `BlobContent`; about 650 lines) knows no Ktor, but there `sak-storage-local` and
`sak-storage-s3` get Ktor through `api(project(":sak-api"))`; `sak-openrouter` depends on `sak-storage-local` for
`BlobContent` only. SYSTEM.md has `sak-api` for the error answer, the pages and the language; MODEL-7 names a module
`sak-storage` that does not exist. `sak-model/build.gradle.kts:23` has `api(project(":sak-api"))` "for
StorageUsageReporter", which is in `sak-core`.

Fix: `sak-model` on `sak-core` (S); the package in a module `sak-storage` on `sak-core`, the storage modules, `sak-s3`
and `sak-openrouter` on it (M); the texts of SYSTEM.md and MODEL-7 with the agreement of the user.

#### `AR-7` The rules of the login are in the routes (read)

`sak-auth/.../AuthRoutes.kt` (588 lines) checks the nonce, three limiters, the password, PKCE, the roles and
`validFrom` in the routes `login` (140–258), `passwordLogin` (271–335), `connectExchange` (340–400) and `connect`; the
check of roles and `validFrom` is there three times (124, 226, 361), and none of it can be tested without Ktor. LAYER-1
holds for the backend, not for `sak-auth`.

Fix: a `LoginService` with sealed results, thin routes, the file split into the session, the login and the connect.
Effort M, security relevant.

#### `AR-8` The routes of the lists and their answers are in grocery and in todo (read)

GET/POST `/lists` and GET/PUT/DELETE `/lists/{id}` are almost the same in `SakTodo.kt:61–175` and
`SakGrocery.kt:191–292`, their descriptions too; `TodoListResponse` and `GroceryListResponse` have the same fields; the
services pass through (`TodoService.kt:64–112`, `GroceryService.kt:133–183`). GET `/lists` loads every visible list and
takes its page in memory; API-2 wants the page from the service.

Fix: `Route.listRoutes(…)` next to `listChanges`, with a reified answer type so the names of the schemas stay (the
Android client is generated from them), `Lists.lists` answering a `Page`. Effort M, about 250 lines less.

#### `AR-9` The way to the AI is written twice (read)

`FileTextService.discover` (`files/FileTextService.kt:55–86`) and `GroceryDiscovery.discover` run the same gate (the
file, its type, `aiEnabled`, the provider, `mayAsk`, the errors of the provider), have the same
`configured()`/`available()`, results of 7 like variants and the same mapping in their routes (`SakFiles.kt:97–110`,
`SakGrocery.kt:149–161`).

Fix: one gate `AiDiscovery<T>` with one result and one answer; the gate of PRIVACY-2 then is in one place. Effort S–M.

#### `AR-10` Smaller things of the backend (read)

- `restic/SakRestic.kt` (507 lines) holds the api of the repositories (130–340) and the REST backend of restic
  (352–507, another protocol under `/restic`): the second to `ResticRestApi.kt`.
- Each route wraps its service in `withContext(Dispatchers.IO)` by hand (88 times); one forgotten blocks the event
  loop: one helper in `sak-api`, or services that switch themselves.
- About 25 sealed results and 8 `respondX` helpers repeat saved, invalid, not found, conflict and unprocessable;
  `Checked<T>` (`Results.kt:34`) is used 3 times, `NoteService` and `RedirectService` have their own. A shared
  outcome would save code but give up names of their own: a decision of the conventions.
- `SakAppsTest.kt` (2460 lines): a test class for each app with a shared fixture; `Route.grocery` split along its
  `route()` blocks.

### Frontend

#### `AR-11` The pages of a grocery list and of a todo list copy their frame (read)

The header (icon, name, the badge of a shared list, the link to its settings: `grocery-page.ts:117–153`,
`todo-page.ts:71–102`), the chain of the errors, the inline rename with its rules of Enter, Escape and blur (UX-6;
`grocery-page.ts:908–985`, `todo-page.ts:548–599`, the same but the names), the loading, `send()` and the focus after a
render (6 and 4 times) are in both.

Fix: `app-list-header`, a field of an inline change and `focusAfterRender` in core; the rename is then written and
tested once. Effort M.

#### `AR-12` `grocery-page.ts` has five features in 1360 lines (read)

The recognition of a photo (template 232–390, class 1057–1189), the row of an item (414–629, 908–1055, 1191–1271), the
view of a photo (652–677, 1273–1305) and the header are in the page. Fix: `GroceryDiscover`, `GroceryItemRow`, a
`PhotoViewer` in core (notes then shows a photo the same way; it opens a tab today and drops an error of playing,
`note-card.ts:296–331`); about 350 lines stay. `todo-page.ts` (788) the same: `TodoAddForm`, `TodoItemRow`, the days
to core `format.ts`. Effort M.

#### `AR-13` Notes goes around the services, the address and the errors of the backend (read)

- The page of the notes keeps its page in a signal (`notes-page.ts:168`): a reload or Back loses it (WEB-1, WEB-9),
  and it pages without `pagedList`.
- `NotesStore` calls `HttpClient` itself on about 10 paths, and its errors drop what the backend says
  (`notes-store.ts:204, 255, 453, 559, 628`): a 403 or a validation reads as a fixed text. Its `failure`/`errorAt` and
  `strayError` (`notes-page.ts:194`) are `RowError` again.
- `UserSettingsPage` calls `HttpClient` itself (`user-settings-page.ts:160, 201, 223`) next to `SettingsService`.

Fix: the offset in the address, a `NotesService`, `apiErrorMessage`, `RowError`. Effort M.

#### `AR-14` Smaller things of the frontend (read)

- Answers written by hand where `models.ts` has them: `FileResponse` and `DiscoverTextResponse` are used nowhere,
  `{ id: number }` and `{ text: string }` stand in for them (`grocery.service.ts:71`, `notes-store.ts:401, 623`); the
  upload and the cache of object URLs are in grocery and in notes: a `FilesService` in core.
- Three ways to make an error a text: `apiErrorMessage`; `errorMessages(...)` of their own in `bucket-create.ts:99` and
  `bucket-edit.ts:133` (the second without 403); `String(error)` in `repository-list.ts:146`, which also copies
  without `CopyButton` (WEB-4).
- The routes, the changes and 17 of 26 texts of the list apps are the same (`todo.pages.ts`, `grocery.pages.ts`):
  defaults in `ListApp.texts`, one factory of the pages.
- The shared list code is tested only through the apps; `grocery.spec.ts` (1623 lines) by page.
- `styles.scss` holds about 350 lines of notes and grocery (49–418), which WEB-10 wants in the components.
- Exports used only in their own file (`GroceryItemValues`, `NoteErrorAt`, `PagedListOptions`, `qrPath`, …).

### Desktop apps

#### `AR-15` sakbackup reads the api without types (read)

`core/api.rs` answers `Value` for repositories and plans; the command line indexes the JSON by hand
(`cli/mod.rs:202–221, 342–355`, `text()`, `id()`), and the page decides again whether a plan is of this computer
(`ui/rows.js isOwnPlan`), next to `own_machine`. `openapi.json` has the paths; the frontend and Android are generated
from it.

Fix: `Repository` and `Plan` with serde in core, for the window and the command line, with an `own` from rust. Effort M.

#### `AR-16` What both apps have twice or in one only (read)

- "A file only the user reads" three times: sakadmin `core/private.rs`, `sak-desktop-shared/src/instances.rs:129–155`,
  sakbackup `core/restic.rs` (`private_file`): `private.rs` into sak-desktop-shared (DESKTOP-5).
- `size()` and the command `update` of both command lines (`cli/log.rs:22`/`cli/progress.rs:153`,
  `cli/mod.rs:85`/`cli/mod.rs:123`): to `sak_desktop_shared::cli`.
- The rows of the lists of the UX rules (`row` with its menu, `createButton`, `checkedFields`, `saveFailed`, `badge`)
  are in `sak-backup/ui/rows.js` only, next to code of sakbackup; sakadmin makes its rows otherwise (one reason it has
  no row menu, DA-96); 39 `document.createElement` next to the shared `element()`; `.page-header`, `.app-icon` and
  `.page-form` differ between the two `style.css`: a shared `rows.js` and `rows.css`.
- The tests `core_knows_neither_tauri_nor_clap` and `the_stylesheet_has_no_color_of_its_own` are sakadmin's only:
  macros in sak-desktop-shared.

#### `AR-17` Modules of sakbackup that do several jobs (read)

- `core/restic.rs` (875 lines without its tests): the program and its environment, the commands, the expiry, the
  reading of standard error (`error_of`, `lock_age`), the access to the REST backend and the private files: a module
  `restic/` with one file each.
- `ui/run.js` (439): the log of the run, the formatting of sizes and durations (which `repositories.js` and
  `snapshots.js` import from it), the state of the run and the runs: `run-log.js` and `format.js`.
- `cli/mod.rs` (647 production lines): `repo.rs`, `plan.rs`, `snapshot.rs`, as the command line of sakadmin.

#### `AR-18` Smaller things of the desktop apps (read)

- `DeploymentManager` (`core/deployments/manager.rs:47`) has no fields, is managed by tauri and passed in 50 places:
  free functions, `manager.rs` as `messages.rs`.
- The window of sakbackup takes texts of the command line (`gui/errors.rs:61–64, 82`: `cli.needs_init`,
  `cli.repository_missing`, which names a command), against I18N-2.
- sakadmin reaches shared code through re-exports (`core/encoding.rs`, `core/error.rs:7–8`, `core/config.rs:246`,
  `core/checks/mod.rs:11`), sakbackup directly: direct imports.
- The test of the plus signs names `ui.token.add` twice (`sak-admin-cli/.../gui/mod.rs:155`).

## Order

The fixes of the bugs first (`AR-1` to `AR-5`, each S); then what makes the next feature cheaper (`AR-8`, `AR-11`,
`AR-12`, `AR-15`, `AR-16`); `AR-6` and `AR-7` need texts of the architecture agreed with the user.
