-- Add migration script here
ALTER TABLE files ADD COLUMN audio_sha256 TEXT;
