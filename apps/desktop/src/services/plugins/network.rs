use super::ToolPaths;
use super::ipc;
use super::provider::{MediaTrack, Provider, bandcamp_rows};
use directories::UserDirs;
use reqwest::{Url, blocking::Client, redirect};
use rquickjs::{
    ArrayBuffer, Ctx, Exception, Function, Object, Promise, Value,
    function::{Opt, This},
};
use serde::Deserialize;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs,
    io::{self, Read},
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

const FETCH_LIMIT: u64 = 4 * 1024 * 1024;
const DOWNLOAD_LIMIT: u64 = 512 * 1024 * 1024;

#[derive(Clone, Deserialize, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Permissions {
    #[serde(default)]
    pub(super) fetch: Vec<String>,
    #[serde(default, rename = "soundCloudSearchDownload")]
    pub(super) soundcloud_search_download: bool,
    #[serde(default, rename = "searchProviders")]
    search_providers: Vec<Provider>,
    #[serde(default)]
    pub(super) events: Vec<super::EventKind>,
    #[serde(default)]
    pub(super) notifications: bool,
    #[serde(default)]
    pub(super) ipc: Vec<String>,
    #[serde(default)]
    pub(super) download: Vec<String>,
}

impl Permissions {
    pub(super) fn providers(&self) -> Vec<Provider> {
        let mut providers = self.search_providers.clone();
        if self.soundcloud_search_download && !providers.contains(&Provider::SoundCloud) {
            providers.push(Provider::SoundCloud);
        }
        providers.sort();
        providers.dedup();
        providers
    }
    pub(super) fn validate(&self) -> Result<(), String> {
        ipc::validate(&self.ipc)?;
        for origin in self.fetch.iter().chain(&self.download) {
            let url = Url::parse(origin).map_err(|e| e.to_string())?;
            if url.scheme() != "https"
                || url.origin().ascii_serialization() != origin.trim_end_matches('/')
                || url.path() != "/"
            {
                return Err(format!("Expected an HTTPS permission origin, got {origin}"));
            }
        }
        Ok(())
    }
}

enum Operation {
    Ipc(ipc::Command),
    Json(Duration),
    Buffer(Duration),
    Download(Option<String>),
    SearchDownload,
    SearchSongs(Provider),
    InvalidType,
}
struct Job<'js> {
    operation: Operation,
    url: String,
    resolve: Function<'js>,
}
type Queue<'js> = Rc<RefCell<VecDeque<Job<'js>>>>;

pub(super) struct Host<'js> {
    queue: Queue<'js>,
    client: Client,
    sockets: Option<RefCell<ipc::Sockets>>,
    delay: Function<'js>,
    pub(super) fire: Function<'js>,
    permissions: Permissions,
}

fn enqueue<'js>(
    ctx: Ctx<'js>,
    queue: &Queue<'js>,
    url: String,
    operation: Operation,
) -> rquickjs::Result<Promise<'js>> {
    let (promise, resolve, _) = ctx.promise()?;
    if queue.borrow().len() >= 32 {
        return Err(Exception::throw_message(
            &ctx,
            "Too many pending plugin requests",
        ));
    }
    queue.borrow_mut().push_back(Job {
        operation,
        url,
        resolve,
    });
    Ok(promise)
}

impl<'js> Host<'js> {
    pub(super) fn install(ctx: &Ctx<'js>, permissions: Permissions) -> rquickjs::Result<Self> {
        let client = Client::builder()
            .redirect(redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| Exception::throw_message(ctx, &e.to_string()))?;
        let queue = Queue::default();
        let api = Object::new(ctx.clone())?;
        let fetch_queue = queue.clone();
        api.set(
            "fetch",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, url: String, options: Opt<Object<'js>>| {
                    let timeout = options
                        .0
                        .as_ref()
                        .map(|o| o.get::<_, Option<u32>>("timeoutMs"))
                        .transpose()?
                        .flatten()
                        .unwrap_or(30_000)
                        .clamp(100, 30_000);
                    let timeout = Duration::from_millis(timeout.into());
                    let kind = options
                        .0
                        .map(|o| o.get::<_, Option<String>>("responseType"))
                        .transpose()?
                        .flatten();
                    let operation = match kind.as_deref() {
                        None | Some("json") => Operation::Json(timeout),
                        Some("arrayBuffer") => Operation::Buffer(timeout),
                        _ => Operation::InvalidType,
                    };
                    enqueue(ctx, &fetch_queue, url, operation)
                },
            )?,
        )?;
        let download_queue = queue.clone();
        api.set(
            "download",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, url: String, filename: Opt<String>| {
                    enqueue(ctx, &download_queue, url, Operation::Download(filename.0))
                },
            )?,
        )?;
        let search_queue = queue.clone();
        api.set(
            "downloadSong",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, query: String| {
                enqueue(ctx, &search_queue, query, Operation::SearchDownload)
            })?,
        )?;
        let lookup_queue = queue.clone();
        api.set(
            "searchSongs",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, query: String, provider: Opt<String>| {
                    let provider =
                        Provider::from_key(provider.0.as_deref().unwrap_or("soundcloud"))
                            .map_err(|e| Exception::throw_message(&ctx, &e))?;
                    enqueue(ctx, &lookup_queue, query, Operation::SearchSongs(provider))
                },
            )?,
        )?;
        let binary = Object::new(ctx.clone())?;
        binary.set(
            "encode",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, text: String| {
                ArrayBuffer::new(ctx, text.into_bytes())
            })?,
        )?;
        binary.set(
            "decode",
            Function::new(ctx.clone(), |ctx: Ctx<'js>, buffer: ArrayBuffer<'js>| {
                buffer
                    .as_bytes()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                    .map(str::to_owned)
                    .ok_or_else(|| Exception::throw_message(&ctx, "Invalid UTF-8 buffer"))
            })?,
        )?;
        api.set("binary", binary)?;
        let sockets = if permissions.ipc.is_empty() {
            None
        } else {
            api.set("processId", std::process::id())?;
            let native = Object::new(ctx.clone())?;
            let q = queue.clone();
            native.set(
                "connect",
                Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| {
                    enqueue(ctx, &q, name, Operation::Ipc(ipc::Command::Connect))
                })?,
            )?;
            let q = queue.clone();
            native.set(
                "read",
                Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: u32, ms: u32| {
                    enqueue(
                        ctx,
                        &q,
                        String::new(),
                        Operation::Ipc(ipc::Command::Read(id, ms)),
                    )
                })?,
            )?;
            let q = queue.clone();
            native.set(
                "write",
                Function::new(
                    ctx.clone(),
                    move |ctx: Ctx<'js>, id: u32, buffer: ArrayBuffer<'js>| {
                        let bytes = buffer
                            .as_bytes()
                            .filter(|b| b.len() <= ipc::MAX_BYTES)
                            .ok_or_else(|| {
                                Exception::throw_message(&ctx, "Expected a buffer up to 64 KiB")
                            })?;
                        enqueue(
                            ctx,
                            &q,
                            String::new(),
                            Operation::Ipc(ipc::Command::Write(id, bytes.to_vec())),
                        )
                    },
                )?,
            )?;
            let q = queue.clone();
            native.set(
                "close",
                Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: u32| {
                    enqueue(
                        ctx,
                        &q,
                        String::new(),
                        Operation::Ipc(ipc::Command::Close(id)),
                    )
                })?,
            )?;
            api.set("ipc", native)?;
            Some(RefCell::new(ipc::Sockets::new().map_err(|e| {
                Exception::throw_message(ctx, &e.to_string())
            })?))
        };
        let init: Function = ctx.eval(include_str!("runtime.js"))?;
        let start = Instant::now();
        let now = Function::new(ctx.clone(), move || start.elapsed().as_millis() as f64)?;
        let timers: Object = init.call((api.clone(), now))?;
        ctx.globals().set("audexis", api)?;
        Ok(Self {
            client,
            sockets,
            fire: timers.get("fire")?,
            delay: timers.get("delay")?,
            permissions,
            queue,
        })
    }

    pub(super) fn next_timer(&self) -> rquickjs::Result<Option<Duration>> {
        let ms: i32 = self.delay.call(())?;
        Ok(u64::try_from(ms).ok().map(Duration::from_millis))
    }

    pub(super) fn invoke(
        &self,
        ctx: &Ctx<'js>,
        run: &Function<'js>,
        this: This<Object<'js>>,
        track: Object<'js>,
        deadline: &Cell<Instant>,
        tools: &ToolPaths,
    ) -> rquickjs::Result<Value<'js>> {
        self.queue.borrow_mut().clear();
        let invoke = || {
            let value: Value = run.call((this, track))?;
            let mut value = value;
            if let Some(promise) = value.as_promise() {
                let mut requests = 0;
                let mut wait_budget = Duration::from_secs(2);
                loop {
                    if Instant::now() >= deadline.get() {
                        return Err(Exception::throw_message(ctx, "Plugin execution timed out"));
                    }
                    if let Some(result) = promise.result::<Value>() {
                        value = result?;
                        break;
                    }
                    if ctx.execute_pending_job() {
                        continue;
                    }
                    requests += 1;
                    if requests > 32 {
                        return Err(Exception::throw_message(
                            ctx,
                            "Too many plugin requests in one action",
                        ));
                    }
                    let start = Instant::now();
                    let Some(job) = self.queue.borrow_mut().pop_front() else {
                        let delay = self.next_timer()?.ok_or_else(|| {
                            Exception::throw_message(ctx, "Plugin promise has no pending work")
                        })?;
                        wait_budget = wait_budget.checked_sub(delay).ok_or_else(|| {
                            Exception::throw_message(ctx, "Timer wait exceeded two seconds")
                        })?;
                        if !tools.enabled() {
                            return Err(Exception::throw_message(ctx, "Plugin disabled"));
                        }
                        std::thread::sleep(delay);
                        deadline.set(deadline.get() + start.elapsed());
                        self.fire.call::<_, ()>(())?;
                        continue;
                    };
                    let mut status = None;
                    let result = self.execute(&job, &mut status, tools);
                    deadline.set(deadline.get() + start.elapsed());
                    let response = response_object(
                        ctx,
                        status,
                        result,
                        matches!(
                            job.operation,
                            Operation::Download(_) | Operation::SearchDownload
                        ),
                    )?;
                    job.resolve.call::<_, ()>((response,))?;
                }
            }
            Ok(value)
        };
        let result = invoke();
        self.queue.borrow_mut().clear();
        result
    }

    fn execute(
        &self,
        job: &Job<'js>,
        status: &mut Option<u16>,
        tools: &ToolPaths,
    ) -> Result<Body, String> {
        if !tools.enabled() {
            return Err("Plugin disabled".into());
        }
        let (origins, timeout) = match job.operation {
            Operation::Ipc(ref command) => {
                return self
                    .sockets
                    .as_ref()
                    .ok_or("IPC not permitted")?
                    .borrow_mut()
                    .execute(&self.permissions.ipc, &job.url, command);
            }
            Operation::SearchSongs(provider) => {
                if !self.permissions.providers().contains(&provider) {
                    return Err(format!("Missing {} search permission", provider.label()));
                }
                let query = job.url.trim();
                if query.is_empty() || query.len() > 1024 || query.chars().any(char::is_control) {
                    return Err("Enter a song or artist (up to 1024 bytes)".into());
                }
                if provider == Provider::Bandcamp {
                    let response = self.client
                        .post("https://bandcamp.com/api/bcsearch_public_api/1/autocomplete_elastic")
                      .timeout(Duration::from_secs(20))
                        .json(&serde_json::json!({"search_text":query,"search_filter":"t","full_page":false,"fan_id":null}))
                        .send()
                        .and_then(|r| r.error_for_status())
                        .map_err(|e| e.to_string())?;
                    let mut bytes = Vec::new();
                    copy_limited(response, &mut bytes, FETCH_LIMIT)?;
                    let rows =
                        bandcamp_rows(serde_json::from_slice(&bytes).map_err(|e| e.to_string())?)?;
                    return serde_json::to_vec(&rows)
                        .map(Body::Json)
                        .map_err(|e| e.to_string());
                }
                let executable = tools.yt_dlp.as_ref().ok_or("searchSongs requires yt-dlp")?;
                let prefix = if provider == Provider::YouTube {
                    "ytsearch10"
                } else {
                    "scsearch10"
                };
                let mut command = std::process::Command::new(executable);
                command
                    .args([
                        "--ignore-config",
                        "--no-plugin-dirs",
                        "--no-cache-dir",
                        "--quiet",
                        "--socket-timeout",
                        "15",
                        "--retries",
                        "1",
                        "--flat-playlist",
                        "--skip-download",
                        "--playlist-end",
                        "10",
                        "--print",
                        "%(.{id,title,uploader})j",
                        "--",
                    ])
                    .arg(format!("{prefix}:{query}"));
                let output = run_tool(command, tools, Duration::from_secs(45))?;
                if !output.status.success() {
                    return Err(String::from_utf8_lossy(&output.stderr)
                        .lines()
                        .last()
                        .unwrap_or("Media search failed")
                        .into());
                }
                let rows = std::str::from_utf8(&output.stdout)
                    .map_err(|e| e.to_string())?
                    .lines()
                    .map(serde_json::from_str::<serde_json::Value>)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                return serde_json::to_vec(&rows)
                    .map(Body::Json)
                    .map_err(|e| e.to_string());
            }
            Operation::SearchDownload => {
                if !self.permissions.providers().contains(&Provider::SoundCloud) {
                    return Err("Missing soundCloudSearchDownload permission".into());
                }
                let root = tools
                    .library_root
                    .as_deref()
                    .ok_or("Add a library folder in Settings → Library before downloading.")?;
                return download_song(&job.url, tools, Path::new(root)).map(Body::Filename);
            }
            Operation::Download(_) => (&self.permissions.download, Duration::from_secs(300)),
            Operation::InvalidType => return Err("responseType must be json or arrayBuffer".into()),
            Operation::Json(timeout) | Operation::Buffer(timeout) => {
                (&self.permissions.fetch, timeout)
            }
        };
        let mut url = Url::parse(&job.url).map_err(|e| e.to_string())?;
        let end = Instant::now() + timeout;
        for _ in 0..=5 {
            if !origins
                .iter()
                .any(|o| o.trim_end_matches('/') == url.origin().ascii_serialization())
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(format!(
                    "Plugin lacks permission for {}",
                    url.origin().ascii_serialization()
                ));
            }
            let remaining = end
                .checked_duration_since(Instant::now())
                .ok_or("Request timed out")?;
            let response = self
                .client
                .get(url.clone())
                .timeout(remaining)
                .send()
                .map_err(|e| e.to_string())?;
            *status = Some(response.status().as_u16());
            if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .ok_or("Missing redirect location")?
                    .to_str()
                    .map_err(|e| e.to_string())?;
                url = url.join(location).map_err(|e| e.to_string())?;
                continue;
            }
            if !response.status().is_success() {
                return Err(format!("HTTP {}", response.status()));
            }
            return match &job.operation {
                Operation::Download(name) => {
                    let dirs = UserDirs::new().ok_or("User directories unavailable")?;
                    let directory = dirs.download_dir().ok_or("Downloads folder unavailable")?;
                    let name = name
                        .as_deref()
                        .or_else(|| url.path_segments()?.next_back().filter(|s| !s.is_empty()))
                        .unwrap_or("download");
                    save_download(response, directory, name).map(Body::Filename)
                }
                _ => {
                    let mut bytes = Vec::new();
                    copy_limited(response, &mut bytes, FETCH_LIMIT)?;
                    Ok(if matches!(job.operation, Operation::Json(_)) {
                        Body::Json(bytes)
                    } else {
                        Body::Buffer(bytes)
                    })
                }
            };
        }
        Err("Too many redirects".into())
    }
}

fn download_song(query: &str, tools: &ToolPaths, downloads: &Path) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() || query.len() > 1024 || query.chars().any(char::is_control) {
        return Err("Expected a song search query of 1–1024 bytes".into());
    }
    download_audio(&format!("scsearch1:{query}"), tools, downloads)
}

pub(super) fn download_track(
    track: MediaTrack,
    tools: &ToolPaths,
    root: &Path,
) -> Result<String, String> {
    download_audio(&track.url()?, tools, root)
}

fn download_audio(source: &str, tools: &ToolPaths, downloads: &Path) -> Result<String, String> {
    if !downloads.is_dir() {
        return Err("Library folder is unavailable".into());
    }
    let executable = tools
        .yt_dlp
        .as_ref()
        .ok_or("downloadSong requires yt-dlp in the plugin manifest")?;
    let work = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut command = std::process::Command::new(executable);
    command.current_dir(work.path()).args([
        "--ignore-config",
        "--no-plugin-dirs",
        "--no-cache-dir",
        "--no-progress",
        "--quiet",
        "--playlist-end",
        "1",
        "--socket-timeout",
        "20",
        "--retries",
        "2",
        "--max-filesize",
        "512M",
        "--restrict-filenames",
        "--format",
        "bestaudio",
        "--output",
        "%(title).100B-%(id)s.%(ext)s",
        "--print",
        "after_move:filepath",
    ]);
    if let Some(ffmpeg) = &tools.ffmpeg {
        command.args([
            "--ffmpeg-location",
            ffmpeg,
            "--extract-audio",
            "--audio-format",
            "m4a",
        ]);
    } else {
        command
            .args([
                "--fixup",
                "never",
                "--hls-prefer-native",
                "--ffmpeg-location",
            ])
            .arg(work.path());
    }
    command.arg("--").arg(source);
    let output = run_tool(command, tools, Duration::from_secs(300))?;
    if !output.status.success() {
        let errors = String::from_utf8_lossy(&output.stderr);
        return Err(errors
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("yt-dlp search failed")
            .to_owned());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let filename = stdout
        .lines()
        .last()
        .and_then(|line| Path::new(line).file_name())
        .and_then(|name| name.to_str())
        .ok_or("No downloadable song found")?;
    let file = fs::File::open(work.path().join(filename)).map_err(|e| e.to_string())?;
    save_download(file, downloads, filename)
}

pub(super) enum Body {
    Empty,
    Json(Vec<u8>),
    Buffer(Vec<u8>),
    Filename(String),
}

fn response_object<'js>(
    ctx: &Ctx<'js>,
    status: Option<u16>,
    result: Result<Body, String>,
    download: bool,
) -> rquickjs::Result<Object<'js>> {
    let response = Object::new(ctx.clone())?;
    response.set("status", status)?;
    let data = result.and_then(|body| match body {
        Body::Empty => Ok(Value::new_null(ctx.clone())),
        Body::Json(bytes) => ctx.json_parse(bytes).map_err(|_| {
            ctx.catch();
            "Response is not valid JSON".to_owned()
        }),
        Body::Buffer(bytes) => ArrayBuffer::new(ctx.clone(), bytes)
            .map(|b| b.into_value())
            .map_err(|e| e.to_string()),
        Body::Filename(name) => Ok(rquickjs::String::from_str(ctx.clone(), &name)
            .map_err(|e| e.to_string())?
            .into_value()),
    });
    response.set("ok", data.is_ok())?;
    match data {
        Ok(data) => response.set(if download { "filename" } else { "data" }, data)?,
        Err(error) => response.set("error", error)?,
    }
    Ok(response)
}

fn copy_limited(input: impl Read, output: &mut impl io::Write, limit: u64) -> Result<(), String> {
    let count = io::copy(&mut input.take(limit + 1), output).map_err(|e| e.to_string())?;
    if count > limit {
        return Err(format!("Response exceeds {limit} bytes"));
    }
    Ok(())
}

fn save_download(input: impl Read, directory: &Path, name: &str) -> Result<String, String> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if name.is_empty()
        || name.starts_with('.')
        || name.ends_with([' ', '.'])
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
        || matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX")
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        })
    {
        return Err("need a plain filename".into());
    }
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
    copy_limited(input, file.as_file_mut(), DOWNLOAD_LIMIT)?;
    file.persist_noclobber(directory.join(name))
        .map_err(|e| e.error.to_string())?;
    Ok(name.to_owned())
}

impl ToolPaths {
    fn enabled(&self) -> bool {
        self.live
            .as_ref()
            .is_none_or(|v| v.load(std::sync::atomic::Ordering::Acquire))
    }
}

fn run_tool(
    command: std::process::Command,
    tools: &ToolPaths,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
    let _slot = SLOTS
        .try_acquire()
        .map_err(|_| "Three media jobs are already running")?;
    if !tools.enabled() {
        return Err("Plugin disabled".into());
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let execute = async {
        let mut cmd = tokio::process::Command::from(command);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not run yt-dlp: {e}"))?;
        async fn capture(pipe: impl tokio::io::AsyncRead + Unpin) -> Result<Vec<u8>, String> {
            let mut data = Vec::new();
            pipe.take(FETCH_LIMIT + 1)
                .read_to_end(&mut data)
                .await
                .map_err(|e| e.to_string())?;
            if data.len() > FETCH_LIMIT as usize {
                return Err("Media tool exceeded its output limit".into());
            }
            Ok(data)
        }
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let result = tokio::select! {
            result=async{tokio::try_join!(capture(stdout),capture(stderr),async{child.wait().await.map_err(|e|e.to_string())})}=>result,
            _=tokio::time::sleep(timeout)=>Err("Media tool timed out".into()),
            _=async{while tools.enabled(){tokio::time::sleep(Duration::from_millis(250)).await}}=>Err("Plugin disabled".into())
        };
        match result {
            Ok((stdout, stderr, status)) => Ok(std::process::Output {
                stdout,
                stderr,
                status,
            }),
            Err(error) => {
                if let Some(id) = child.id() {
                    #[cfg(unix)]
                    let _ = std::process::Command::new("/bin/kill")
                        .args(["-KILL", &format!("-{id}")])
                        .status();
                    #[cfg(windows)]
                    let _ = std::process::Command::new("taskkill")
                        .args(["/PID", &id.to_string(), "/T", "/F"])
                        .status();
                }
                let _ = child.kill().await;
                Err(error)
            }
        }
    };
    rt.block_on(execute)
}
