use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SongColumn {
    Title,
    Artist,
    Album,
    Duration,
    Format,
    FileName,
    Path,
    Size,
    Modified,
    Added,
    Plays,
    Loved,
    Metadata(String),
    Custom { key: String, kind: CustomFieldKind },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomFieldKind {
    Text,
    Url,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomFieldDefinition {
    pub id: String,
    pub title: String,
    pub key: String,
    pub kind: CustomFieldKind,
}
impl CustomFieldDefinition {
    pub fn column(&self) -> SongColumn {
        SongColumn::Custom {
            key: self.key.clone(),
            kind: self.kind,
        }
    }
    pub fn validate(&self, others: &[Self]) -> Result<(), String> {
        if self.title.trim().is_empty() || self.key.trim().is_empty() {
            return Err("Enter a display title and metadata key.".into());
        }
        if self.key.contains(['=', '\0']) || self.title.contains('\0') {
            return Err("Metadata keys cannot contain '=' or NUL characters.".into());
        }
        if others
            .iter()
            .any(|f| f.id != self.id && f.column() == self.column())
        {
            return Err("This metadata key is already defined for that field type.".into());
        }
        Ok(())
    }
}
impl SongColumn {
    pub fn storage_key(&self, format: &str) -> Option<String> {
        match self {
            Self::Metadata(key) => Some(key.clone()),
            Self::Custom { key, kind } => {
                let (kind, key) = match format {
                    "FLAC" | "Ogg" => (CustomFieldKind::Text, key.to_uppercase()),
                    "Itunes" => (
                        CustomFieldKind::Text,
                        key.strip_prefix("----:com.apple.iTunes:")
                            .unwrap_or(key)
                            .to_string(),
                    ),
                    _ => (*kind, key.clone()),
                };
                Some(format!(
                    "custom:{}:{key}",
                    if kind == CustomFieldKind::Text {
                        "text"
                    } else {
                        "url"
                    }
                ))
            }
            _ => None,
        }
    }
    pub fn default_width(&self) -> u16 {
        match self {
            Self::Title => 240,
            Self::Artist => 180,
            Self::Album => 200,
            Self::Duration | Self::Format | Self::Plays | Self::Loved => 90,
            Self::Path => 320,
            Self::FileName => 220,
            Self::Size => 110,
            _ => 180,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableColumn {
    pub column: SongColumn,
    pub width: u16,
}
impl TableColumn {
    pub fn new(column: SongColumn) -> Self {
        Self {
            width: column.default_width(),
            column,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SongsTableConfig {
    pub columns: Vec<TableColumn>,
    pub hidden_columns: Vec<TableColumn>,
    pub sort: SongColumn,
    pub descending: bool,
}
impl Default for SongsTableConfig {
    fn default() -> Self {
        Self {
            columns: [
                SongColumn::Title,
                SongColumn::Artist,
                SongColumn::Album,
                SongColumn::Duration,
                SongColumn::Format,
            ]
            .into_iter()
            .map(TableColumn::new)
            .collect(),
            hidden_columns: Vec::new(),
            sort: SongColumn::Title,
            descending: false,
        }
    }
}
impl SongsTableConfig {
    pub fn move_column(&mut self, source: &SongColumn, target: &SongColumn) -> bool {
        let Some(from) = self.columns.iter().position(|c| &c.column == source) else {
            return false;
        };
        let Some(to) = self.columns.iter().position(|c| &c.column == target) else {
            return false;
        };
        if from == to {
            return false;
        }
        let column = self.columns.remove(from);
        self.columns.insert(to, column);
        true
    }

    pub fn normalize(&mut self) {
        if self.columns.is_empty() {
            let title = self
                .hidden_columns
                .iter()
                .position(|c| c.column == SongColumn::Title)
                .map(|index| self.hidden_columns.remove(index))
                .unwrap_or_else(|| TableColumn::new(SongColumn::Title));
            self.columns.push(title);
        }
        let mut seen = std::collections::HashSet::new();
        self.columns.retain(|c| seen.insert(c.column.clone()));
        self.hidden_columns
            .retain(|c| seen.insert(c.column.clone()));
        for col in self
            .columns
            .iter_mut()
            .chain(self.hidden_columns.iter_mut())
        {
            col.width = col.width.clamp(64, 1200);
        }
    }
    pub fn toggle(&mut self, column: SongColumn) {
        if let Some(index) = self.columns.iter().position(|c| c.column == column) {
            if self.columns.len() > 1 {
                self.hidden_columns.push(self.columns.remove(index));
            }
        } else {
            let col = self
                .hidden_columns
                .iter()
                .position(|c| c.column == column)
                .map(|index| self.hidden_columns.remove(index))
                .unwrap_or_else(|| TableColumn::new(column));
            self.columns.push(col);
        }
    }
}
