mod network;
pub mod provider;
use provider::{MediaTrack, Provider};
pub mod page;
use super::{AppServices, media_tools::Tool};
use page::{PageEvent, PageNode};

#[derive(Default)]
struct ToolPaths {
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

#[derive(Deserialize)]
struct Manifest {
    name: String,
    description: String,
    version: String,
    apiversion: u32,
    id: String,
    #[serde(default)]
    requires: Vec<Tool>,
    permissions: serde_json::Map<String, serde_json::Value>,
}

fn validate_manifest(source: &str) -> Result<(network::Permissions, Vec<Tool>), String> {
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
    let permissions: network::Permissions =
        serde_json::from_value(manifest.permissions.into()).map_err(|e| e.to_string())?;
    permissions.validate()?;
    Ok((permissions, manifest.requires))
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
    Track { title: String, artist: String },
    Search(PageEvent),
}

struct Request {
    tools: ToolPaths,
    invocation: Invocation,
    reply: oneshot::Sender<Result<Option<String>, String>>,
}

pub struct TrackPlugin {
    pub label: Option<String>,
    pub layout: Option<PageNode>,
    pub search_label: Option<String>,
    pub song_downloads: bool,
    pub providers: Vec<Provider>,
    requires: Vec<Tool>,
    requests: mpsc::Sender<Request>,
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
        let mut tools = ToolPaths::default();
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
            .send(Request {
                tools,
                invocation,
                reply,
            })
            .map_err(|_| "Plugin stopped".to_owned())?;
        result.await.map_err(|_| "Plugin stopped".to_owned())?
    }
}

pub fn load_plugins(directory: &Path) -> io::Result<Vec<TrackPlugin>> {
    fs::create_dir_all(directory)?;
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            paths.push(entry.path());
        }
    }
    paths.sort();
    let mut plugins = Vec::new();
    for path in paths {
        match load(&path) {
            Ok(plugin) => plugins.push(plugin),
            Err(error) => eprintln!("Could not load plugin {}: {error}", path.display()),
        }
    }
    Ok(plugins)
}

fn load(path: &Path) -> Result<TrackPlugin, String> {
    let read_file = |name: &str| -> Result<String, String> {
        let file = path.join(name);
        let metadata = fs::symlink_metadata(&file).map_err(|e| format!("{name}: {e}"))?;
        if !metadata.is_file() {
            return Err(format!("{name} must be a regular file"));
        }
        fs::read_to_string(file).map_err(|e| format!("{name}: {e}"))
    };
    let (permissions, requires) = validate_manifest(&read_file("manifest.json")?)
        .map_err(|e| format!("manifest.json: {e}"))?;
    let providers = permissions.providers();
    let song_downloads = !providers.is_empty();
    let source = read_file("index.js")?;
    let (requests, receiver) = mpsc::channel::<Request>();
    let (ready, label) = mpsc::channel();
    thread::Builder::new()
        .name("audexis-plugin".into())
        .spawn(move || {
            let worker = || -> Result<(), String> {
                let runtime = Runtime::new().map_err(|e| e.to_string())?;
                runtime.set_memory_limit(16 * 1024 * 1024);
                let deadline = Rc::new(Cell::new(Instant::now() + TIME_LIMIT));
                let clock = deadline.clone();
                runtime
                    .set_interrupt_handler(Some(Box::new(move || Instant::now() >= clock.get())));
                let context = Context::full(&runtime).map_err(|e| e.to_string())?;
                context
                    .with(|ctx| {
                        let log = Function::new(ctx.clone(), |message: String| {
                            eprintln!("[plugin] {message}");
                        })?;

                        let console = Object::new(ctx.clone())?;
                        console.set("log", log)?;
                        ctx.globals().set("console", console)?;
                        let host = network::Host::install(&ctx, permissions)?;
                        deadline.set(Instant::now() + TIME_LIMIT);
                        ctx.eval::<(), _>(include_str!("ui.js"))?;
                        ctx.eval::<(), _>(source.as_bytes())?;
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
                        let page = read_handler("searchPage")?;
                        if action.is_none() && page.is_none() {
                            return Err(rquickjs::Exception::throw_message(
                                &ctx,
                                "Expected trackAction or searchPage",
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
                            let mut names = Vec::new();
                            node.inputs(&mut names);
                            names.sort();
                            if names.iter().any(|n| n.trim().is_empty())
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
                        )));
                        for request in receiver {
                            deadline.set(Instant::now() + TIME_LIMIT);
                            let invoke = || -> rquickjs::Result<Option<String>> {
                                let args = Object::new(ctx.clone())?;
                                let searching = matches!(request.invocation, Invocation::Search(_));
                                let handler = match request.invocation {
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
                                if searching {
                                    if !value.is_array() {
                                        return Err(rquickjs::Exception::throw_message(
                                            &ctx,
                                            "Expected an array of search results",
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
                            let _ = request.reply.send(result);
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
    let (label, search_label, layout) = label.recv().map_err(|e| e.to_string())??;
    Ok(TrackPlugin {
        label,
        search_label,
        song_downloads,
        providers,
        layout,
        requests,
        requires,
    })
}
