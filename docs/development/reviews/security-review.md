---
title: "Review: security"
linkTitle: "Security"
description: "The security review of the whole application: the login and the sessions, the routes and the data of the backend, the S3 api and the ingress, the web app, the Android apps, sakadmin and the server it builds, and the desktop apps."
weight: 8
---

# Review: security

## Could fix

### `SEC-16` A deploy takes the root domain from the running server

A deploy "as it is" completes its settings from `GET /api/v1/deployment` (`DeploymentManager::detected` in
`queries.rs`, `Detected::from_running` and `complete` in `detect.rs`), and `resolve_dns` (`dns.rs`) puts the root
domain and the dns mode of the server before the labels of the project. Root on the server, without a token of the cloud, can answer another zone of the same project
or the dns mode `domain`; the next deploy makes the records of the deployment in that zone, pointing at the server.
`check_root_domain` (`dns.rs`) asks for a zone of the project, `check_records_in_the_way` (`prepare.rs`) refuses
records that are there already.
The delete of the old records asks first (`WillDestroy`, `cli/deploy.rs`, `confirmPlan` of the window), unless
`--yes`; the new records in the other zone ask nothing.

Fix: the dns mode and the root domain from the labels, an answer of the server that differs is an error; from the
server only the user mode and the mail server.

### `SEC-51` The size of a gif is the size of its first frame only

`ImageMetadata.imageIoSize` takes `reader.getWidth(0)` and `getHeight(0)`; for a gif the JDK gives the frame 0 there,
not the logical screen (up to 65535 × 65535) and not the other frames. `FileService.check` then lets through a gif
larger than 2048 px. The server stays safe: it decodes frame 0 only. A client gets the original for a size above
1024 or for no size; the Android app (`RemoteImage` in `android/core/.../ui/Photos.kt`) decodes it with
`BitmapFactory.decodeByteArray` without `inSampleSize`.

Attack: a user puts such a gif as the photo of an item of a list that another user shares with them (`LIST-2`). The
other user opens the photo, and the Android app most likely ends with an `OutOfMemoryError`. What Android and the
browsers do with such a gif was not tried.

Fix: the logical screen and every frame checked, or a gif of more than one frame refused; the clients decode with a
limit.

### Small items

- `SEC-26` The host filters nothing that comes in: the table of nftables has rules for the metadata service only,
  the firewall of the cloud is the only one. Today only sshd and caddy listen on a public address.
- `SEC-29` The change streams (`…/changes`) have no largest number for a user and stay open when the session ends.
  That a user has no quota in the file storage is accepted in ACCEPTED-RISKS.
- `SEC-55` The other stores have no quota either. The restic api takes files of up to 512 MiB, in any number of
  repositories of a user; only `WriteGuard` (2 GiB free) stops it, and then the files, the buckets and the backups of
  every user fail with 507. With the S3 storage turned on, the restic store has no guard and the cost has no top. The
  rows of the database have no number limit, and no `WriteGuard` counts inodes: many `CreateMultipartUpload` or small
  PUTs of a bucket key use up the inodes of the volume while bytes are free.
- `SEC-56` Not all data at rest is encrypted or accepted: the private keys of the certificates and the account key of
  ACME (`ingress/`), the access and error logs of caddy, the store of victorialogs and the checkpoints of vector are
  plain on the data volume and in no entry of ACCEPTED-RISKS. Their modes are right.
- `SEC-57` SigV4 is looser than AWS (`SigV4Verifier.kt`): `host` need not be a signed header (an empty list is taken),
  and the date, region and service of the scope are not compared with `x-amz-date` and `s3`. The secrets are of this
  deployment only, so little follows; a request seen can be sent again within 15 minutes, as with S3.
- `SEC-58` All four containers are uid 10000 on the host, without a user namespace: only the mounts keep caddy, the
  backend, vector and victorialogs apart, and an escape from vector or victorialogs (third party images) gets all
  data. Only the backend has a memory limit.
- `SEC-59` Any app on the phone creates a note: the main activity of SAK Notes takes `SEND` and `SEND_MULTIPLE`
  (`MainActivity.receive`) and makes the note without a question. `EXTRA_STREAM` may be a `file:` url of the app's own
  directory or a url of its own provider (`io.pelle.sak.notes.photos`), which SAK Notes opens with its own rights, so
  e.g. the last photo of its camera goes into a note of the user. Only images are taken, into the account of the user.
  Fix: refuse `file:` and the own authority, or show the note before it is made.
- `SEC-60` On linux a web page in the browser of the user can end a desktop sign-in: the start page is `/start`
  without a secret, `fetch('http://127.0.0.1:N/start', {mode: 'no-cors'})` comes from the same user, and a second
  `/start` ends the sign-in (`Interfered`, `sak-desktop-shared/src/loopback.rs`). The loopback checks no `Host` and no
  `Sec-Fetch-*`. No way to get the state or a session was found. Fix: refuse a `Host` that is not
  `127.0.0.1:<port>`, ignore a `/start` that is not a navigation.
- `SEC-61` The server sets how much a desktop app reads: `api::all` (`sak-desktop-shared/src/api.rs`) asks for pages
  while a page has items and a `total` is not reached; the bodies of the api, of the sign-in and of the deployment
  (`sak-admin-cli/.../core/config.rs`) are read whole; the backup stream (`core/backup.rs`) goes to the disk without a
  limit. Only the timeouts limit them. `read_excludes` of sakbackup (`gui/commands.rs`) reads any path the window
  gives (at most 64 KiB of it). Fix: a largest number of pages, limits of the bodies.
