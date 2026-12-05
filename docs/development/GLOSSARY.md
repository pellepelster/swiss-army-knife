---
title: "Glossary"
description: "The canonical vocabulary of the repository."
weight: 30
---

# Glossary

The canonical vocabulary of this repository. Use these terms in code, documentation and the
user interface. Use the same term for the same thing every time.

- **Swiss Army Knife**, short **SAK**: The name of the product, in the user interface, the documentation and the code.
  Write it as three words, `Swiss Army Knife`, or as `SAK`; never `SwissArmyKnife`. Lower case `sak` is only a technical
  prefix, for example `sakadmin`, `sak-backend` or `sak.pelle.io/name`; a swiss army knife in lower case is the tool the
  icon shows.
- **SAK Notes**, **SAK Grocery List**, **SAK Todo** and **SAK Restic Backup**: The names of the apps outside SAK,
  where they are installed: the title of an Android app and its listing in Google Play, the installed web app (`name`
  and `short_name` of `<app>.webmanifest`, which a test checks against `app_name` of `i18n/texts.yml`), and the window,
  the package and the own texts of the desktop app SAK Restic Backup. They are the same in every language. Inside SAK,
  where the prefix is clear, an app has its short name without the prefix: "Notes" ("Notizen"), "Grocery"
  ("Einkaufslisten"), "Todo" ("Aufgaben") and "Restic Backup" ("Restic Backup"), in the web app, the messages of the
  backend and the documentation, for example in the list of the apps and on the download page.
- **deployment** and **SAK instance**: A SAK on its server, with its name, domains and data. Code and the
  documentation for developers (`docs/development/`) say **deployment**. Everything a person reads says **SAK
  instance** (German "SAK-Instanz"): the documentation for users (`README.md`, the other pages of `docs/`), the texts
  of sakadmin (its UI, its command line and its help) and the texts of the apps (web, Android, the messages of the
  backend). The verb stays: the command `sakadmin deploy`, **Deploy changes**, "a deploy" (German "ausrollen"). A term
  of another tool keeps its word, e.g. the "deployment target" of a static site generator.
- **name**: The unique name of a SAK deployment. Each deployment has one name. Two
  deployments cannot have the same name (its label: `CLOUD-1`).
- **dns mode** (`dns_mode`): How SAK sets up DNS for a deployment. The mode `domain` manages `<root domain>` and
  `*.<root domain>`. The mode `subdomain` manages `<name>.<root domain>` and `*.<name>.<root domain>`. The
  default is `subdomain`.
- **user mode** (`user_mode`): Who signs in to a deployment. The mode `single` has one user, the admin, who
  signs in with the password of the deployment. The mode `multi` needs a mail server; its users, whom the admin
  adds, sign in with a link by e-mail. The admin always signs in with the password, with an address (optional)
  also by e-mail.
- **base domain**: The domain the hosts of a deployment are below: the root domain in dns mode
  `domain`, `<name>.<root domain>` in dns mode `subdomain` (the hosts below it: `SERVER-5`).
- **SAK address**: The address where the index page of the apps is served, the one users open and sign in at:
  `https://sak.<base domain>`, for example `https://sak.pelle.io`; locally `http://localhost:4200`. Login links
  and the download links of the Android apps lead there. Use **SAK address** for it every time, not "frontend URL",
  "app URL" or "the address of the deployment"; the api at `api.<base domain>` is not the SAK address, it is found
  at `<SAK address>/.well-known/sak.json`, which also names the SAK address and the deployment, as
  `https://api.<base domain>/.well-known/sak.json` does (refer to `SERVER-6` in [SYSTEM.md](architecture/SYSTEM.md)).
- **root domain** (`root_domain`): The domain under which a deployment serves its apps. The
  production deployment uses `pelle.io`. A local deployment uses `localhost`.
- **delete**: The verb for taking away something a user made or added: a note, a list, an item, a label, a
  bucket, a domain, a redirect, a user. Use it, and the noun **deletion**, every time; never "remove" or "removal".
  Two exceptions: a label, a photo or a recording is **removed from** a note, it stays (the label with its other
  notes, the file in the storage); a deployment is not deleted but **destroyed** (`sakadmin destroy`), with its cloud
  resources.
- **setting scope**: Settings that belong together, for example **System**. A setting has one value in its scope.
  The settings page shows each scope as a tab and saves it on its own.
- **backup**: One file with the data of a deployment (the database, the files, the buckets, the state of the
  ingress and the logs), without the repositories of restic (`BACKUP-4`), compressed and encrypted with the backup
  key; sakadmin makes it. A **restore** replaces the data of the deployment of the same name with the data of a
  backup.
- **repository**: A repository of restic that a deployment keeps for a user (`BACKUP-1`); the backup plans of the
  user back up into it.
- **backup plan**: What restic backs up and where to: a repository, the paths of one computer and how long its
  snapshots are kept (`BACKUP-5`, `BACKUP-8`). Use it every time for this, never "backup" alone, which is the file of
  a deployment. In what a user reads, it is a **plan** (German: **Plan**).
- **snapshot**: What one run of a backup plan made in its repository; a restore of sakbackup takes a snapshot.
- **web app**: What a user opens in the browser at the SAK address, also installed on a phone. Use it every time,
  not "web ui" or "web frontend"; `sak-frontend` is its code.
- **resource id**: 12 random characters (`a-z0-9`) that name the data of a row outside the database, e.g. the
  directory of a repository of restic (`MODEL-8`).
- **resource status**: What a plan or the state of a deployment says of one of its resources, compared with what the
  deployment declares. It is one of three: **up-to-date** (the resource exists as declared), **missing**
  (it does not exist, also when a resource it depends on does not) or **has changes** (it
  exists but differs). Messages use these words and no others for it, in the sakadmin ui and the sakadmin cli, the
  status first and then what is done to the resource: `volume 'sak-alpha-data' missing, will be created`. A resource
  found under another name is no status but an error that stops the plan.
- **instance status**: The state of a whole SAK instance: **up-to-date** when every resource is,
  **incomplete** when one is missing, else **has changes**. A resource that a deploy does not use, e.g. a second
  server, does not count. In a plan, a resource that the deploy deletes, e.g. an old DNS record, is a change.
