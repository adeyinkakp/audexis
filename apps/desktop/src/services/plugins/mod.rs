mod bridge;
mod events;
mod ipc;
pub mod store;
pub use events::EventKind;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use store::Values;
mod network;
pub mod provider;
use provider::{MediaTrack, Provider};
pub mod page;
use super::{AppServices, media_tools::Tool};
use page::{PageEvent, PageNode};

#[derive(Default)]
struct ToolPaths {
    live: Option<Arc<AtomicBool>>,
    library_root: Option<String>,
    yt_dlp: Option<String>,
    ffmpeg: Option<String>,
}

use rquickjs::{CatchResultExt, Context, FromJs, Function, Object, Runtime, function::This};
use serde::Deserialize;
use std::{
    cell::Cell,
    fs, io,
    path::Path,
    rc::Rc,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const TIME_LIMIT: Duration = Duration::from_millis(250);

#[derive(Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    pub description: String,
    pub version: String,
    apiversion: u32,
    pub id: String,
    #[serde(default)]
    pub requires: Vec<Tool>,
    permissions: network::Permissions,
    #[serde(default)]
    pub settings: Vec<store::Setting>,
}

fn validate_manifest(source: &str) -> Result<Manifest, String> {
    let manifest: Manifest = serde_json::from_str(source).map_err(|e| e.to_string())?;
    for (field, value) in [
        ("name", &manifest.name),
        ("description", &manifest.description),
        ("version", &manifest.version),
        ("id", &manifest.id),
    ] {
        if value.trim().is_empty() {
            return Err(format!("{field} must be a non-empty string"));
        }
    }
    if manifest.apiversion != 1 {
        return Err(format!("unsupported apiversion {}", manifest.apiversion));
    }
    manifest.permissions.validate()?;
    Ok(manifest)
}

impl Manifest {
    pub fn access(&self) -> Vec<String> {
        let p = &self.permissions;
        let mut lines = vec![];
        for origin in &p.fetch {
            lines.push(format!("Read from {origin}"));
        }
        for origin in &p.download {
            lines.push(format!("Download files from {origin}"));
        }
        for provider in p.providers() {
            lines.push(format!("Search and download from {}", provider.label()));
        }
        for event in &p.events {
            lines.push(event.description().into());
        }
        for name in &p.ipc {
            lines.push(format!("Read and write local IPC endpoint {name}"));
        }
        if p.notifications {
            lines.push("Show in-app notifications".into());
        }
        for tool in &self.requires {
            lines.push(format!("Requires {}", tool.name()));
        }
        lines
    }
}

#[derive(Clone, Deserialize, PartialEq)]
pub struct SearchResult {
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub soundcloud_id: Option<u64>,
    pub media: Option<MediaTrack>,
}

enum Invocation {
    Timer,
    Event(EventKind, serde_json::Value),
    Track { title: String, artist: String },
    Search(PageEvent),
}

struct Request {
    tools: ToolPaths,
    invocation: Invocation,
    reply: Option<oneshot::Sender<Result<Option<String>, String>>>,
}

pub struct TrackPlugin {
    pub key: usize,
    id: String,
    live: Arc<AtomicBool>,
    events: Vec<EventKind>,
    pub label: Option<String>,
    pub layout: Option<PageNode>,
    pub search_label: Option<String>,
    pub song_downloads: bool,
    pub providers: Vec<Provider>,
    requires: Vec<Tool>,
    requests: mpsc::SyncSender<Request>,
}

impl TrackPlugin {
    pub async fn run(
        &self,
        services: &AppServices,
        title: String,
        artist: String,
    ) -> Result<Option<String>, String> {
        self.invoke(services, Invocation::Track { title, artist })
            .await
    }

    pub async fn search(
        &self,
        services: &AppServices,
        event: PageEvent,
    ) -> Result<Vec<SearchResult>, String> {
        let json = self
            .invoke(services, Invocation::Search(event))
            .await?
            .ok_or("Missing plugin results")?;
        serde_json::from_str(&json)
            .map_err(|_| "searchPage.run must return an array of {title, subtitle?} results".into())
    }

    async fn tools(&self, services: &AppServices) -> Result<ToolPaths, String> {
        if !self.live.load(Ordering::Acquire) {
            return Err("Plugin disabled".into());
        }
        let mut tools = ToolPaths {
            live: Some(self.live.clone()),
            ..Default::default()
        };
        for &tool in &self.requires {
            let path = services
                .tool_path(tool)
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| {
                    format!(
                        "Install {} in Settings → Media tools to use {}.",
                        tool.name(),
                        self.label
                            .as_deref()
                            .or(self.search_label.as_deref())
                            .unwrap_or("this plugin")
                    )
                })?;
            match tool {
                Tool::YtDlp => tools.yt_dlp = Some(path),
                Tool::Ffmpeg => tools.ffmpeg = Some(path),
            }
        }
        Ok(tools)
    }

    pub async fn download_result(
        &self,
        services: &AppServices,
        track: MediaTrack,
        root: String,
    ) -> Result<String, String> {
        if !self.providers.contains(&track.provider) {
            return Err("Missing search provider permission".into());
        }
        let roots = audexis_core::file_watcher::get_library_roots(&services.db.pool)
            .await
            .map_err(|e| e.to_string())?;
        if !roots.contains(&root) {
            return Err("Choose a current library folder before downloading.".into());
        }
        let tools = self.tools(services).await?;
        tokio::task::spawn_blocking(move || {
            network::download_track(track, &tools, Path::new(&root))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn invoke(
        &self,
        services: &AppServices,
        invocation: Invocation,
    ) -> Result<Option<String>, String> {
        let mut tools = self.tools(services).await?;
        if self.song_downloads && matches!(invocation, Invocation::Track { .. }) {
            let roots = audexis_core::file_watcher::get_library_roots(&services.db.pool)
                .await
                .map_err(|e| e.to_string())?;
            let config = services
                .user_config
                .lock()
                .map_err(|_| "Settings unavailable")?;
            tools.library_root = config
                .download_library_root
                .as_ref()
                .filter(|p| roots.contains(p))
                .or(roots.first())
                .cloned();
        }
        let (reply, result) = oneshot::channel();
        self.requests
            .try_send(Request {
                tools,
                invocation,
                reply: Some(reply),
            })
            .map_err(|e| format!("Plugin unavailable: {e}"))?;
        result.await.map_err(|_| "Plugin stopped".to_owned())?
    }
}

fn load(
    manifest: &Manifest,
    source: String,
    settings: Values,
    storage: std::path::PathBuf,
    notices: tokio::sync::broadcast::Sender<String>,
) -> Result<TrackPlugin, String> {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let key = NEXT.fetch_add(1, Ordering::Relaxed);
    let id = manifest.id.clone();
    let plugin_id = id.clone();
    let requires = manifest.requires.clone();
    let permissions = manifest.permissions.clone();

    let providers = permissions.providers();
    let song_downloads = !providers.is_empty();
    let (requests, receiver) = mpsc::sync_channel::<Request>(8);
    let live = Arc::new(AtomicBool::new(true));
    let running = live.clone();
    let (ready, label) = mpsc::channel();
    thread::Builder::new()
        .name("audexis-plugin".into())
        .spawn(move || {
            let worker = || -> Result<(), String> {
                let runtime = Runtime::new().map_err(|e| e.to_string())?;
                runtime.set_memory_limit(16 * 1024 * 1024);
                let deadline = Rc::new(Cell::new(Instant::now() + TIME_LIMIT));
                let clock = deadline.clone();
                let active = running.clone();
                runtime.set_interrupt_handler(Some(Box::new(move || {
                    Instant::now() >= clock.get() || !running.load(Ordering::Acquire)
                })));
                let context = Context::full(&runtime).map_err(|e| e.to_string())?;
                context
                    .with(|ctx| {
                        let notifications = permissions.notifications;
                        let event_access = permissions.events.clone();
                        let host = network::Host::install(&ctx, permissions)?;
                        let bridge = bridge::install(
                            &ctx,
                            &plugin_id,
                            settings,
                            storage,
                            notifications,
                            notices,
                            active.clone(),
                        )?;
                        deadline.set(Instant::now() + TIME_LIMIT);
                        ctx.eval::<(), _>(include_str!("ui.js"))?;
                        if let Err(error)=ctx.eval::<(), _>(source.as_bytes()).catch(&ctx) {
                            tracing::error!(plugin=%plugin_id,%error,"Plugin initialization failed");
                            return Err(rquickjs::Exception::throw_message(&ctx,&error.to_string()));
                        }
                        let read_handler = |key| -> rquickjs::Result<_> {
                            let object: Option<Object> = ctx.globals().get(key)?;
                            object
                                .map(|object| {
                                    let label: String = object.get("label")?;
                                    if label.trim().is_empty() {
                                        return Err(rquickjs::Exception::throw_message(
                                            &ctx,
                                            "Plugin label cannot be blank",
                                        ));
                                    }
                                    let run: Function = object.get("run")?;
                                    Ok((label, object, run))
                                })
                                .transpose()
                        };
                        let action = read_handler("trackAction")?;
                        let mut hooks = Vec::new();
                        if let Some(obj) = ctx.globals().get::<_, Option<Object>>("pluginEvents")? {
                            for event in EventKind::ALL {
                                if let Some(function) =
                                    obj.get::<_, Option<Function>>(event.name())?
                                {
                                    if !event_access.contains(&event) {
                                        return Err(rquickjs::Exception::throw_message(
                                            &ctx,
                                            "Missing event permission",
                                        ));
                                    }
                                    hooks.push((event, (String::new(), obj.clone(), function)));
                                }
                            }
                        }
                        let page = read_handler("searchPage")?;
                        if action.is_none() && page.is_none() && hooks.is_empty() {
                            return Err(rquickjs::Exception::throw_message(
                                &ctx,
                                "Expected trackAction, searchPage or pluginEvents",
                            ));
                        }
                        let layout = if let Some((_, object, _)) = &page {
                            let layout: rquickjs::Value = object.get("layout")?;
                            let json = ctx
                                .json_stringify(layout)?
                                .ok_or_else(|| {
                                    rquickjs::Exception::throw_message(
                                        &ctx,
                                        "searchPage requires a layout",
                                    )
                                })?
                                .to_string()?;
                            let node: PageNode = serde_json::from_str(&json).map_err(|e| {
                                rquickjs::Exception::throw_message(
                                    &ctx,
                                    &format!("Invalid searchPage layout: {e}"),
                                )
                            })?;
                            node.validate()
                                .map_err(|e| rquickjs::Exception::throw_message(&ctx, &e))?;
                            let mut names = Vec::new();
                            node.inputs(&mut names);
                            names.sort();
                            if names.iter().any(|n| n.0.trim().is_empty())
                                || names.windows(2).any(|n| n[0] == n[1])
                            {
                                return Err(rquickjs::Exception::throw_message(
                                    &ctx,
                                    "Input names must be nonempty and unique",
                                ));
                            }
                            Some(node)
                        } else {
                            None
                        };
                        let _ = ready.send(Ok((
                            action.as_ref().map(|a| a.0.clone()),
                            page.as_ref().map(|p| p.0.clone()),
                            layout,
                            hooks.iter().map(|(kind,_)|*kind).collect(),
                        )));
                        let timer = (String::new(),ctx.globals(),host.fire.clone());
                        loop {
                            deadline.set(Instant::now()+TIME_LIMIT);
                            let request = match host.next_timer()? {
                                None => match receiver.recv() { Ok(r)=>r, Err(_)=>break },
                                Some(delay) => match receiver.recv_timeout(delay) {
                                    Ok(r)=>r,
                                    Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                                    Err(mpsc::RecvTimeoutError::Timeout)=>Request {
                                        invocation:Invocation::Timer,
                                        tools:ToolPaths {live:Some(active.clone()),..Default::default()},
                                        reply:None,
                                    },
                                }
                            };
                            if !active.load(Ordering::Acquire) {
                                break;
                            }
                            if request.reply.as_ref().is_some_and(oneshot::Sender::is_closed) {
                                continue;
                            }
                            bridge.reset();
                            deadline.set(Instant::now() + TIME_LIMIT);
                            let invoke = || -> rquickjs::Result<Option<String>> {
                                let mut args = Object::new(ctx.clone())?;
                                let event_call =
                                    matches!(request.invocation, Invocation::Event(..) | Invocation::Timer);
                                let searching = matches!(request.invocation, Invocation::Search(_));
                                let handler = match request.invocation {
                                    Invocation::Timer => Some(&timer),
                                    Invocation::Event(kind, data) => {
                                        args = ctx
                                            .json_parse(data.to_string())?
                                            .into_object()
                                            .unwrap();
                                        hooks
                                            .iter()
                                            .find(|(key, _)| *key == kind)
                                            .map(|(_, handler)| handler)
                                    }
                                    Invocation::Track { title, artist } => {
                                        args.set("title", title)?;
                                        args.set("artist", artist)?;
                                        action.as_ref()
                                    }
                                    Invocation::Search(event) => {
                                        args.set("action", event.action)?;
                                        let values = Object::new(ctx.clone())?;
                                        for (name, value) in event.values {
                                            values.set(name, value)?;
                                        }
                                        args.set("values", values)?;
                                        page.as_ref()
                                    }
                                }
                                .ok_or_else(|| {
                                    rquickjs::Exception::throw_message(
                                        &ctx,
                                        "Plugin handler unavailable",
                                    )
                                })?;
                                let value = host.invoke(
                                    &ctx,
                                    &handler.2,
                                    This(handler.1.clone()),
                                    args,
                                    &deadline,
                                    &request.tools,
                                )?;
                                if event_call {
                                    return Ok(None);
                                }
                                if searching {
                                    if value.as_array().is_none_or(|array| array.len() > 200) {
                                        return Err(rquickjs::Exception::throw_message(
                                            &ctx,
                                            "Expected an array of up to 200 search results",
                                        ));
                                    }
                                    return ctx
                                        .json_stringify(value)?
                                        .map(|s| s.to_string())
                                        .transpose();
                                }
                                Option::<String>::from_js(&ctx, value)
                            };
                            let result = invoke().catch(&ctx).map_err(|e| e.to_string());
                            if let Err(error) = &result {
                                tracing::error!(plugin=%plugin_id,%error,"Plugin handler failed");
                            }
                            if let Some(reply)=request.reply{let _ = reply.send(result);}
                        }
                        Ok::<_, rquickjs::Error>(())
                    })
                    .map_err(|e| e.to_string())
            };
            if let Err(error) = worker() {
                let _ = ready.send(Err(error));
            }
        })
        .map_err(|e| e.to_string())?;
    let (label, search_label, layout, events) = label
        .recv_timeout(Duration::from_secs(4))
        .map_err(|e| e.to_string())??;
    Ok(TrackPlugin {
        key,
        id,
        live,
        events,
        label,
        search_label,
        song_downloads,
        providers,
        layout,
        requests,
        requires,
    })
}
