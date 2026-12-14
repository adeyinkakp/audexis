use crate::services::AppServices;
use audexis_audio::{PlaybackState, PlayerCmd, PlayerHandle, QueueInfo};
use audexis_core::database::songs::SongQuery;
use freya::prelude::*;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum PlaybackPanelView {
    Queue,
    Lyrics,
}

#[derive(Clone)]
pub struct Playback {
    pub expanded: State<bool>,
    pub state: State<PlaybackState>,
    pub queue: State<QueueInfo>,
    pub panel: State<Option<PlaybackPanelView>>,
    pub error: State<Option<String>>,
    pub cloud_track: State<Option<(String, audexis_core::cloud_sync::protocol::Track)>>,
    player: Option<PlayerHandle>,
    library_request: State<Option<(u64, SongQuery, i64)>>,
}
impl Playback {
    pub fn play_library(&self, query: SongQuery, selected_id: i64) {
        let mut request = self.library_request;
        let generation = request
            .peek()
            .as_ref()
            .map_or(0, |(n, _, _)| n.wrapping_add(1));
        request.set(Some((generation, query, selected_id)));
    }

    pub fn toggle_panel(&self, view: PlaybackPanelView) {
        let mut panel = self.panel;
        let next = if *panel.peek() == Some(view) {
            None
        } else {
            Some(view)
        };
        panel.set(next);
    }
    pub fn available(&self) -> bool {
        self.player.is_some()
    }
    pub fn snapshot(&self) -> PlaybackState {
        self.state.read().clone()
    }
    pub fn send(&self, command: PlayerCmd) {
        let mut request = self.library_request;
        request.set_if_modified(None);
        let result = self
            .player
            .as_ref()
            .ok_or_else(|| "Audio is unavailable".to_string())
            .and_then(|player| player.send(command));
        let mut error = self.error;
        error.set(result.err());
    }
}
pub fn use_playback() -> Playback {
    use_consume::<Playback>()
}

pub(super) fn provide_playback(services: Arc<AppServices>) {
    let initial = services
        .player
        .as_ref()
        .map(|p| p.subscribe().borrow().clone())
        .unwrap_or_else(|| PlaybackState {
            error: services.audio_error.clone(),
            ..Default::default()
        });
    let mut state = use_state(move || initial);
    let error = use_state(|| None);
    let cloud_track = use_state(|| None::<(String, audexis_core::cloud_sync::protocol::Track)>);
    let panel = use_state(|| None);
    let mut expanded = use_state(|| false);
    use_future(move || async move {
        let mut requests = expanded_requests().subscribe();
        while requests.changed().await.is_ok() {
            expanded.set(true);
        }
    });
    let mut queue = use_state(|| {
        services
            .player
            .as_ref()
            .map(|p| p.subscribe_queue().borrow().clone())
            .unwrap_or_default()
    });
    let queue_player = services.player.clone();
    use_future(move || {
        let player = queue_player.clone();
        async move {
            if let Some(player) = player {
                let mut receiver = player.subscribe_queue();
                queue.set(receiver.borrow_and_update().clone());
                while receiver.changed().await.is_ok() {
                    queue.set(receiver.borrow_and_update().clone());
                }
            }
        }
    });
    let library_request = use_state(|| None::<(u64, SongQuery, i64)>);
    let db = services.db.clone();
    let query_player = services.player.clone();
    let runtime = use_consume::<tokio::runtime::Handle>();
    let mut query_error = error;
    let mut library_loader = use_hook(move || {
        FutureTask::create(move || {
            let request = library_request.peek().clone();
            let db = db.clone();
            let player = query_player.clone();
            let runtime = runtime.clone();
            async move {
                let Some((_, query, selected)) = request.clone() else {
                    return;
                };
                let task = runtime.spawn(async move { db.songs_queue(&query, selected).await });
                let _abort = AbortLibraryLoad(task.abort_handle());
                let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
                if *library_request.peek() != request {
                    return;
                }
                let result = result.and_then(|selection| {
                    let player = player
                        .as_ref()
                        .ok_or_else(|| "Audio is unavailable".to_string())?;
                    player.send(PlayerCmd::LoadAt {
                        tracks: selection
                            .tracks
                            .into_iter()
                            .map(|track| audexis_audio::queue_track::UnresolvedTrack {
                                id: track.id,
                                path: track.path,
                                occurrence: None,
                            })
                            .collect(),
                        index: selection.index,
                    })
                });
                query_error.set(result.err());
            }
        })
    });
    use_side_effect(move || {
        let request = library_request.read().clone();
        library_loader.cancel();
        if request.is_some() {
            library_loader.start();
        }
    });
    let player = services.player.clone();
    let controls_runtime = use_consume::<tokio::runtime::Handle>();
    let metadata_key = (
        state.read().id,
        state.read().path.clone(),
        state.read().duration,
        cloud_track.read().clone(),
    );
    let source = use_reactive(&metadata_key);
    let controls = services.clone();
    let mut metadata_task = use_hook(move || {
        FutureTask::create(move || {
            let (id, path, duration, cloud) = source.peek().clone();
            let services = controls.clone();
            let runtime = controls_runtime.clone();
            async move {
                let path = path?;
                let player = services.player.clone()?;
                let current = || {
                    let receiver = player.subscribe();
                    let snapshot = receiver.borrow();
                    snapshot.id == id && snapshot.path.as_ref() == Some(&path)
                };
                let (title, artist, album) =
                    if let Some((_, track)) = cloud.filter(|(p, _)| p == &path) {
                        (
                            track.title(),
                            track.artist(),
                            track
                                .metadata
                                .tags
                                .get("album")
                                .and_then(|v| v.first())
                                .cloned(),
                        )
                    } else {
                        let db = services.db.clone();
                        let info = runtime
                            .spawn(async move { db.track_display(id).await })
                            .await
                            .ok()?
                            .ok()??;
                        (info.title, info.artist, Some(info.album))
                    };
                if !current() {
                    return None;
                }
                let mut metadata = audexis_audio::PartialMetadata {
                    title: Some(title),
                    artist: Some(artist),
                    album,
                    cover_url: None,
                    duration: Some(duration),
                };
                let _ = player.send(PlayerCmd::UpdateControlsMetadata {
                    metadata: metadata.clone(),
                });
                let task = runtime.spawn(controls_cover(services, id, path.clone()));
                let _abort = AbortLibraryLoad(task.abort_handle());
                let cover = match task.await {
                    Ok(Ok(cover)) => cover?,
                    Ok(Err(error)) => {
                        tracing::warn!(file_id=id, %error, "Could not prepare media controls artwork");
                        return None;
                    }
                    Err(_) => return None,
                };
                if !current() {
                    return None;
                }
                metadata.cover_url = Some(cover_url(&cover)?);
                let _ = player.send(PlayerCmd::UpdateControlsMetadata { metadata });
                Some(cover)
            }
        })
    });
    use_side_effect_with_deps(&metadata_key, move |_| {
        metadata_task.cancel();
        metadata_task.start();
    });
    use_provide_context(move || Playback {
        expanded,
        state,
        queue,
        panel,
        error,
        cloud_track,
        player,
        library_request,
    });
    use_future(move || {
        let player = services.player.clone();
        async move {
            if let Some(player) = player {
                let mut receiver = player.subscribe();
                state.set(receiver.borrow_and_update().clone());
                while receiver.changed().await.is_ok() {
                    state.set(receiver.borrow_and_update().clone());
                }
            }
        }
    });
}

async fn controls_cover(
    services: Arc<AppServices>,
    id: i64,
    path: String,
) -> Result<Option<tempfile::TempPath>, String> {
    if path.starts_with("cloud-library://") {
        let context = services.cloud_context()?;
        context
            .ensure_library_artwork(id, &path)
            .await
            .map_err(|e| e.to_string())?;
        services.artwork.invalidate_source(id, &path).await;
    }
    let Some(art) = services.artwork.load(id, path).await? else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut file = tempfile::Builder::new()
            .prefix("audexis-cover-")
            .suffix(".png")
            .tempfile()?;
        file.write_all(&art.bytes)?;
        Ok::<_, std::io::Error>(Some(file.into_temp_path()))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "windows"))]
fn cover_url(path: &std::path::Path) -> Option<String> {
    reqwest::Url::from_file_path(path).ok().map(Into::into)
}

#[cfg(target_os = "windows")]
fn cover_url(path: &std::path::Path) -> Option<String> {
    Some(format!("file://{}", path.to_str()?))
}

struct AbortLibraryLoad(tokio::task::AbortHandle);
impl Drop for AbortLibraryLoad {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn expanded_requests() -> &'static tokio::sync::watch::Sender<u64> {
    static REQUESTS: std::sync::OnceLock<tokio::sync::watch::Sender<u64>> =
        std::sync::OnceLock::new();
    REQUESTS.get_or_init(|| tokio::sync::watch::channel(0).0)
}
pub(crate) fn request_expanded_player() {
    expanded_requests().send_modify(|revision| *revision = revision.wrapping_add(1));
}
