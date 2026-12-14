WITH remote AS MATERIALIZED (
    SELECT id, revision,
        document ->> '$.sha256' AS hash, document ->> '$.audio_sha256' AS audio_hash, document ->> '$.size' AS size,
        document ->> '$.format' AS format, document ->> '$.duration_ms' AS duration,
        lower(trim(document ->> '$.metadata.tags.title[0]')) AS title,
        lower(trim(document ->> '$.metadata.tags.artist[0]')) AS artist,
        lower(trim(document ->> '$.metadata.tags.album[0]')) AS album,
        nullif(lower(trim(document ->> '$.metadata.tags.isrc[0]')), '') AS isrc
    FROM cloud_tracks WHERE connection_id = ?1 AND NOT (document ->> '$.deleted') AND EXISTS (SELECT 1 FROM local)
), local AS MATERIALIZED (
    SELECT f.id, f.hash, f.audio_sha256 AS audio_hash, f.size, f.format, f.duration_ms AS duration,
        max(CASE m.key WHEN 'title' THEN lower(trim(m.value)) END) AS title,
        max(CASE m.key WHEN 'artist' THEN lower(trim(m.value)) END) AS artist,
        max(CASE m.key WHEN 'album' THEN lower(trim(m.value)) END) AS album,
        nullif(max(CASE m.key WHEN 'isrc' THEN lower(trim(m.value)) END), '') AS isrc
    FROM files f LEFT JOIN metadata_texts m ON m.file_id = f.id AND m.ord = 0
        AND m.key IN ('title','artist','album','isrc')
    WHERE f.cloud_connection_id IS NULL AND f.missing_since IS NULL AND f.status = 'ok'
        AND f.metadata_status = 'ok' AND length(f.hash) = 64 AND f.size > 0
        AND NOT EXISTS (SELECT 1 FROM file_cloud_links l WHERE l.connection_id = ?1 AND l.file_id = f.id)
    GROUP BY f.id
), exact AS (
    SELECT l.id AS file_id, min(r.id) AS cloud_id FROM local l
    JOIN remote r ON r.hash = l.hash AND r.size = l.size GROUP BY l.id
), audio AS (
    SELECT l.id AS file_id, min(r.id) AS cloud_id FROM local l
    JOIN remote r ON r.audio_hash = l.audio_hash WHERE length(l.audio_hash) = 64
        AND NOT EXISTS (SELECT 1 FROM exact WHERE exact.file_id = l.id)
    GROUP BY l.id
), matches AS (
    SELECT * FROM exact UNION ALL SELECT * FROM audio
    UNION ALL
    SELECT l.id, min(r.id) FROM local l JOIN remote r
        ON r.title = l.title AND r.artist = l.artist AND r.album = l.album
        AND r.duration = l.duration AND r.format = l.format
        AND (l.isrc IS NULL OR r.isrc IS NULL OR l.isrc = r.isrc)
    WHERE (r.audio_hash IS NULL OR l.audio_hash IS NULL)
        AND NOT EXISTS (SELECT 1 FROM audio WHERE audio.file_id = l.id)
        AND l.title <> '' AND l.artist <> '' AND l.album <> '' AND l.format <> '' AND l.duration > 0
        AND NOT EXISTS (SELECT 1 FROM exact WHERE exact.file_id = l.id)
    GROUP BY l.id HAVING count(*) = 1
)
SELECT file_id, cloud_id, revision FROM matches JOIN remote ON remote.id = matches.cloud_id
