---
title: "Accepted Risks"
description: "The known weaknesses of SAK that are kept on purpose, each with its trade-off."
weight: 15
---

# Accepted Risks

Known weaknesses kept on purpose. A change that touches one keeps the trade-off or revisits it here. How SAK is built
is in [SYSTEM.md](architecture/SYSTEM.md).

- **The database is not encrypted at rest.** The SQLite file on the data volume, secrets included, is plain: the
  settings with the signing key of the login, the secret keys of the buckets, the tokens of the repositories of
  restic and the paths of the backup plans. Accepted until the whole file is encrypted.

- **The files are not encrypted at rest.** The files of the file storage, their thumbnails and the objects of the
  buckets are plain on the data volume. Accepted until issue `#134` of [ISSUES.md](ISSUES.md) encrypts them in
  `sak-storage` (`MODEL-7`).

- **Data from before the resource ids needs v0.1.63.** Before v0.1.62 the files were kept below their sha-256, before
  v0.1.63 the objects of the buckets below `buckets/<name>`. v0.1.63 moves the files and copies the buckets to their
  resource ids (`MODEL-8`) when it starts; the releases after it no longer do, and nothing stops them from starting on
  such data, which they then do not find. Accepted: an older SAK instance is updated to v0.1.63 first, and an older
  backup is restored with v0.1.63, which is then updated.

- **The copy of the buckets that v0.1.63 left stays.** v0.1.63 kept the objects below `buckets/` on the data volume
  as the way back, and no release deletes or reports them: an object a user deleted later is still there, and a
  backup holds it. Accepted: an admin deletes `buckets/` below the data of the buckets by hand after the update.

- **A provisioning run writes the mail server password to disk.** The environment of the backend and the token of the
  events endpoint are plain files on the user's machine while the run lasts. Accepted: only the user can read the
  directory, it has a random name, lives for minutes, and a killed run's leftovers go on the next run.

- **The password can be guessed offline.** Whoever reads the cloud project (the password hash label, the public keys) or
  the server (the admin password hash) can test guesses without asking anybody. Accepted: every guess costs a strong
  argon2id, and weak passwords are refused by a strength estimate. The salt is the deployment name, not unique across
  users, because a salt to keep would be state on one machine, and two machines with the same password must manage the
  same deployment (`SAKADMIN-1`); the cost per guess keeps tables out of reach.

- **Label hashes are shortened.** A label value holds 63 characters, so hashes in labels keep 240 of their 256 bits;
  a collision would hide a change. Accepted: about one in 2^120, and one label per hash stays simple.

- **The ssh host key is in the user data of the server.** The cloud provider keeps it, and the metadata service hands
  it out; whoever reads it could impersonate the server towards sakadmin. Accepted: the firewall lets only root reach
  the metadata service, and root or the cloud project already have more than the host key gives.

- **sakadmin can read the mail server password.** It fetches the settings of a deployment with a signed request
  (`GET /api/v1/deployment`, sessions get 401) and keeps them encrypted in `~/.sak/<name>/config.json`, so a redeploy
  needs no retyping. Whoever has the deployment password can read the mail password. Accepted: the same people can
  read it on the server, and the mail account is meant for this deployment's login mails only.

- **A signed request can be relayed while fresh.** Whoever controls the DNS zone (it is in the cloud project) and
  gets a certificate for `api.<base domain>` can pass one request of sakadmin on to the backend within its two minutes,
  once. Accepted: it is the request sakadmin meant to make, and the signature holds only for the backend's own host.

- **The login links can be used up** ([#33](https://github.com/pellepelster/swiss-army-knife/issues/33)). At most 60
  links an hour go out, 5 an hour per address and client and 20 an hour per client, a client being an IPv4 address or
  an IPv6 /64; a few clients can block logins for an hour. Accepted, the issue is closed as not planned: the global
  limit keeps the server from sending spam, and sessions last 30 days.

- **The sakadmin UI gets passwords from the environment.** `SAK_PASSWORD` and `SAK_SMTP_PASSWORD` fill its password
  fields, so they cross into the web view; so does the password of the mail server that sakadmin reads from a running
  deployment. Accepted: the web view loads only sakadmin's pages under a strict content
  security policy and writes values as text; the same process holds the secrets anyway.

- **Two runs can hit one deployment at once.** Two sakadmin, on two machines or UI and command line, can deploy or
  destroy at the same time; only the server's own commands (backup, restore, update, restart of the services, reboot)
  take a lock. Accepted: a deployment has one user who starts runs by hand, every run plans first, and the next deploy
  repairs a half-done run. A lock label would stay behind after a killed run.

- **The client key passes the container engine.** sakadmin hands the private ssh key to an agent in a container and
  to the provisioning container; there it never touches disk (only `sakadmin ssh-config` writes it, `SECURITY-2`), but
  with a remote, unencrypted `DOCKER_HOST` it would cross the network. Accepted for now: sakadmin expects the local
  engine. To revisit: refuse a plain tcp engine.

- **The trusted root of sigstore is built into the desktop apps.** sakadmin and sakbackup have the trusted root of the
  crate `sigstore-verify`. An update is verified offline against the trusted root of the app that installs it, so no
  host but GitHub sees the update. If sigstore replaces its root keys, an app older than the change can no longer
  verify a new release and has to be installed again by hand; sakadmin can then also no longer verify the images. Accepted: the keys
  of the root change rarely and with notice. To revisit: fetch the trusted root through the TUF repository of
  sigstore.

- **The server checks no signature of an image.** sakadmin verifies the images and hands the server their digests, so
  the server pulls exactly the images sakadmin verified; a sakadmin that does not verify (a tag set with
  `SAK_DOCKER_IMAGE_TAG`) hands it tags. Accepted: podman reads only the older signatures of cosign, not the bundles
  of cosign 3. To revisit when podman reads them (issue `#145` of [ISSUES.md](ISSUES.md)).

- **A label can be lost while a note is saved.** If the user deletes a new label on another device in the same
  moment, the note is saved without it; if the note is deleted, the label stays without a note. Accepted: it takes
  two devices within milliseconds, and the user sees and fixes it at once.

- **A copied session works until its user signs out everywhere.** Signing out forgets the token on the device only,
  the backend keeps no list of sessions: a copied token works until it expires, its user signs out everywhere or an
  admin signs them out (`SECURITY-5`), at most 180 days from the sign-in it comes from (`SECURITY-3`). Accepted: the
  token stays on the device (encrypted with the keystore on Android) and travels only over https; signing out one
  device of many would need a list of the sessions, the first session state of the backend.

- **An action waiting for its undo is lost when Android ends the app.** A grocery check or a todo purge waits for
  its undo in memory (`UX-4.2`). Accepted: at most one tap is lost, and the list shows it on the next start.

- **Logs name a user by a short hash of the e-mail address.** Whoever guesses an address can confirm it. Accepted: the
  admin finds a user's lines with `sha256sum` alone.

- **The password of the deployment is typed into the login.** The admin signs in to the web app and the Android apps
  with the password of the deployment itself; the backend keeps only its hash (`SECURITY-1`), but whoever runs code
  in the backend or in caddy reads the password with the next login, and with it derives every key of the
  deployment. Accepted until the login has a password of its own or the server never sees it.

- **The token of a repository of restic deletes all of it.** Whoever has the token, which is on the computer of the
  user, can delete every file of the repository; the server keeps nothing of what was deleted. Accepted: deleting
  snapshots and the expiry of a backup plan (`BACKUP-8`) need deletes, and a sign-out everywhere or the delete of the
  user renews every token of the user. To revisit: the server keeps deleted files for some days, and the token of one
  repository can be replaced.

- **restic gets the proxy of the user, and sakbackup reads the snapshot list in one piece.** restic gets the
  environment of the user without the variables of restic but the four that tune it, so a proxy the user set
  (`HTTPS_PROXY`, …) also carries the traffic to the SAK instance; it sees the host, not what is sent (TLS). sakbackup
  reads all of `restic snapshots --json`, also to look up one snapshot, and the window shows the whole list at once
  (`BK-22` of the review of the backups). Accepted: a proxy behind which restic reaches the instance at all must stay,
  and the list grows only with the snapshots restic keeps, which the plans limit. To revisit: an environment of known
  variables with the proxy as an exception, and a lookup of one snapshot by its ID.

- **A user has no quota.** The file storage takes any number of files of up to 10 MiB from each user, and a user can
  not delete a file (`DM-6` of the review of the data model). The REST backend of restic takes any number of
  repositories of each user, with files of up to 512 MiB (`BK-9` of the review of the backups). On the data volume
  only `WriteGuard` keeps 2 GiB free; then the uploads of every user, of files, buckets and backups, fail with 507.
  With the S3 storage turned on, the repositories of restic have no limit at all, and the backups of a user grow the
  bill of the bucket. Accepted: the admin adds every user and knows them, and sees what each
  storage keeps (`StorageUsageService`). To revisit: a quota for each user.

- **A photographed QR code signs in.** Whoever sees the code that connects an app signs in as its user (`SECURITY-3`).
  Accepted: it is valid for 2 minutes and once, shows only on request, and the page says when an app used it.

- **The desktop apps keep the SAK addresses in a plain file.** sakbackup writes the addresses it signed in at to
  `instances.json` in its config directory, not encrypted. Accepted: it holds addresses only, never a session or a
  token, the file and its directory are for the user only (`0600`, `0700`), and an encryption would need a key in
  the keychain of the system, which not every desktop has.

- **A desktop app keeps its session token in the keychain.** sakbackup keeps the token of each deployment in the
  keychain of the system, valid for up to 30 days. On linux an unlocked Secret Service hands it to every program of
  the user. Accepted: those programs can read the sessions of the browser of the user as well, the token is never in
  a file, a sign-out deletes it, and a deployment that refuses it deletes it at the next start.
