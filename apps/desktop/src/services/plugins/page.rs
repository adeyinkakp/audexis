use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PageNode {
    Column {
        children: Vec<PageNode>,
    },
    Row {
        children: Vec<PageNode>,
    },
    Text {
        text: String,
    },
    Input {
        name: String,
        #[serde(default)]
        placeholder: String,
        submit: Option<String>,
        #[serde(default)]
        value: String,
    },
    Button {
        label: String,
        action: String,
    },
    Card {
        children: Vec<PageNode>,
    },
    Dropdown {
        name: String,
        options: Vec<String>,
        value: String,
    },
    Toggle {
        name: String,
        label: String,
        checked: bool,
    },
    Progress {
        value: f32,
    },
    Image {
        #[serde(deserialize_with = "png")]
        data: Vec<u8>,
        size: u16,
    },
    Results,
}

fn png<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<u8>, D::Error> {
    use base64::Engine;
    use serde::de::Error;
    let raw = String::deserialize(de)?;
    if raw.len() > 256 * 1024 {
        return Err(D::Error::custom("Image exceeds 256 KiB"));
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(raw.strip_prefix("data:image/png;base64,").unwrap_or(&raw))
        .map_err(D::Error::custom)?;
    let (width, height) =
        image::ImageReader::with_format(std::io::Cursor::new(&data), image::ImageFormat::Png)
            .into_dimensions()
            .map_err(D::Error::custom)?;
    if width > 1024 || height > 1024 {
        return Err(D::Error::custom("Image exceeds 1024 px"));
    }
    Ok(data)
}
impl PageNode {
    pub fn validate(&self) -> Result<(), String> {
        let mut todo = vec![(self, 0)];
        let mut count = 0;
        while let Some((node, depth)) = todo.pop() {
            count += 1;
            if count > 128 || depth > 12 {
                return Err("Plugin layout too large".into());
            }
            match node {
                Self::Column { children } | Self::Row { children } | Self::Card { children } => {
                    todo.extend(children.iter().map(|c| (c, depth + 1)))
                }
                Self::Dropdown { options, value, .. }
                    if options.len() > 64 || !options.contains(value) =>
                {
                    return Err("Invalid plugin dropdown".into());
                }
                Self::Image { size, .. } if !(1..=512).contains(size) => {
                    return Err("Invalid image size".into());
                }
                Self::Progress { value } if !(0.0..=100.).contains(value) => {
                    return Err("Invalid progress".into());
                }
                _ => (),
            }
        }
        Ok(())
    }
    pub fn inputs(&self, names: &mut Vec<(String, String)>) {
        match self {
            Self::Column { children } | Self::Row { children } | Self::Card { children } => {
                for child in children {
                    child.inputs(names);
                }
            }
            Self::Input { name, value, .. } | Self::Dropdown { name, value, .. } => {
                names.push((name.clone(), value.clone()))
            }
            Self::Toggle { name, checked, .. } => names.push((name.clone(), checked.to_string())),
            _ => (),
        }
    }
}

pub struct PageEvent {
    pub action: String,
    pub values: BTreeMap<String, String>,
}
