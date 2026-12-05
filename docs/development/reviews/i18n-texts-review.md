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
decisions this review asks for is in the glossary yet. Since then: `TX-10`, `TX-17`, `TX-18` and the table of the
wording are fixed. Its row `admin_cli.common.smtp.failed` is withdrawn: the text is for what the mail server offers
and the settings do not fit (e.g. no STARTTLS), not for an error it answers.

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

### `TX-19` Quotes, spelling and case

- Straight quotes `"…"` in both languages in `backend.settings.not_boolean`, `not_text`, `too_long`, `not_choice`,
  `unknown_setting`, `read_only`, `requires`; German `„…“` in 6 texts, `admin_cli.ui.deployment.config.source_none` has
  `"Config…"` in English and `„Konfiguration…“` in German. Fix: one form for each language (a name of a command, e.g.
  `ssh -F "%{config}"`, keeps its quotes).
- Names in lower case: "api" (`admin_cli.ui.create.dns_mode_hint_subdomain`, `dns_mode_hint_domain`,
  `hosting.backend.subdomain_taken`, `hosting.backend.invalid_domain`, `redirects.backend.invalid_domains`), "https"
  (`admin_cli.common.config.not_https`, `desktop_shared.common.update.not_https`). Fix: API, HTTPS.
- "lower case letters" (`backend.restic.invalid_name`, `backend.storage.bucket_invalid`,
  `admin_cli.common.deployments.invalid_name`, `admin_cli.ui.create.name_hint`, `hosting.backend.invalid_name`,
  `sak_backup.ui.name_hint`, `sak_backup.ui.invalid_name`) and "lowercase" (`hosting.web.create_page.name_hint`) →
  "lower-case" in all.

### `TX-20` Other words used two ways

- German "zeigen" in `admin_cli.ui.password.show` ("Passwort zeigen"), "anzeigen" in all others.
- sakbackup: "leave out" (`sak_backup.ui.excludes.title`) and "excludes" ("Edit excludes…", "Show excludes…"); the
  program "SAK Restic Backup" and "sakbackup" (`sak_backup.cli.not_signed_in`).
- sakadmin: "update" and "upgrade" for the same thing (`admin_cli.ui.maintenance.update`, `title_update` against
  `running_update`, `admin_cli.common.maintenance.updated`, `since_boot`, `reason_reboot_required`); "settings",
  "configuration" and "Config" for the configuration of a SAK instance (`admin_cli.ui.deployment.edit_config`,
  `admin_cli.ui.create.title_deploy`, `admin_cli.common.config.unreadable`).
- The empty lists: "You have no list yet, create one first." (`web.lists.empty`), "No notes yet, add one."
  (`notes.web.page.empty`), "Nothing to buy." (`grocery.android.nothing_to_buy`) against "Nothing to buy yet, add
  something." (`grocery.web.list.empty`) and "Nothing to do, add a task." (`todo.web.list.empty`).
