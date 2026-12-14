use super::{WatcherContext, WatcherError, events::TaskGuard, get_library_roots, saved_edits};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

fn folder(tag: &str) -> Option<String> {
    let safe: String = tag
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let safe = safe.trim_matches(['.', ' ']);
    if safe.is_empty() {
        return None;
    }
    let mut end = safe.len().min(180);
    while !safe.is_char_boundary(end) {
        end -= 1;
    }
    Some(safe[..end].trim_end_matches(['.', ' ']).to_owned())
}

#[derive(sqlx::FromRow)]
struct Song {
    id: i64,
    path: String,
    artist: String,
    album: String,
    disc: Option<String>,
}

impl Song {
    fn destination(&self, roots: &[PathBuf]) -> Option<(PathBuf, PathBuf)> {
        let source = Path::new(&self.path);
        let root = roots
            .iter()
            .filter(|root| source.starts_with(root))
            .max_by_key(|root| root.components().count())?;
        let mut dest = root.join(folder(&self.artist)?).join(folder(&self.album)?);
        if let Some(disc) = self
            .disc
            .as_deref()
            .and_then(|tag| tag.split('/').next())
            .and_then(|n| n.trim().parse::<u32>().ok())
            .filter(|n| *n > 0)
        {
            dest.push(format!("Disc {disc}"));
        }
        dest.push(source.file_name()?);
        if dest == source {
            return None;
        }

        if same_file::is_same_file(source.parent()?, dest.parent()?).unwrap_or(false) {
            return None;
        }
        Some((root.clone(), dest))
    }
}

fn link_song(root: &Path, source: &Path, dest: &Path) -> io::Result<()> {
    let real_root = root.canonicalize()?;
    if !source.symlink_metadata()?.is_file() || !source.canonicalize()?.starts_with(&real_root) {
        return Err(io::Error::other(
            "Source is outside its library folder or is a link",
        ));
    }
    let mut parent = root.to_owned();
    for part in dest
        .parent()
        .unwrap()
        .strip_prefix(root)
        .unwrap()
        .components()
    {
        parent.push(part);
        match fs::create_dir(&parent) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            other => other?,
        }
        if !parent.symlink_metadata()?.is_dir() || !parent.canonicalize()?.starts_with(&real_root) {
            return Err(io::Error::other("Unsafe destination folder"));
        }
    }
    fs::hard_link(source, dest)
}

async fn move_song(
    context: &WatcherContext,
    song: &Song,
    root: &Path,
    dest: &Path,
    updates: &mut HashMap<i64, String>,
) -> Result<(), WatcherError> {
    let mut tx = context.db.pool.begin_with("BEGIN IMMEDIATE").await?;
    let path = dest.to_string_lossy().into_owned();
    let changed =
        sqlx::query("UPDATE files SET path=? WHERE id=? AND path=? AND missing_since IS NULL")
            .bind(&path)
            .bind(song.id)
            .bind(&song.path)
            .execute(&mut *tx)
            .await
            .map_err(|err| {
                if err
                    .as_database_error()
                    .is_some_and(|e| e.is_unique_violation())
                {
                    WatcherError::Unknown(
                        "Another library track already uses the destination path".into(),
                    )
                } else {
                    err.into()
                }
            })?;
    if changed.rows_affected() == 0 {
        return Ok(());
    }
    let source = Path::new(&song.path);
    let stamp = saved_edits::Stamp::read(source)
        .ok_or_else(|| WatcherError::Unknown("Cannot inspect the original file".into()))?;
    link_song(root, source, dest)
        .map_err(|e| WatcherError::Unknown(format!("Could not create destination. {e}")))?;
    if let Err(error) = tx.commit().await {
        if saved_edits::Stamp::read(dest).as_ref() == Some(&stamp)
            && saved_edits::Stamp::read(source).as_ref() == Some(&stamp)
        {
            let _ = fs::remove_file(dest);
        }
        return Err(error.into());
    }
    if let Ok(mut moves) = context.recent_moves.lock() {
        moves.put(source.to_owned(), (song.id, std::time::Instant::now()));
    }
    updates.insert(song.id, path);
    if saved_edits::Stamp::read(source).as_ref() != Some(&stamp)
        || saved_edits::Stamp::read(dest).as_ref() != Some(&stamp)
    {
        return Err(WatcherError::Unknown(
            "File changed during move. Both paths were kept.".into(),
        ));
    }
    fs::remove_file(source).map_err(|e| {
        WatcherError::Unknown(format!(
            "Destination created, but removing the original failed. {e}"
        ))
    })?;
    saved_edits::remember(dest, Some(stamp));
    Ok(())
}

pub(super) async fn organize(
    context: &WatcherContext,
    ids: Option<&[i64]>,
) -> Result<(), WatcherError> {
    if !context.organize.load(Ordering::Acquire) || ids.is_some_and(<[i64]>::is_empty) {
        return Ok(());
    }
    let roots: Vec<_> = get_library_roots(&context.db.pool)
        .await?
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let ids = ids.map(|values| serde_json::json!(values).to_string());
    let songs: Vec<Song> = sqlx::query_as(
        "SELECT f.id,f.path,artist.value AS artist,album.value AS album,disc.value AS disc
         FROM files f
         JOIN metadata_texts artist ON artist.file_id=f.id AND artist.key='artist' AND artist.ord=0
         JOIN metadata_texts album ON album.file_id=f.id AND album.key='album' AND album.ord=0
         LEFT JOIN metadata_texts disc ON disc.file_id=f.id AND disc.key='discnumber' AND disc.ord=0
         WHERE f.cloud_connection_id IS NULL AND f.missing_since IS NULL AND f.status='ok'
            AND f.metadata_status='ok' AND (?1 IS NULL OR f.id IN (SELECT value FROM json_each(?1)))
         ORDER BY f.id",
    )
    .bind(ids)
    .fetch_all(&context.db.pool)
    .await?;
    let moves: Vec<_> = songs
        .iter()
        .filter_map(|s| s.destination(&roots).map(|(r, d)| (s, r, d)))
        .collect();
    context.status.send_modify(|s| {
        if s.error
            .as_deref()
            .is_some_and(|message| message.starts_with("Could not organize "))
        {
            s.error = None;
        }
    });
    if moves.is_empty() {
        return Ok(());
    }
    let total = moves.len() as u64;
    let task = TaskGuard::start(context, "organize", "Organizing music", Some(total));
    let mut updates = HashMap::new();
    let mut failed = 0;
    let mut processed = 0;
    for (index, (song, root, dest)) in moves.into_iter().enumerate() {
        if !context.organize.load(Ordering::Acquire) {
            break;
        }
        if let Err(error) = move_song(context, song, &root, &dest, &mut updates).await {
            tracing::warn!(
                path = %song.path,
                destination = %dest.display(),
                %error,
                "Could not organize {}",
                dest.file_name().unwrap_or_default().to_string_lossy()
            );
            failed += 1;
        }
        if updates.len() >= 64 {
            publish_moves(context, std::mem::take(&mut updates));
        }
        processed = index as u64 + 1;
        task.update(processed, Some(total), None);
    }
    publish_moves(context, updates);
    if failed > 0 {
        return Err(WatcherError::Unknown(format!(
            "Could not organize {failed} tracks. See Settings → Logs for details."
        )));
    }
    tracing::info!(processed, total, "Finished organizing music");
    task.complete("Finished organizing music".into());
    Ok(())
}

fn publish_moves(context: &WatcherContext, updates: HashMap<i64, String>) {
    if updates.is_empty() {
        return;
    }
    let ids = updates.keys().copied().collect();
    context.files.reconcile(updates, Vec::new());
    context.files.publish_changed(ids);
}
