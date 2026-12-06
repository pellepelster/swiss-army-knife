-- the computer a backup plan belongs to, by its machine id: a hash of the id of the system that the
-- app makes, so two computers of the same host name are told apart (BK-12). A plan made before has
-- none and belongs to no computer
ALTER TABLE restic_backup_plans ADD COLUMN machine TEXT NOT NULL DEFAULT '';
