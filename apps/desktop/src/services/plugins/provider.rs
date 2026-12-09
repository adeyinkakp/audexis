use reqwest::Url;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    SoundCloud,
    YouTube,
    Bandcamp,
}

impl Provider {
    pub fn key(self) -> &'static str {
        match self {
            Self::SoundCloud => "soundcloud",
            Self::YouTube => "youtube",
            Self::Bandcamp => "bandcamp",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::SoundCloud => "SoundCloud",
            Self::YouTube => "YouTube",
            Self::Bandcamp => "Bandcamp",
        }
    }
    pub fn from_key(key: &str) -> Result<Self, String> {
        [Self::SoundCloud, Self::YouTube, Self::Bandcamp]
            .into_iter()
            .find(|p| p.key() == key)
            .ok_or_else(|| "Unknown search provider".into())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
pub struct MediaTrack {
    pub provider: Provider,
    pub id: String,
}

impl MediaTrack {
    pub fn url(&self) -> Result<String, String> {
        match self.provider {
            Provider::SoundCloud => self
                .id
                .parse::<u64>()
                .ok()
                .filter(|id| *id > 0)
                .map(|id| format!("https://api.soundcloud.com/tracks/{id}")),
            Provider::YouTube
                if self.id.len() == 11
                    && self
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) =>
            {
                Some(format!("https://www.youtube.com/watch?v={}", self.id))
            }
            Provider::Bandcamp => bandcamp_url(&self.id),
            _ => None,
        }
        .ok_or_else(|| format!("Invalid {} track", self.provider.label()))
    }
}

fn bandcamp_url(value: &str) -> Option<String> {
    let mut url = Url::parse(value).ok()?;
    let slug = url.path().strip_prefix("/track/")?;
    if url.scheme() != "https"
        || !url.host_str()?.ends_with(".bandcamp.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || slug.is_empty()
        || slug.contains('/')
    {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}

pub(super) fn bandcamp_rows(data: serde_json::Value) -> Result<Vec<serde_json::Value>, String> {
    let items = data
        .pointer("/auto/results")
        .and_then(|v| v.as_array())
        .ok_or("Unexpected Bandcamp search response")?;
    Ok(items.iter().filter(|v|v["type"]=="t" || v["item_type"]=="t").filter_map(|v|{
        let url=["item_url_path","item_url","url"].iter().find_map(|k|{
            let path=v[k].as_str()?;
            bandcamp_url(path).or_else(|| {
                let root=v["item_url_root"].as_str()?.parse::<Url>().ok()?;
                bandcamp_url(root.join(path).ok()?.as_str())
            })
        })?;
        Some(serde_json::json!({"id":url,"title":v["name"].as_str()?,"uploader": v["band_name"].as_str().unwrap_or_default()}))
    }).take(10).collect())
}
