use super::*;

pub(crate) async fn relink_files(pool: &SqlitePool, connection: &str) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let matches: Vec<(i64, String, i64)> = sqlx::query_as(include_str!("relink.sql"))
        .bind(connection)
        .fetch_all(&mut *tx)
        .await?;
    if !matches.is_empty() {
        sqlx::query("INSERT INTO cloud_library_pending VALUES(1) ON CONFLICT(slot) DO NOTHING")
            .execute(&mut *tx)
            .await?;
    }
    for (file, cloud_id, revision) in matches {
        sqlx::query(
            "INSERT INTO file_cloud_links(file_id,connection_id,cloud_track_id) VALUES (?,?,?)",
        )
        .bind(file)
        .bind(connection)
        .bind(cloud_id)
        .execute(&mut *tx)
        .await?;
        let baseline = serde_json::to_string(&local_metadata(&mut tx, file).await?)?;
        sqlx::query("INSERT INTO cloud_local_state(connection_id,file_id,metadata,revision) VALUES (?,?,?,?) ON CONFLICT(connection_id,file_id) DO NOTHING")
            .bind(connection).bind(file).bind(baseline).bind(revision).execute(&mut *tx).await?;
    }
    sqlx::query("DELETE FROM cloud_outbox AS o WHERE connection_id=? AND payload ->> '$.job'='upload'
        AND payload ->> '$.upload_id' IS NULL AND EXISTS (
            SELECT 1 FROM file_cloud_links l JOIN cloud_tracks t ON t.id=l.cloud_track_id AND t.connection_id=l.connection_id
            WHERE l.connection_id=o.connection_id AND l.file_id=o.payload ->> '$.file_id' AND NOT (t.document ->> '$.deleted')
        )")
        .bind(connection).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
