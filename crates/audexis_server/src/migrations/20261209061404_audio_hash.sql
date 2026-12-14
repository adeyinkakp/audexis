-- Add migration script here
CREATE INDEX cloud_tracks_audio_sha256 ON cloud_tracks (user_id, (document->>'audio_sha256'))
WHERE NOT deleted;

ALTER TABLE cloud_objects ADD COLUMN audio_hash_retry_at BIGINT DEFAULT 0;
