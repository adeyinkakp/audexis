mod network;

use rquickjs::{CatchResultExt, Context, Function, Object, Runtime, function::This};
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
    permissions: serde_json::Map<String, serde_json::Value>,
}

fn validate_manifest(source: &str) -> Result<network::Permissions, String> {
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
    Ok(permissions)
}

struct Request {
    title: String,
    artist: String,
    reply: oneshot::Sender<Result<Option<String>, String>>,
}

pub struct TrackPlugin {
    pub label: String,
    requests: mpsc::Sender<Request>,
}

impl TrackPlugin {
    pub async fn run(&self, title: String, artist: String) -> Result<Option<String>, String> {
        let (reply, result) = oneshot::channel();
        self.requests
            .send(Request {
                title,
                artist,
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
    let permissions = validate_manifest(&read_file("manifest.json")?)
        .map_err(|e| format!("manifest.json: {e}"))?;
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
                        ctx.eval::<(), _>(source.as_bytes())?;
                        let action: Object = ctx.globals().get("trackAction")?;
                        let title: String = action.get("label")?;
                        let run: Function = action.get("run")?;
                        let _ = ready.send(Ok(title));
                        for request in receiver {
                            deadline.set(Instant::now() + TIME_LIMIT);
                            let invoke = || -> rquickjs::Result<Option<String>> {
                                let track = Object::new(ctx.clone())?;

                                track.set("title", request.title)?;
                                track.set("artist", request.artist)?;
                                host.invoke(&ctx, &run, This(action.clone()), track, &deadline)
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
    let label = label.recv().map_err(|e| e.to_string())??;
    Ok(TrackPlugin { label, requests })
}
