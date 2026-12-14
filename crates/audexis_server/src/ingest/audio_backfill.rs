use super::*;

pub(super) async fn backfill_one(state: &AppState) -> Result<()> {
    let row: Option<(String, String, i64)> = sqlx::query_as(
        "UPDATE cloud_objects SET audio_hash_retry_at=extract(epoch FROM now())::bigint+3600
         WHERE sha256=(SELECT o.sha256 FROM cloud_objects o
             WHERE o.audio_hash_retry_at <= extract(epoch FROM now())::bigint AND EXISTS (
                 SELECT 1 FROM cloud_tracks t WHERE t.object_hash=o.sha256 AND NOT t.deleted
                 AND t.document->>'audio_sha256' IS NULL)
             ORDER BY o.audio_hash_retry_at,o.sha256 LIMIT 1 FOR UPDATE SKIP LOCKED)
         RETURNING sha256,object_key,size",
    )
    .fetch_optional(&state.db)
    .await?;
    let Some((object_hash, key, size)) = row else {
        return Ok(());
    };
    let temp =
        TempFile(std::env::temp_dir().join(format!("audexis-hash-{}", uuid::Uuid::new_v4())));
    let path = match state.storage.path(&key) {
        Ok(path) => path,
        Err(_) => {
            state
                .storage
                .download(&state.client, &key, &temp.0, size)
                .await?;
            temp.0.clone()
        }
    };
    let expected = object_hash.clone();
    let hash = tokio::task::spawn_blocking(move || -> Result<_> {
        let mut digest = Sha256::new();
        std::io::copy(&mut std::fs::File::open(&path)?, &mut digest)?;
        if format!("{:x}", digest.finalize()) != expected {
            return Err(Error::bad("Stored audio checksum mismatch"));
        }
        Ok(audexis_core::audio_hash::audio_sha256(&path))
    })
    .await
    .map_err(|_| Error::bad("Audio hash worker stopped"))??;
    let mut tx = state.db.begin().await?;
    if let Some(hash) = hash {
        let owners: Vec<String> = sqlx::query_scalar("SELECT DISTINCT user_id FROM cloud_tracks
            WHERE object_hash=$1 AND NOT deleted AND document->>'audio_sha256' IS NULL ORDER BY user_id")
            .bind(&object_hash).fetch_all(&mut *tx).await?;
        for user in owners {
            db::lock_account(&mut tx, &user).await?;
            let docs: Vec<serde_json::Value> = sqlx::query_scalar("SELECT document FROM cloud_tracks
                WHERE user_id=$1 AND object_hash=$2 AND NOT deleted AND document->>'audio_sha256' IS NULL FOR UPDATE")
                .bind(&user).bind(&object_hash).fetch_all(&mut *tx).await?;
            for doc in docs {
                let mut track: Track = serde_json::from_value(doc)?;
                track.audio_sha256 = Some(hash.clone());
                sqlx::query("UPDATE cloud_tracks SET document=$1 WHERE id=$2")
                    .bind(serde_json::to_value(&track)?)
                    .bind(&track.id)
                    .execute(&mut *tx)
                    .await?;
                db::change(&mut tx, &user, &ChangeValue::Track(track)).await?;
            }
        }
    } else {
        sqlx::query("UPDATE cloud_objects SET audio_hash_retry_at=NULL WHERE sha256=$1")
            .bind(object_hash)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
