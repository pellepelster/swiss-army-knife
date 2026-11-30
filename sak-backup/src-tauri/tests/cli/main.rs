//! the command line of sakbackup against a backend of this machine and its restic (TEST-2, an
//! integration test: it needs `./gradlew :sak-backend:installDist`, java and restic): a backup plan
//! of a folder into the first repository of the user (BACKUP-7) or a new one, its run, and the
//! folder restored where it was, after it was removed or changed, or into another folder

mod integration;
