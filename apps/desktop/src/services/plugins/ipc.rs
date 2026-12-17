use std::{collections::HashMap, io, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    runtime::{Builder, Runtime},
    time::timeout,
};

#[cfg(unix)]
type Stream = tokio::net::UnixStream;
#[cfg(windows)]
type Stream = tokio::net::windows::named_pipe::NamedPipeClient;

pub(super) const MAX_BYTES: usize = 64 * 1024;

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && !name.ends_with('.')
}

pub(super) fn validate(names: &[String]) -> Result<(), String> {
    for name in names {
        if !valid_name(name.strip_suffix("-*").unwrap_or(name)) {
            return Err(format!("Invalid local IPC endpoint {name}"));
        }
    }
    Ok(())
}

fn allowed(names: &[String], name: &str) -> bool {
    valid_name(name)
        && names.iter().any(|pattern| {
            pattern == name
                || pattern
                    .strip_suffix('*')
                    .and_then(|prefix| name.strip_prefix(prefix))
                    .is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                    })
        })
}

#[cfg(unix)]
async fn connect(name: &str) -> io::Result<Stream> {
    use std::os::unix::fs::FileTypeExt;
    let dirs = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .chain([std::path::PathBuf::from("/tmp")]);
    for dir in dirs {
        let path = dir.join(name);
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket())
            && let Ok(socket) = Stream::connect(path).await
        {
            return Ok(socket);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Local IPC endpoint unavailable",
    ))
}

#[cfg(windows)]
async fn connect(name: &str) -> io::Result<Stream> {
    tokio::net::windows::named_pipe::ClientOptions::new().open(format!(r"\\.\pipe\{name}"))
}

pub(super) enum Command {
    Connect,
    Read(u32, u32),
    Write(u32, Vec<u8>),
    Close(u32),
}

pub(super) struct Sockets {
    runtime: Runtime,
    open: HashMap<u32, Stream>,
    next: u32,
}

impl Sockets {
    pub(super) fn new() -> io::Result<Self> {
        Ok(Self {
            runtime: Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()?,
            open: HashMap::new(),
            next: 0,
        })
    }

    pub(super) fn execute(
        &mut self,
        names: &[String],
        name: &str,
        command: &Command,
    ) -> Result<super::network::Body, String> {
        use super::network::Body;
        let id = match command {
            Command::Connect => {
                if !allowed(names, name) {
                    return Err("Missing IPC endpoint permission".into());
                }
                if self.open.len() >= 4 {
                    return Err("Too many open IPC connections".into());
                }
                let socket = self
                    .runtime
                    .block_on(async { timeout(Duration::from_millis(250), connect(name)).await })
                    .map_err(|_| "IPC connection timed out")?
                    .map_err(|e| e.to_string())?;
                self.next = self.next.checked_add(1).ok_or("IPC handle limit reached")?;
                self.open.insert(self.next, socket);
                return Ok(Body::Json(self.next.to_string().into_bytes()));
            }
            Command::Close(id) => {
                self.open.remove(id);
                return Ok(Body::Empty);
            }
            Command::Read(id, _) | Command::Write(id, _) => id,
        };
        let socket = self.open.get_mut(id).ok_or("IPC connection closed")?;
        let result = self.runtime.block_on(async {
            match command {
                Command::Read(_, ms) => {
                    let mut bytes = vec![0; MAX_BYTES];
                    match timeout(
                        Duration::from_millis((*ms).clamp(1, 500).into()),
                        socket.read(&mut bytes),
                    )
                    .await
                    {
                        Err(_) => Ok(Body::Empty),
                        Ok(Ok(0)) => Err("IPC peer disconnected".to_owned()),
                        Ok(Ok(n)) => {
                            bytes.truncate(n);
                            Ok(Body::Buffer(bytes))
                        }
                        Ok(Err(e)) => Err(e.to_string()),
                    }
                }
                Command::Write(_, bytes) => {
                    timeout(Duration::from_millis(500), socket.write_all(bytes))
                        .await
                        .map_err(|_| "IPC write timed out".to_owned())?
                        .map(|_| Body::Empty)
                        .map_err(|e| e.to_string())
                }
                _ => unreachable!(),
            }
        });
        if result.is_err() {
            self.open.remove(id);
        }
        result
    }
}
