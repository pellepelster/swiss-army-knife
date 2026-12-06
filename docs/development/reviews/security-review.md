---
title: "Review: security"
linkTitle: "Security"
description: "The security review of the whole application: the login and the sessions, the routes and the data of the backend, the S3 api and the ingress, the web app, the Android apps, sakadmin and the server it builds, and the desktop apps."
weight: 8
---

# Review: security

## Could fix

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
- `SEC-58` All four containers are uid 10000 on the host, without a user namespace: only the mounts keep caddy, the
  backend, vector and victorialogs apart, and an escape from vector or victorialogs (third party images) gets all
  data. Only the backend has a memory limit.
