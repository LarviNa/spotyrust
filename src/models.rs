use serde::{Deserialize, Deserializer, Serialize};

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    let opt = Option::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct SpotifyImage {
    pub url: String,
    pub height: Option<u32>,
    pub width: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct UserProfile {
    pub id: String,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub product: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub images: Vec<SpotifyImage>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct ArtistSimple {
    pub id: Option<String>,
    pub name: String,
    pub uri: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub uri: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub images: Vec<SpotifyImage>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub genres: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct AlbumSimple {
    pub id: Option<String>,
    pub name: String,
    pub uri: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub images: Vec<SpotifyImage>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub artists: Vec<ArtistSimple>,
    pub release_date: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Track {
    pub id: Option<String>,
    pub name: String,
    pub uri: String,
    pub duration_ms: u64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub artists: Vec<ArtistSimple>,
    pub album: Option<AlbumSimple>,
    pub track_number: Option<u32>,
    #[serde(default)]
    pub explicit: bool,
}

impl Track {
    pub fn artist_names(&self) -> String {
        if self.artists.is_empty() {
            "Artista desconocido".to_string()
        } else {
            self.artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
    }

    pub fn album_name(&self) -> &str {
        self.album
            .as_ref()
            .map(|a| a.name.as_str())
            .unwrap_or("Álbum desconocido")
    }

    pub fn cover_url(&self) -> Option<&str> {
        self.album
            .as_ref()
            .and_then(|a| a.images.first())
            .map(|img| img.url.as_str())
    }

    pub fn cover_url_small(&self) -> Option<&str> {
        self.album
            .as_ref()
            .and_then(|a| a.images.last().or_else(|| a.images.first()))
            .map(|img| img.url.as_str())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct PlaylistOwner {
    pub id: String,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct PlaylistTracksRef {
    pub total: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub uri: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub images: Vec<SpotifyImage>,
    pub owner: Option<PlaylistOwner>,
    pub tracks: Option<PlaylistTracksRef>,
}

impl Playlist {
    pub fn cover_url(&self) -> Option<&str> {
        self.images.first().map(|img| img.url.as_str())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PlaylistTrackItem {
    #[serde(alias = "item")]
    pub track: Option<Track>,
    pub added_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SavedTrackItem {
    pub track: Track,
    pub added_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SavedAlbumItem {
    pub album: AlbumSimple,
    pub added_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PlayHistoryItem {
    pub track: Track,
    pub played_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Paging<T> {
    pub items: Vec<T>,
    pub total: Option<u32>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct SearchResponse {
    pub tracks: Option<Paging<Track>>,
    pub albums: Option<Paging<AlbumSimple>>,
    pub artists: Option<Paging<Artist>>,
    pub playlists: Option<Paging<Option<Playlist>>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct ArtistTopTracksResponse {
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Device {
    pub id: Option<String>,
    pub is_active: bool,
    pub is_private_session: Option<bool>,
    pub is_restricted: Option<bool>,
    pub name: String,
    #[serde(rename = "type")]
    pub device_type: String,
    pub volume_percent: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DevicesResponse {
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct PlaybackState {
    pub device: Option<Device>,
    pub shuffle_state: bool,
    pub repeat_state: String,
    pub is_playing: bool,
    pub progress_ms: Option<u64>,
    pub item: Option<Track>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct QueueResponse {
    pub currently_playing: Option<Track>,
    #[serde(default)]
    pub queue: Vec<Track>,
}

pub fn format_duration(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{}:{:02}", mins, secs)
}
