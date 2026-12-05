---
title: "Review: the texts of i18n/texts.yml"
linkTitle: "Texts"
description: "The review of the texts users read (i18n/texts.yml), in English and German: consistency, the glossary, odd wording."
weight: 13
---

# Review: the texts of i18n/texts.yml

**Created:** 2026-11-23

**Checked again:** 2026-12-05, at commit `b5316c3e`, against 1535 texts: `TX-4` and `TX-11` are fixed, and the fixed
parts of the other findings and the fixed rows of the table are deleted. The file says "cannot" everywhere now. The
glossary has the short names of the apps inside SAK and the full names outside since `85c5ef96`. None of the
decisions this review asks for is in the glossary yet.

Scope: the 1502 texts of [i18n/texts.yml](../../../i18n/texts.yml), in English and German, against the header of the
file and the [glossary](../GLOSSARY.md). The question: texts that say something wrong, texts that say one thing in
two ways, and wording a careful editor would change. The plain style of the file (short sentences) is on purpose and
is no finding.

Checked by script over all texts: the placeholders, the punctuation at the end, the forms of address, the words of
the glossary, the quotes. German uses "du" in every text, as the header of `texts.yml` says. Read by hand: every text.

What is good: every text has both languages with the same placeholders and the same punctuation at the end; no text
is left untranslated; the verb is "sign in" ("anmelden") everywhere; the resource status words of the glossary are
used as defined; the labels are in sentence case.

A key is written without its file, e.g. `todo.common.list.not_done`.

## Should fix

### `TX-5` One resource "have changes"

`admin_cli.ui.deployment.changes` ("%{count} of its resources have changes.") is wrong for a count of 1, and the
desktop texts have no plural forms (only android has them, header of `texts.yml`). Fix: "Resources with changes:
%{count}" ("Ressourcen mit Änderungen: %{count}").

## Glossary

### `TX-8` "remove" for a deletion

The glossary allows "remove" only for a label, a photo or a recording removed from a note. Not clear:
`grocery.common.photo.remove` and `.not_removed` (the photo of an item, as the photo of a note?),
`sak_backup.ui.plans.remove_path` (a path of a backup plan), `todo.common.list.remove_due_date` (a value, no thing a
user made), and since the review `desktop_shared.ui.login.remove`, `.removing`, `.removed`, `.sign_out_failed` ("Remove
sign-in") and `admin_cli.common.checks.container_runtime.not_cleaned`. Fix: decide, and write the decision in the
glossary.

### `TX-9` "backup" for the data of restic

The glossary: a backup is the file sakadmin makes of a SAK instance; what restic keeps is a repository with
snapshots. These texts say "backup" for the data of restic:

- `backend.restic.settings.label` ("Restic backups"), `.description`, `backend.restic.settings.s3.label`,
  `.s3.description`, `backend.restic.first_repository` ("My Backups"), `web.app.backups` ("Restic Backups") →
  "repositories" (as `web.app.backups_description` says).
- `sak_backup.ui.intro` ("to manage its backups") → "your backup plans and repositories".
- `sak_backup.ui.repositories.create_hint` ("Its backups are encrypted"), `sak_backup.ui.plans.run_password_hint`,
  `sak_backup.ui.plans.run_repository_missing`, `run_init_unreadable`, `sak_backup.ui.snapshots.not_initialized`,
  `sak_backup.cli.repository_missing` ("so it had backups"), `sak_backup.cli.needs_init` ("has no backup yet"),
  `needs_init_unreadable`, `needs_init_environment` → "snapshots".

sakbackup also says "the backup" for one run of a backup plan (`sak_backup.ui.plans.run_failed`,
`sak_backup.ui.tray.running`, …), and "the run" in other texts (`sak_backup.ui.plans.run_show`,
`sak_backup.cli.cancelled`). The glossary has no word for a run; its entry "snapshot" uses "run" without defining it.
Fix: decide whether "backup" or "run" is the word for a run in sakbackup, and add it to the glossary.

### `TX-10` The names of the apps

The glossary: "SAK Notes", "SAK Grocery List" and "SAK Todo" are the installed apps, the same in every language;
inside SAK the short names "Notes"/"Notizen", "Grocery"/"Einkaufslisten", "Todo"/"Aufgaben".

- `web.signin.grocery_text`, `notes_text`, `todo_text`: "the grocery app" / "der Einkaufslisten-App" → the names of
  the apps.
- `backend.users.app_link_body` and `web.users.intro`: "Todo lists" / "Aufgabenlisten", "Grocery lists" → the names of
  the apps, as the links lead to them.

### `TX-12` "Swiss Army Knife" as the program

`admin_cli.common.checks.container_runtime.needed` and `admin_cli.common.checks.provider_tokens.invalid` say "start
Swiss Army Knife again", `admin_cli.ui.providers.empty` "the providers Swiss Army Knife creates resources at"; other
texts of sakadmin say "SAK" or "sakadmin" for the program that acts. The program a person starts again is sakadmin.
Fix: "sakadmin".

## Consistency

### `TX-13` "does not allow" in German

German has three forms: `web.settings.forbidden_see` and `forbidden_change` "Mit deiner Rolle kannst du …", the other
twelve "… darfst du …", `backend.api.forbidden` "Deine Rolle erlaubt das nicht." Fix: one form.
`status.web.forbidden_see` "see the health" / "den Zustand" → "see the health checks".

### `TX-16` Recognizing the text of a photo or a recording

The English has three verbs for one action: "discover" (`backend.files.not_discoverable`, `discovery_failed`,
`notes.common.card.discover`, `notes.common.errors.not_discovered`, `grocery.backend.discovery_failed`,
`notes.android.discover_turn_on`, `backend.openrouter.settings.enabled.description`, the descriptions of the settings
`ai`), "read" (`backend.files.too_many_discoveries`, `grocery.backend.too_many_discoveries`,
`grocery.common.discover.reading`, `.label`) and "transcribe" (the descriptions of the models). The German says
"erkennen". "Discover" is the name of the feature in the code. Fix: "recognize" in all English texts. German: "auf dem
Foto", not "in Foto" (`notes.common.card.photo.discover`,
`backend.openrouter.settings.vision_model.description`).

### `TX-17` German progress texts

The apps and the shared texts say "Wird gespeichert…", "Wird verbunden…"; sakadmin, sakbackup,
`desktop_shared.common.update.checking`, `.installing` and `android.update_checking` say "Prüfe …", "Speichere…",
"Suche nach Updates…"; `desktop_shared.ui.login.signing_out` says "Abmeldung läuft…". In a text with "du",
"Speichere…" reads as an instruction. Fix: one form, "Wird …", in all programs.

### `TX-18` The link of the e-mail login

The link is the "login link" in all texts but `admin_cli.common.deployments.admin_email_single` ("e-mail login").
Fix: "login link".

### `TX-19` Quotes, spelling and case

- Straight quotes `"…"` in both languages in `backend.settings.not_boolean`, `not_text`, `too_long`, `not_choice`,
  `unknown_setting`, `read_only`, `requires`; German `„…“` in 6 texts, `admin_cli.ui.deployment.config.source_none` has
  `"Config…"` in English and `„Konfiguration…“` in German. Fix: one form for each language (a name of a command, e.g.
  `ssh -F "%{config}"`, keeps its quotes).
- Names in lower case: "api" (`admin_cli.ui.create.dns_mode_hint_subdomain`, `dns_mode_hint_domain`,
  `hosting.backend.subdomain_taken`, `hosting.backend.invalid_domain`, `redirects.backend.invalid_domains`), "https"
  (`admin_cli.common.config.not_https`, `desktop_shared.common.update.not_https`). Fix: API, HTTPS.
- "single user" as an adjective (`admin_cli.common.deployments.admin_email_single`) → "single-user"; "lower case
  letters" (`backend.restic.invalid_name`, `backend.storage.bucket_invalid`, `admin_cli.common.deployments.invalid_name`,
  `admin_cli.ui.create.name_hint`, `hosting.backend.invalid_name`, `sak_backup.ui.name_hint`,
  `sak_backup.ui.invalid_name`) and "lowercase" (`hosting.web.create_page.name_hint`) → "lower-case" in all.

### `TX-20` Other words used two ways

- German "zeigen" in `admin_cli.ui.password.show` ("Passwort zeigen"), "anzeigen" in all others.
- sakbackup: "leave out" (`sak_backup.ui.excludes.title`) and "excludes" ("Edit excludes…", "Show excludes…"); the
  program "SAK Restic Backup" and "sakbackup" (`sak_backup.ui.plans.run_elsewhere`, `sak_backup.cli.running_elsewhere`,
  `sak_backup.cli.not_signed_in`).
- sakadmin: "update" and "upgrade" for the same thing (`admin_cli.ui.maintenance.update`, `title_update` against
  `running_update`, `admin_cli.common.maintenance.updated`, `since_boot`, `reason_reboot_required`); "settings",
  "configuration" and "Config" for the configuration of a SAK instance (`admin_cli.ui.deployment.edit_config`,
  `admin_cli.ui.create.title_deploy`, `admin_cli.common.config.unreadable`).
- The empty lists: "You have no list yet, create one first." (`web.lists.empty`), "No notes yet, add one."
  (`notes.web.page.empty`), "Nothing to buy." (`grocery.android.nothing_to_buy`) against "Nothing to buy yet, add
  something." (`grocery.web.list.empty`) and "Nothing to do, add a task." (`todo.web.list.empty`).

## Wording

Single texts a careful editor would write again. English first, then German where it has the same problem.

| Key | Now | Proposal |
|---|---|---|
| `backend.openrouter.settings.enabled.description` | Providers that collect the data are not used. | Providers that store the data or train with it are not used. |
| `backend.restic.invalid_host` | … at most 253 letters, digits, '.', '-' and '_'. | … at most 253 characters: letters, digits, '.', '-' and '_'. |
| `sak_backup.ui.invalid_name` | … at most 63, and starts … / höchstens 63 | … at most 63 characters … / höchstens 63 Zeichen |
| `sak_backup.ui.plans.keep_hint` | … of each day, week, month or year the newest stays, as many as given. … | … For each day, week, month or year the newest snapshot stays, for as many as given. … |
| `sak_backup.ui.plans.run_elsewhere`, `sak_backup.cli.running_elsewhere` | Another sakbackup … is using this repository … | SAK Restic Backup uses this repository at the moment, e.g. on the command line. |
| `sak_backup.ui.plans.no_snapshot` | There is no snapshot to restore yet: back it up first. | … run the backup plan first. |
| `sak_backup.ui.snapshots.delete_confirm` | It cannot be restored afterwards. | This cannot be undone. ("restore" is the restore of a snapshot) |
| `desktop_shared.ui.login.restore.changed` | The SAK address points to a different API than … | The SAK address leads to another SAK instance than at your last sign-in. |
| `admin_cli.ui.hint.reboot` | A reboot is pending: Maintenance, Reboot reboots the server. | A reboot is pending: choose Maintenance, then Reboot. |
| `admin_cli.common.deployments.records_in_the_way` | The names of the SAK instance are used by records of another owner: … | DNS records of another owner use the host names of the SAK instance: … |
| `admin_cli.common.provision.no_events_address`, `markers_failed` | The endpoint for the events of the playbook got no address … / Reading the markers of the roles … | sakadmin could not open a local port to follow the setup of the server. / sakadmin could not read which steps of the setup are done … |
| `admin_cli.common.smtp.refused` | The mail server %{host} refused: %{error} | … refused the e-mail: %{error} |
| `admin_cli.common.smtp.failed` | The mail server %{host} does not fit the settings: %{error} | The mail server %{host} answered with an error: %{error} |
| `admin_cli.ui.create.smtp_hint` | Without STARTTLS the connection uses implicit TLS … | Without STARTTLS the connection uses TLS from the start … (the errors say "TLS without STARTTLS") |
| `admin_cli.ui.create.smtp_from_hint` | … only send from an address of their account … | … only send from an address of your account there … |
| `admin_cli.ui.update.restart_while_running` | A SAK instance is being changed, restart when it is done. | … Restart sakadmin when that is done. |
| `android.update_app_no_release` | This build of the app is no release, it is not updated. | This version of the app is not a release, it gets no updates. |
| `web.app.notes_description` | Post-its from text, images or audio | Notes from text, photos or recordings (Post-it is a brand) |
