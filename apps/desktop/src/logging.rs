use chrono::Local;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};
use tokio::sync::watch;
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

const CAPACITY: usize = 1000;
const FILE_LIMIT: u64 = 2 * 1024 * 1024;

#[derive(Default, Serialize, Deserialize)]
pub struct Entry {
    pub time: String,
    pub level: String,
    pub source: String,
    pub message: String,
    pub details: String,
}

impl Entry {
    pub fn text(&self) -> String {
        format!(
            "{}  {}  {}\n{}\n{}",
            self.time, self.level, self.source, self.message, self.details
        )
    }
}

impl Visit for Entry {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let value = format!("{value:?}");
        let name = field.name();
        if name == "message" && self.message.is_empty() {
            self.message = value;
            return;
        }
        let label = match name {
            "path" => "Source",
            "destination" => "Destination",
            "error" | "reason" => "Reason",
            _ => name,
        };
        if !self.details.is_empty() {
            self.details.push('\n');
        }
        self.details.push_str(&format!("{label}  {value}"));
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_debug(field, &format_args!("{value}"));
    }
}

#[derive(Default)]
struct History {
    entries: VecDeque<Arc<Entry>>,
    folder: Option<PathBuf>,
    error: Option<String>,
}

static HISTORY: LazyLock<Mutex<History>> = LazyLock::new(Default::default);
static REVISION: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

pub fn subscribe() -> watch::Receiver<u64> {
    REVISION.subscribe()
}

pub fn snapshot() -> (Vec<Arc<Entry>>, Option<String>) {
    let history = HISTORY.lock().unwrap();
    (
        history.entries.iter().rev().cloned().collect(),
        history.error.clone(),
    )
}

impl History {
    fn push(&mut self, entry: Entry) {
        if self.entries.len() == CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(Arc::new(entry));
    }

    fn load(&mut self, folder: PathBuf) -> io::Result<()> {
        fs::create_dir_all(&folder)?;
        for name in ["audexis.prev.log", "audexis.log"] {
            let file = match File::open(folder.join(name)) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            for line in BufReader::new(file).lines() {
                if let Ok(entry) = serde_json::from_str(&line?) {
                    self.push(entry);
                }
            }
        }
        self.folder = Some(folder);
        Ok(())
    }
}

fn append(folder: &Path, entry: &Entry) -> io::Result<()> {
    let path = folder.join("audexis.log");
    if path.metadata().is_ok_and(|m| m.len() >= FILE_LIMIT) {
        fs::rename(&path, folder.join("audexis.prev.log"))?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{}", serde_json::to_string(entry)?)
}

struct LogLayer;

impl<S: Subscriber> Layer<S> for LogLayer {
    fn on_event(&self, event: &Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let meta = event.metadata();
        let mut entry = Entry {
            time: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            level: meta.level().to_string(),
            source: match meta.target() {
                t if t.ends_with("::file_watcher::organize") => "Organizer",
                t if t.contains("::file_watcher") => "File watcher",
                t if t.contains("::tag_manager") => "Metadata",
                t if t.contains("::plugins") => "Plugins",
                t if t.starts_with("audexis_audio") => "Playback",
                t if t.contains("::cloud_sync") => "Cloud sync",
                t => t,
            }
            .to_owned(),
            ..Default::default()
        };
        event.record(&mut entry);
        let mut history = HISTORY.lock().unwrap();
        if let Some(folder) = &history.folder
            && let Err(error) = append(folder, &entry)
        {
            history.error = Some(format!("Could not save logs to disk. {error}"));
            history.folder = None;
        }
        history.push(entry);
        drop(history);
        REVISION.send_modify(|revision| *revision = revision.wrapping_add(1));
    }
}

pub fn init(folder: PathBuf) {
    let mut history = HISTORY.lock().unwrap();
    if let Err(error) = history.load(folder) {
        history.error = Some(format!("Could not load log history. {error}"));
    }
    drop(history);
    let filter = tracing_subscriber::filter::filter_fn(|meta| {
        meta.is_event()
            && meta.target().starts_with("audexis")
            && *meta.level() <= tracing::Level::INFO
    });
    if let Err(error) = tracing_subscriber::registry()
        .with(LogLayer.with_filter(filter))
        .try_init()
    {
        HISTORY.lock().unwrap().error = Some(format!("Could not start logging. {error}"));
    }
}

pub fn open_folder() -> Result<(), String> {
    let folder = HISTORY
        .lock()
        .unwrap()
        .folder
        .clone()
        .ok_or("Log folder unavailable")?;
    open::that(folder).map_err(|e| e.to_string())
}
