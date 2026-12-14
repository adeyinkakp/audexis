use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::Serialize;

use super::Database;
use crate::file_watcher::FileWatcher;
use crate::library_files::LibraryFiles;
use crate::tag_manager::tag_backend::{DefaultBackend, TagBackend};

#[derive(Clone, Debug, PartialEq, Serialize, sqlx::FromRow)]
pub struct MissingFile {
    pub id: i64,
    pub path: String,
    pub file_name: String,
    pub missing_since: i64,
    pub title: String,
    pub artist: String,
}

pub async fn get_missing_files(db: &Database) -> Result<Vec<MissingFile>, String> {
    sqlx::query_as::<_, MissingFile>(
        "SELECT f.id, f.path, f.file_name, f.missing_since,
                COALESCE((SELECT value FROM metadata_texts WHERE file_id=f.id AND key='title' ORDER BY ord LIMIT 1), '') AS title,
                COALESCE((SELECT value FROM metadata_texts WHERE file_id=f.id AND key='artist' ORDER BY ord LIMIT 1), '') AS artist
         FROM files f
         WHERE f.cloud_connection_id IS NULL AND f.missing_since IS NOT NULL
         ORDER BY f.missing_since DESC, f.id",
    )
    .fetch_all(&db.pool)
    .await
    .map_err(|error| error.to_string())
}

pub async fn delete_missing_file(
    reporter: &LibraryFiles,
    db: &Database,
    file_id: i64,
) -> Result<(), String> {
    if delete_missing_files(reporter, db, &[file_id]).await? == 0 {
        return Err("Missing file record was not found".into());
    }
    Ok(())
}

pub async fn delete_missing_files(
    reporter: &LibraryFiles,
    db: &Database,
    ids: &[i64],
) -> Result<usize, String> {
    let deleted = sqlx::query_scalar::<_, i64>(
        "DELETE FROM files WHERE id IN (SELECT value FROM json_each(?))
         AND cloud_connection_id IS NULL AND missing_since IS NOT NULL RETURNING id",
    )
    .bind(serde_json::json!(ids).to_string())
    .fetch_all(&db.pool)
    .await
    .map_err(|error| error.to_string())?;
    let count = deleted.len();
    reporter.reconcile(HashMap::new(), deleted.clone());
    reporter.publish_changed(deleted);
    Ok(count)
}

pub async fn locate_missing_files(
    db: &Database,
    ids: &[i64],
    folder: PathBuf,
) -> Result<Vec<(i64, PathBuf)>, String> {
    let records: Vec<(i64, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT id,file_name,size,hash FROM files WHERE id IN (SELECT value FROM json_each(?))
         AND cloud_connection_id IS NULL AND missing_since IS NOT NULL",
    )
    .bind(serde_json::json!(ids).to_string())
    .fetch_all(&db.pool)
    .await
    .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || scan_folder(records, folder))
        .await
        .map_err(|e| e.to_string())?
}

fn scan_folder(
    records: Vec<(i64, String, i64, Option<String>)>,
    folder: PathBuf,
) -> Result<Vec<(i64, PathBuf)>, String> {
    let mut hashes = HashMap::<(i64, String), Vec<i64>>::new();
    let mut names = HashMap::<String, Vec<(i64, i64)>>::new();
    let mut sizes = HashSet::new();
    for (id, name, size, hash) in records {
        if let Some(hash) = hash.filter(|hash| hash.len() == 64 && size > 0) {
            sizes.insert(size);
            hashes.entry((size, hash)).or_default().push(id);
        } else {
            names
                .entry(name.to_lowercase())
                .or_default()
                .push((id, size));
        }
    }
    let mut candidates = HashMap::<i64, Vec<PathBuf>>::new();
    let mut claimed = HashMap::<PathBuf, usize>::new();
    for entry in walkdir::WalkDir::new(folder) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if error.depth() == 0 => return Err(error.to_string()),
            Err(error) => {
                tracing::warn!(%error, "Skipping unreadable entry in missing file scan");
                continue;
            }
        };
        if !entry.file_type().is_file() || !crate::file_watcher::is_audio_file(entry.path()) {
            continue;
        }
        let size = match entry.metadata() {
            Ok(metadata) => metadata.len() as i64,
            Err(error) => {
                tracing::warn!(path=%entry.path().display(), %error, "Skipping unreadable audio file");
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let mut matches = Vec::new();
        if sizes.contains(&size) {
            match crate::file_watcher::sha256_file(entry.path()) {
                Ok(hash) => {
                    if let Some(ids) = hashes.get(&(size, hash)) {
                        matches.extend_from_slice(ids);
                    }
                }
                Err(error) => {
                    tracing::warn!(path=%entry.path().display(),%error,"Could not check missing file");
                    continue;
                }
            }
        }
        if let Some(records) = names.get(&name) {
            matches.extend(
                records
                    .iter()
                    .filter(|(_, expected)| *expected == 0 || *expected == size)
                    .map(|(id, _)| *id),
            );
        }
        if !matches.is_empty() {
            claimed.insert(entry.path().to_owned(), matches.len());
            for id in matches {
                candidates
                    .entry(id)
                    .or_default()
                    .push(entry.path().to_owned());
            }
        }
    }
    Ok(candidates
        .into_iter()
        .filter_map(|(id, mut paths)| {
            if paths.len() != 1 {
                return None;
            }
            let path = paths.pop()?;
            (claimed.get(&path) == Some(&1)).then_some((id, path))
        })
        .collect())
}

pub async fn relink_missing_file(
    reporter: &LibraryFiles,
    db: &Database,
    file_id: i64,
    path: PathBuf,
) -> Result<Option<String>, String> {
    if !crate::file_watcher::is_audio_file(&path) {
        return Err("Select a supported audio file".into());
    }
    let metadata = crate::library_files::metadata(&path).map_err(|error| error.to_string())?;
    let path_string = path.to_string_lossy().to_string();
    let read_path = PathBuf::from(&path_string);
    let parsed = tokio::task::spawn_blocking(move || DefaultBackend::new().read(&read_path))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("Could not read selected file: {error:?}"))?;

    let mut tx = db
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| error.to_string())?;
    let existing_id = sqlx::query_scalar::<_, i64>("SELECT id FROM files WHERE path = ?1")
        .bind(&path_string)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;

    let is_missing = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM files WHERE id = ?1 AND cloud_connection_id IS NULL AND missing_since IS NOT NULL",
    )
    .bind(file_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| error.to_string())?
        > 0;
    if !is_missing {
        return Err("Missing file record was not found".into());
    }

    let merged_id = existing_id.filter(|id| *id != file_id);
    if let Some(other_id) = merged_id {
        sqlx::query(
            "INSERT INTO media_info (file_id, plays, loved)
             SELECT ?1, plays, loved FROM media_info WHERE file_id=?2
             ON CONFLICT(file_id) DO UPDATE SET
               plays = media_info.plays + excluded.plays,
               loved = media_info.loved OR excluded.loved",
        )
        .bind(file_id)
        .bind(other_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
        sqlx::query("UPDATE playlist_tracks SET file_id=?1 WHERE file_id=?2")
            .bind(file_id)
            .bind(other_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| error.to_string())?;
        sqlx::query("UPDATE counted_plays SET file_id=?1 WHERE file_id=?2")
            .bind(file_id)
            .bind(other_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| error.to_string())?;
        sqlx::query("UPDATE listening_history SET file_id=?1 WHERE file_id=?2")
            .bind(file_id)
            .bind(other_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| error.to_string())?;
        sqlx::query(
            "INSERT INTO listening_time_daily (file_id, source_playlist_id, day, heard_us)
             SELECT ?1, source_playlist_id, day, heard_us FROM listening_time_daily WHERE file_id=?2
             ON CONFLICT(file_id, source_playlist_id, day) DO UPDATE SET
               heard_us = listening_time_daily.heard_us + excluded.heard_us",
        )
        .bind(file_id)
        .bind(other_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
        sqlx::query("DELETE FROM files WHERE id=?1")
            .bind(other_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| error.to_string())?;
    }

    let modified_at = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    sqlx::query(
        "UPDATE files SET path=?1, file_name=?2, size=?3, modified_at=?4,
         status='pending', metadata_status='ok', missing_since=NULL, hash=NULL WHERE id=?5",
    )
    .bind(&path_string)
    .bind(file_name)
    .bind(metadata.len() as i64)
    .bind(modified_at)
    .bind(file_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| error.to_string())?;
    tx.commit().await.map_err(|error| error.to_string())?;

    FileWatcher::store_metadata(&db.pool, file_id, &parsed)
        .await
        .map_err(|error| format!("Could not rebuild metadata: {error:?}"))?;

    let mut missing_ids = HashSet::new();
    if let Some(other_id) = merged_id {
        missing_ids.insert(other_id);
    }
    reporter.reconcile(
        HashMap::from([(file_id, path_string.clone())]),
        missing_ids.into_iter().collect(),
    );
    let mut changed = vec![file_id];
    if let Some(other_id) = merged_id {
        changed.push(other_id);
    }
    reporter.publish_changed(changed);
    Ok(Some(path_string))
}
