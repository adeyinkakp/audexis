use directories::UserDirs;
use reqwest::{Url, blocking::Client, redirect};
use rquickjs::{
    ArrayBuffer, Ctx, Exception, FromJs, Function, Object, Promise, Value,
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

#[derive(Deserialize, Default)]
pub(super) struct Permissions {
    #[serde(default)]
    fetch: Vec<String>,
    #[serde(default)]
    download: Vec<String>,
}

impl Permissions {
    pub(super) fn validate(&self) -> Result<(), String> {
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
    Json,
    Buffer,
    Download(Option<String>),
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
                    let kind = options
                        .0
                        .map(|o| o.get::<_, Option<String>>("responseType"))
                        .transpose()?
                        .flatten();
                    let operation = match kind.as_deref() {
                        None | Some("json") => Operation::Json,
                        Some("arrayBuffer") => Operation::Buffer,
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
        ctx.globals().set("audexis", api)?;
        Ok(Self {
            client,
            permissions,
            queue,
        })
    }

    pub(super) fn invoke(
        &self,
        ctx: &Ctx<'js>,
        run: &Function<'js>,
        this: This<Object<'js>>,
        track: Object<'js>,
        deadline: &Cell<Instant>,
    ) -> rquickjs::Result<Option<String>> {
        self.queue.borrow_mut().clear();
        let invoke = || {
            let value: Value = run.call((this, track))?;
            let mut value = value;
            if let Some(promise) = value.as_promise() {
                let mut requests = 0;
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
                    let job = self.queue.borrow_mut().pop_front().ok_or_else(|| {
                        Exception::throw_message(ctx, "Plugin promise has no pending work")
                    })?;
                    requests += 1;
                    if requests > 32 {
                        return Err(Exception::throw_message(
                            ctx,
                            "Too many plugin requests in one action",
                        ));
                    }
                    let start = Instant::now();
                    let mut status = None;
                    let result = self.execute(&job, &mut status);
                    deadline.set(deadline.get() + start.elapsed());
                    let response = response_object(
                        ctx,
                        status,
                        result,
                        matches!(job.operation, Operation::Download(_)),
                    )?;
                    job.resolve.call::<_, ()>((response,))?;
                }
            }
            Option::<String>::from_js(ctx, value)
        };
        let result = invoke();
        self.queue.borrow_mut().clear();
        result
    }

    fn execute(&self, job: &Job<'js>, status: &mut Option<u16>) -> Result<Body, String> {
        let (origins, timeout) = match job.operation {
            Operation::Download(_) => (&self.permissions.download, Duration::from_secs(300)),
            Operation::InvalidType => return Err("responseType must be json or arrayBuffer".into()),
            _ => (&self.permissions.fetch, Duration::from_secs(30)),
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
                    Ok(if matches!(job.operation, Operation::Json) {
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

enum Body {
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
