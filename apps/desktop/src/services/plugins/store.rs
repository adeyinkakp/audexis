use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex, RwLock, atomic::Ordering},
};
use tokio::sync::{broadcast, watch};

const BASE: &str = "https://raw.githubusercontent.com/adeyinkakp/audexis/main/plugins";
const BUNDLED: &str = include_str!("../../../../../plugins/registry.json");
const MAX_CODE: usize = 1024 * 1024;
const MAX_INDEX: usize = 2 * 1024 * 1024;
pub type Values = BTreeMap<String, serde_json::Value>;
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub key: String,
    pub label: String,
    pub default: serde_json::Value,
    #[serde(default)]
    pub options: Vec<String>,
}
impl Setting {
    pub fn valid(&self, value: &serde_json::Value) -> bool {
        if self.default.is_boolean() {
            return self.options.is_empty() && value.is_boolean();
        }
        self.default.is_string()
            && value.as_str().is_some_and(|s| {
                s.len() <= 4096 && (self.options.is_empty() || self.options.contains(&s.to_owned()))
            })
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Listing {
    folder: String,
    manifest: String,
    readme: String,
    sha256: String,
}

#[derive(Clone, PartialEq)]
pub struct Package {
    listing: Listing,
    pub info: Manifest,
}
fn key(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_".contains(&c))
}

impl Package {
    fn installed(listing: Listing) -> Result<Self> {
        Self::parse(listing.clone()).or_else(|error| {
            let mut raw: serde_json::Value =
                serde_json::from_str(&listing.manifest).map_err(|_| error.clone())?;
            *raw.get_mut("permissions").ok_or(error)? = serde_json::json!({});
            let mut package = Self::parse(Listing {
                manifest: raw.to_string(),
                ..listing.clone()
            })?;
            package.listing = listing;
            Ok(package)
        })
    }
    fn parse(listing: Listing) -> Result<Self> {
        let info = validate_manifest(&listing.manifest)?;
        if !key(&info.id)
            || !key(&listing.folder)
            || listing.sha256.len() != 64
            || !listing.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || listing.readme.trim().is_empty()
            || listing.readme.len() > 65536
            || listing.manifest.len() > 32768
        {
            return Err("Invalid plugin listing or missing README".into());
        }
        semver::Version::parse(&info.version).map_err(|e| e.to_string())?;
        let mut keys = HashSet::new();
        for field in &info.settings {
            if field.key.is_empty()
                || field.label.trim().is_empty()
                || !keys.insert(&field.key)
                || !field.valid(&field.default)
            {
                return Err(format!("Invalid setting {}", field.key));
            }
        }
        Ok(Self { info, listing })
    }
    pub fn readme(&self) -> &str {
        &self.listing.readme
    }
    pub fn newer_than(&self, other: &Self) -> bool {
        self.info.id == other.info.id
            && semver::Version::parse(&self.info.version)
                .unwrap()
                .cmp_precedence(&semver::Version::parse(&other.info.version).unwrap())
                .is_gt()
    }
    pub fn values(&self, old: &Values) -> Values {
        self.info
            .settings
            .iter()
            .map(|f| {
                (
                    f.key.clone(),
                    old.get(&f.key)
                        .filter(|v| f.valid(v))
                        .unwrap_or(&f.default)
                        .clone(),
                )
            })
            .collect()
    }
    fn verify(&self, code: &str) -> Result<()> {
        let mut hash = Sha256::new();
        for text in [&self.listing.manifest[..], &self.listing.readme, code] {
            hash.update((text.len() as u64).to_be_bytes());
            hash.update(text.as_bytes());
        }
        if format!("{:x}", hash.finalize()) != self.listing.sha256 {
            return Err("Plugin SHA-256 verification failed".into());
        }
        Ok(())
    }
    fn source(&self) -> Result<String> {
        const SOURCES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/plugin_sources.rs"));
        if let Some((_, code)) = SOURCES
            .iter()
            .find(|(folder, _)| *folder == self.listing.folder)
            && self.verify(code).is_ok()
        {
            return Ok((*code).into());
        }
        let code = fetch(&format!("{}/index.js", self.listing.folder), MAX_CODE)?;
        self.verify(&code)?;
        Ok(code)
    }
}

fn fetch(file: &str, limit: usize) -> Result<String> {
    let response = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?
        .get(format!("{BASE}/{file}"))
        .send()
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    read(response, limit)
}
fn read(reader: impl Read, limit: usize) -> Result<String> {
    let mut data = String::new();
    reader
        .take(limit as u64 + 1)
        .read_to_string(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > limit {
        return Err("Plugin file too large".into());
    }
    Ok(data)
}
pub(super) fn local(path: &Path, limit: usize) -> Result<String> {
    if !path
        .symlink_metadata()
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err("Expected a regular file".into());
    }
    read(fs::File::open(path).map_err(|e| e.to_string())?, limit)
}
fn catalog(json: &str) -> Result<Vec<Package>> {
    let entries: Vec<Listing> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut ids = HashSet::new();
    let mut packages = vec![];
    for listing in entries {
        let p = Package::parse(listing)?;
        if !ids.insert(p.info.id.clone()) {
            return Err(format!("Duplicate plugin ID {}", p.info.id));
        }
        packages.push(p);
    }
    Ok(packages)
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    listing: Listing,
    enabled: bool,
    settings: Values,
}
#[derive(Clone)]
pub struct Installed {
    pub package: Package,
    pub enabled: bool,
    pub settings: Values,
    pub error: Option<String>,
    worker: Option<Arc<TrackPlugin>>,
}
#[derive(Default, Clone)]
pub struct Snapshot {
    pub installed: BTreeMap<String, Installed>,
    pub available: Vec<Package>,
    pub errors: Vec<String>,
}
pub struct Manager {
    dir: PathBuf,
    data: RwLock<Snapshot>,
    lock: Mutex<()>,
    revision: watch::Sender<u64>,
    pub notices: broadcast::Sender<String>,
}
pub enum Change {
    Refresh,
    Install(Box<Package>),
    Enable(String, bool),
    Save(String, Values),
    Remove(String),
}

pub(super) fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let write = || -> io::Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        tmp.write_all(data)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    };
    write().map_err(|e| e.to_string())
}

impl Manager {
    pub fn new(dir: PathBuf) -> Self {
        let mut manager = Self {
            dir,
            data: Default::default(),
            lock: Mutex::new(()),
            revision: watch::channel(0).0,
            notices: broadcast::channel(16).0,
        };
        let mut data = Snapshot::default();
        match catalog(BUNDLED) {
            Ok(entries) => data.available = entries,
            Err(e) => data.errors.push(e),
        }
        let path = manager.dir.join("installed.json");
        if path.exists() {
            match local(&path, MAX_INDEX * 4)
                .and_then(|s| serde_json::from_str::<Vec<Record>>(&s).map_err(|e| e.to_string()))
            {
                Ok(records) => {
                    let mut seen = HashSet::new();
                    let mut packages = vec![];
                    for record in records {
                        match Package::installed(record.listing) {
                            Ok(package) => {
                                let id = package.info.id.clone();
                                if !seen.insert(id.clone()) {
                                    data.errors.push(format!("Duplicate installed plugin {id}"));
                                    break;
                                }
                                packages.push((id, package, record.enabled, record.settings));
                            }
                            Err(e) => data.errors.push(e),
                        }
                    }
                    if data.errors.is_empty() {
                        for (id, package, enabled, settings) in packages {
                            let mut item = Installed {
                                settings: package.values(&settings),
                                package,
                                enabled,
                                worker: None,
                                error: None,
                            };
                            if enabled && let Err(e) = manager.start(&mut item) {
                                tracing::error!(plugin=%id,error=%e,"Could not start plugin");
                                item.error = Some(e);
                            }
                            data.installed.insert(id, item);
                        }
                    }
                }
                Err(e) => data
                    .errors
                    .push(format!("Invalid installed plugin registry: {e}")),
            }
        }
        for error in &data.errors {
            tracing::error!(%error,"Plugin registry unavailable");
        }
        manager.data = RwLock::new(data);
        manager
    }
    fn package_path(&self, p: &Package) -> PathBuf {
        self.dir.join(format!("{}-{}", p.info.id, p.listing.sha256))
    }
    fn storage_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("storage-{id}.json"))
    }
    fn start(&self, item: &mut Installed) -> Result<()> {
        let p = &item.package;
        validate_manifest(&p.listing.manifest)
            .map_err(|_| "Unsupported plugin permissions. Update this plugin to continue.")?;
        let dir = self.package_path(p);
        if !dir.symlink_metadata().map_err(|e| e.to_string())?.is_dir()
            || local(&dir.join("manifest.json"), 32768)? != p.listing.manifest
            || local(&dir.join("README.md"), 65536)? != p.listing.readme
        {
            return Err("Installed plugin metadata changed".into());
        }
        let code = local(&dir.join("index.js"), MAX_CODE)?;
        p.verify(&code)?;
        item.worker = Some(Arc::new(load(
            &p.info,
            code,
            item.settings.clone(),
            self.storage_path(&p.info.id),
            self.notices.clone(),
        )?));
        Ok(())
    }
    pub fn snapshot(&self) -> Snapshot {
        self.data.read().unwrap().clone()
    }
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.revision.subscribe()
    }
    pub fn active(&self) -> Vec<Arc<TrackPlugin>> {
        self.data
            .read()
            .unwrap()
            .installed
            .values()
            .filter_map(|p| p.worker.clone())
            .collect()
    }
    pub fn get(&self, key: usize) -> Result<Arc<TrackPlugin>> {
        self.active()
            .into_iter()
            .find(|p| p.key == key)
            .ok_or("Plugin is no longer active".into())
    }
    pub fn change(&self, change: Change) -> Result<()> {
        let _lock = self.lock.lock().map_err(|_| "Store unavailable")?;
        let mut data = self.snapshot();
        if !data.errors.is_empty() {
            return Err(data.errors.join("\n"));
        }
        if matches!(change, Change::Refresh) {
            let available = catalog(&fetch("registry.json", MAX_INDEX)?)?;
            self.data.write().unwrap().available = available;
            self.revision.send_modify(|n| *n += 1);
            return Ok(());
        }
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let id = match &change {
            Change::Install(p) => p.info.id.clone(),
            Change::Save(id, _) | Change::Enable(id, _) | Change::Remove(id) => id.clone(),
            Change::Refresh => unreachable!(),
        };
        let previous = data.installed.remove(&id);
        let mut next = match change {
            Change::Install(p) => {
                let p = *p;
                if !data.available.contains(&p)
                    || previous
                        .as_ref()
                        .is_some_and(|old| !p.newer_than(&old.package))
                {
                    return Err("The store changed. Reopen the listing before installing.".into());
                }
                let code = p.source()?;
                let dir = self.package_path(&p);
                let temp = tempfile::tempdir_in(&self.dir).map_err(|e| e.to_string())?;
                for (name, text) in [
                    ("manifest.json", &p.listing.manifest),
                    ("README.md", &p.listing.readme),
                    ("index.js", &code),
                ] {
                    fs::write(temp.path().join(name), text).map_err(|e| e.to_string())?;
                }
                if dir.exists() {
                    fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
                }
                fs::rename(temp.path(), dir).map_err(|e| e.to_string())?;
                let settings = p.values(
                    &previous
                        .as_ref()
                        .map(|x| x.settings.clone())
                        .unwrap_or_default(),
                );
                Some(Installed {
                    enabled: previous.as_ref().is_none_or(|x| x.enabled),
                    package: p,
                    settings,
                    error: None,
                    worker: None,
                })
            }
            change => {
                let mut item = previous.clone().ok_or("Plugin no longer installed")?;
                item.worker = None;
                item.error = None;
                match change {
                    Change::Remove(_) => None,
                    Change::Enable(_, enabled) => {
                        item.enabled = enabled;
                        Some(item)
                    }
                    Change::Save(_, values) => {
                        if item.package.values(&values) != values {
                            return Err("Invalid plugin settings".into());
                        }
                        item.settings = values;
                        Some(item)
                    }
                    _ => unreachable!(),
                }
            }
        };
        if let Some(item) = next.as_mut()
            && item.enabled
        {
            self.start(item)?;
        }
        if let Some(item) = next {
            data.installed.insert(id.clone(), item);
        }
        let records: Vec<_> = data
            .installed
            .values()
            .map(|item| Record {
                listing: item.package.listing.clone(),
                enabled: item.enabled,
                settings: item.settings.clone(),
            })
            .collect();
        let bytes = serde_json::to_vec(&records).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_INDEX * 4 {
            return Err("Installed plugin registry full".into());
        }
        atomic(&self.dir.join("installed.json"), &bytes)?;
        let current = data.installed.get(&id);
        if let Some(old) = previous {
            if let Some(worker) = old.worker {
                worker.live.store(false, Ordering::Release);
            }
            if current.is_none_or(|item| item.package != old.package) {
                let dir = self.package_path(&old.package);
                if dir.exists()
                    && let Err(error) = fs::remove_dir_all(dir)
                {
                    tracing::warn!(plugin=%id,%error,"Could not remove old plugin files");
                }
            }
            if current.is_none() {
                let file = self.storage_path(&id);
                if file.exists()
                    && let Err(error) = fs::remove_file(file)
                {
                    tracing::warn!(plugin=%id,%error,"Could not remove plugin data");
                }
            }
        }
        *self.data.write().unwrap() = data;
        self.revision.send_modify(|n| *n += 1);
        tracing::info!(plugin=%id,"Updated installed plugins");
        Ok(())
    }
}
