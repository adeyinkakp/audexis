use super::AppServices;
use std::{
    io,
    path::{Path, PathBuf},
};
use tokio::sync::Mutex;
use yt_dlp::client::deps::LibraryInstaller;

#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
pub enum Tool {
    #[serde(rename = "yt-dlp")]
    YtDlp,
    #[serde(rename = "ffmpeg")]
    Ffmpeg,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "FFmpeg",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "ffmpeg",
        }
    }
}

type Error = Box<dyn std::error::Error + Send + Sync>;
static TOOL_LOCK: Mutex<()> = Mutex::const_new(());

impl AppServices {
    pub async fn tool_path(&self, tool: Tool) -> Result<Option<String>, Error> {
        let _guard = TOOL_LOCK.lock().await;
        let path: Option<String> = sqlx::query_scalar(
            "SELECT executable_path FROM media_tool_installations WHERE tool = ?",
        )
        .bind(tool.key())
        .fetch_optional(&self.db.pool)
        .await?;
        match path {
            Some(path) if Path::new(&path).is_file() => Ok(Some(path)),
            _ => Ok(None),
        }
    }

    pub async fn set_tool_installed(
        &self,
        tool: Tool,
        install: bool,
    ) -> Result<Option<String>, Error> {
        let _guard = TOOL_LOCK.lock().await;
        let root = self
            .user_config_path
            .parent()
            .ok_or("Settings directory unavailable")?
            .join("media-tools");
        let dir = root.join(tool.key());
        tokio::fs::create_dir_all(&root).await?;
        if !install {
            let backup = tempfile::tempdir_in(&root)?;
            let previous = backup.path().join("previous");
            let had_previous = move_if_present(&dir, &previous).await?;
            if let Err(error) = sqlx::query("DELETE FROM media_tool_installations WHERE tool = ?")
                .bind(tool.key())
                .execute(&self.db.pool)
                .await
            {
                if had_previous {
                    restore(backup, &dir).await?;
                }
                return Err(error.into());
            }
            backup.close()?;
            return Ok(None);
        }

        let stage = tempfile::tempdir_in(&root)?;
        let installer = LibraryInstaller::new(stage.path().to_path_buf());
        let installed: PathBuf = match tool {
            Tool::YtDlp => installer.install_youtube(None).await,
            Tool::Ffmpeg => installer.install_ffmpeg(None).await,
        }
        .map_err(|error| error.to_string())?;
        let relative = installed.strip_prefix(stage.path())?;
        if !installed.is_file()
            || relative
                .components()
                .any(|p| !matches!(p, std::path::Component::Normal(_)))
        {
            return Err("did not return exec".into());
        }
        let path = dir
            .join(relative)
            .to_str()
            .ok_or("Invalid executable path")?
            .to_owned();
        let backup = tempfile::tempdir_in(&root)?;
        let previous = backup.path().join("previous");
        let had_previous = move_if_present(&dir, &previous).await?;
        let activate: Result<(), Error> = async {
            tokio::fs::rename(stage.path(), &dir).await?;
            if let Err(error) = sqlx::query("INSERT INTO media_tool_installations(tool, executable_path) VALUES (?, ?) ON CONFLICT(tool) DO UPDATE SET executable_path = excluded.executable_path")
                .bind(tool.key()).bind(&path).execute(&self.db.pool).await {
                tokio::fs::rename(&dir, stage.path()).await?;
                return Err(error.into());
            }
            Ok(())
        }.await;
        if let Err(error) = activate {
            if had_previous {
                restore(backup, &dir).await?;
            }
            return Err(error);
        }
        Ok(Some(path))
    }
}

async fn move_if_present(from: &Path, to: &Path) -> io::Result<bool> {
    match tokio::fs::rename(from, to).await {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

async fn restore(backup: tempfile::TempDir, dir: &Path) -> io::Result<()> {
    let backup = backup.keep();
    tokio::fs::rename(backup.join("previous"), dir).await?;
    tokio::fs::remove_dir(backup).await
}
