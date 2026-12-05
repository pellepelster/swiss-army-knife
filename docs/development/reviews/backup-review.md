---
title: "Review: backups with restic"
linkTitle: "Backups"
description: "The review of the backups with restic (the REST backend of the deployment, the backup plans, sakbackup with its window and command line) for security, data safety, resource usage and test coverage."
weight: 10
---

# Review: backups with restic

**Created:** 2026-11-21

**Checked again:** 2026-12-05, at commit `b5316c3e`: `BK-19` is fixed (`71bc2f76`), and so are the parts of `BK-14`
and `BK-22` that are no longer listed; the fixed ones are in the history of git. The repositories can be kept on the
volume or in the S3 storage (`BlobResticFileStorage` on a `LocalBlobStore` or the blob store of S3): what is said of
the volume below holds for the volume only. `BK-18` is withdrawn: `ResticStore.save` checks and moves under the lock
of the repository, so the second of two writes of a config is refused.

Scope: the repositories of restic and their REST backend (`io.pelle.sak.backend.restic`, `sak-model` `restic/`, the
route `/restic` of caddy), how a backup of the deployment treats them (`sak-backend` of the role backend), the web app
(`sak-frontend/projects/backups/`), and sakbackup (`sak-backup/src-tauri`, `sak-backup/ui`) with what it uses of
sak-desktop-shared. The questions: does anything leak or stay unencrypted; can data be lost; is everything streamed,
with memory that does not grow with the data; what do the tests not cover.

How sure a finding is: **reproduced** (run against restic 0.16.4 or read in the code by the author of this review),
**read** (traced in the code by a reviewer, not run), **suspected** (depends on how restic, caddy or the webview
behave).

What is good: a token is 256 random bits, compared in constant time, and the login must be the repository of the path,
so a token never reaches another repository; the names of files are a fixed set of types and 64 hex digits, no path
leaves a repository; an upload is streamed with its sha-256 computed on the way, the one of a file named by its hash
checked before it shows (on the volume a staged file moved into place, in the S3 storage a multipart upload completed
only then), and a failed one is removed or aborted; a download and its ranges are
streamed; the token and the password reach restic in its environment only, never in arguments or the page; restic hides
the token in what it prints; the page has no `innerHTML` and a strict CSP; a password is kept only after restic took it;
the window asks before a restore in place and before a snapshot is deleted; `/restic` is behind TLS only.

Only the open findings are listed.

## Must fix: data can be lost

### `BK-7` Whoever has the token of a repository can delete all of it (read)

`DELETE` is allowed on every file of a repository, and the token is on the computer of the user. A sign-out
everywhere or the delete of the user renews all tokens of the user (`ResticRepositoryService.renewTokens`), but the
token of one repository can not be replaced. Malware there, or a leaked token, removes every backup; nothing on the
server keeps what was deleted. Append-only was
left for later when the REST backend was designed; deleting snapshots and the expiry (`BACKUP-8`) now need deletes.

Fix, to decide: the server keeps deleted files for some days before it removes them (locks apart); and a token can be
replaced. Until then the risk is accepted in [ACCEPTED-RISKS.md](../ACCEPTED-RISKS.md).

## Should fix

### `BK-9` No quota: one user fills the volume for all (read)

The only limit is the free space of the volume (2 GiB left, `WriteGuard`), and only while the repositories are on the
volume: in the S3 storage there is none, a user's backups grow the bill of the bucket. On the volume, one user's
backups make every upload of everyone answer 507; the buckets and the files share the volume. Quotas were left for
later.

Fix: a limit of bytes per repository or user, checked with the usage and the length of an upload.

### `BK-10` A restore from the command line overwrites in place without asking (read)

`sakbackup restore <plan>` without `--target` restores in place (on windows one restore for each drive) and asks
nothing; the window asks first.

Fix: the command line needs `--target` or `--in-place`.

### `BK-12` The computer is told by its host name only (suspected for the locks)

Two computers of one name show, change and run each other's plans (`BACKUP-5`); each plan keeps and restores only
its own snapshots, whoever runs it. restic may take the lock of the other computer for stale and prune during its
backup.

Fix: an id of the computer of its own (e.g. the machine id) with the plan; a warning when plans of two computers
share a name.

### `BK-14` What a run skipped crosses ipc without a limit (read)

The page shows at most 1000 skipped paths and "and n more", and a backup keeps only the first and the last 100 lines
of standard error. But:

- restore: `Runs::output` reads all of standard error, every "ignoring error for" line goes into a list, and all of
  the list goes over ipc; a read-only target of a million files is hundreds of megabytes
- backup: each skipped path is an event of its own over ipc

Fix: a restore reads standard error line by line and keeps the first lines and a count of the rest; a backup sends
the skipped paths up to the limit of the page and then a count.

## Could fix

### `BK-20` An upload restic repeats is refused (read; that restic fails then is suspected)

restic sends a file again when the answer was lost and gets 403 for the file that is there.

Fix: for a file named by its hash, 200 when the one there has the size.

### `BK-21` A backup of the deployment links every file of the repositories first (read)

`cp -al` of `backend/data` makes a hard link for each pack, then `rm -rf` removes them: no loss, but slow and many
inodes.

Fix: leave `restic` out when linking.

### `BK-22` Small things of sakbackup (read)

- an empty entry of `PATH` is the current directory: `./restic` would get the token and the password; skip entries
  that are not absolute
- the other `RESTIC_*` variables of the user and the proxies reach restic (`RESTIC_CACHE_DIR`, `RESTIC_CACERT`, …):
  an environment of known variables only (see also `DA-87`)
- the minimum is restic 0.16: it can not overwrite read-only files in a restore in place, 0.17 with
  `--overwrite if-changed` leaves unchanged files alone
- `restic snapshots --json` is read as a whole, also to look up one id, and rendered in one go
- progress lines of restic may come 60 times a second (suspected), sakbackup passes on one a second but reads them
  all: `RESTIC_PROGRESS_FPS`
- the answers of the api are read without a limit of size (`api.rs`, see also `SEC-61`)

## Tests that are missing

By risk; each names what to assert and where.

1. two `POST config` at once leave one config, the second one is refused (backend)
2. a backup of a second computer during a prune ends with `restic check` fine (sakbackup e2e)
3. the command line when it fails: an ambiguous snapshot, no restic (restic is also looked for in `/usr/bin`, so a
   test needs a machine without it) (sakbackup e2e)
4. the window of sakbackup (`SakbackupWindowTest`): the password dialogs of a restore and of the snapshots; the
   messages of the confirmations of a restore and a delete, and that a cancel there stops the action
