use super::*;
use serde_json::json;

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum EventKind {
    TrackChanged,
    PlaybackChanged,
    LibraryChanged,
}
impl EventKind {
    pub const ALL: [Self; 3] = [
        Self::TrackChanged,
        Self::PlaybackChanged,
        Self::LibraryChanged,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::TrackChanged => "trackChanged",
            Self::PlaybackChanged => "playbackChanged",
            Self::LibraryChanged => "libraryChanged",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::TrackChanged => "Read current track title, artist and album",
            Self::PlaybackChanged => "Observe playback status, position and duration",
            Self::LibraryChanged => "Observe changes to library file IDs",
        }
    }
}

impl AppServices {
    pub fn start_plugin_events(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let mut changes = self.library_files.subscribe();
        tokio::spawn(async move {
            loop {
                let payload = match changes.recv().await {
                    Ok(change) => {
                        json!({"fileIds":change.file_ids.iter().take(256).collect::<Vec<_>>(),"count":change.file_ids.len(),"artworkOnly":change.artwork_only})
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        json!({"refresh":true})
                    }
                    Err(_) => break,
                };
                let Some(services) = weak.upgrade() else {
                    break;
                };
                services.emit_plugin_event(EventKind::LibraryChanged, payload);
            }
        });
        let Some(player) = &self.player else { return };
        let mut revisions = self.plugins.subscribe();
        let mut state = player.subscribe();
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut last_track = None;
            let mut last_status = "stopped";
            let mut last_duration = 0;
            let mut anchor = (Instant::now(), 0_u64);
            let mut registered = Vec::new();
            let mut refresh = true;
            loop {
                if !refresh {
                    tokio::select! {
                        result=state.changed()=>if result.is_err(){break},
                        result=revisions.changed()=>{
                            if result.is_err(){break}
                            refresh=true;
                        }
                    }
                }
                let (id, status, position, duration) = {
                    let s = state.borrow_and_update();
                    (
                        s.path.as_ref().map(|_| s.id),
                        if s.path.is_none() {
                            "stopped"
                        } else if s.paused {
                            "paused"
                        } else {
                            "playing"
                        },
                        s.current_position,
                        s.duration,
                    )
                };
                let now = Instant::now();
                let expected = if last_status == "playing" {
                    anchor
                        .1
                        .saturating_add(now.duration_since(anchor.0).as_millis() as u64)
                } else {
                    anchor.1
                };
                let changed = id != last_track
                    || status != last_status
                    || duration != last_duration
                    || (id.is_some()
                        && position.abs_diff(expected) > if status == "paused" { 0 } else { 500 });
                if !refresh && !changed {
                    continue;
                }
                let Some(services) = weak.upgrade() else {
                    break;
                };
                let sampled_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                let active = services.plugins.active();
                let needs_track = |p: &TrackPlugin| {
                    p.events.contains(&EventKind::TrackChanged)
                        && (id != last_track || !registered.contains(&p.key))
                };
                if active.iter().any(|p| needs_track(p)) {
                    let mut data = json!({"id":id});
                    if let Some(id) = id
                        && let Ok(Some(info)) = services.db.track_display(id).await
                    {
                        data = json!({"id":id,"title":info.title,"artist":info.artist,"album":info.album});
                    }
                    for plugin in active.iter().filter(|p| needs_track(p)) {
                        plugin.event(EventKind::TrackChanged, data.clone());
                    }
                }
                for plugin in &active {
                    if plugin.events.contains(&EventKind::PlaybackChanged)
                        && (changed || !registered.contains(&plugin.key))
                    {
                        plugin.event(
                            EventKind::PlaybackChanged,
                            json!({
                                "status":status, "positionMs":position, "durationMs":duration,
                                "sampledAtMs":sampled_at
                            }),
                        );
                    }
                }
                registered = active.iter().map(|p| p.key).collect();
                if changed {
                    anchor = (now, position);
                    last_duration = duration;
                }
                last_track = id;
                last_status = status;
                refresh = false;
            }
        });
    }

    fn emit_plugin_event(&self, kind: EventKind, data: serde_json::Value) {
        for plugin in self
            .plugins
            .active()
            .into_iter()
            .filter(|p| p.events.contains(&kind))
        {
            plugin.event(kind, data.clone());
        }
    }
}

impl TrackPlugin {
    fn event(&self, kind: EventKind, data: serde_json::Value) {
        let request = Request {
            tools: ToolPaths {
                live: Some(self.live.clone()),
                ..Default::default()
            },
            invocation: Invocation::Event(kind, data),
            reply: None,
        };
        if self.requests.try_send(request).is_err() {
            tracing::warn!(plugin=%self.id,event=kind.name(),"Plugin queue full or stopped");
        }
    }
}
