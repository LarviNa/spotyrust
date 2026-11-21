use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct LyricLine {
    pub time_ms: Option<u64>,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct LyricsData {
    pub track_uri: String,
    pub lines: Vec<LyricLine>,
    pub is_synced: bool,
}

#[derive(Debug, Deserialize)]
struct LrcLibResponse {
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
}

pub async fn fetch_lyrics(
    track_uri: String,
    artist: String,
    title: String,
    album: String,
    duration_ms: u64,
) -> Result<LyricsData, String> {
    let client = reqwest::Client::builder()
        .user_agent("SpotiRust/0.1.0")
        .build()
        .map_err(|e| e.to_string())?;

    let duration_secs = (duration_ms / 1000).to_string();
    let clean_title = strip_feat(&title);

    // 1. Try exact match endpoint
    let resp = client
        .get("https://lrclib.net/api/get")
        .query(&[
            ("artist_name", artist.as_str()),
            ("track_name", clean_title.as_str()),
            ("album_name", album.as_str()),
            ("duration", duration_secs.as_str()),
        ])
        .send()
        .await;

    if let Ok(r) = resp {
        if r.status().is_success() {
            if let Ok(data) = r.json::<LrcLibResponse>().await {
                if let Some(parsed) = parse_lrclib(&track_uri, data) {
                    return Ok(parsed);
                }
            }
        }
    }

    // 2. Fallback to search endpoint
    let primary_artist = artist.split(',').next().unwrap_or(&artist).trim();
    let query = format!("{primary_artist} {clean_title}");
    let search_resp = client
        .get("https://lrclib.net/api/search")
        .query(&[("q", query.as_str())])
        .send()
        .await
        .map_err(|e| format!("Error buscando letras: {e}"))?;

    if search_resp.status().is_success() {
        if let Ok(items) = search_resp.json::<Vec<LrcLibResponse>>().await {
            for item in items {
                if let Some(parsed) = parse_lrclib(&track_uri, item) {
                    return Ok(parsed);
                }
            }
        }
    }

    Err("No se encontraron letras para esta canción.".to_string())
}

fn strip_feat(title: &str) -> String {
    // Remove common "(feat. ...)" or "(with ...)" suffixes that hurt exact matching
    let lower = title.to_lowercase();
    for marker in ["(feat.", "(ft.", "(with ", " - "] {
        if let Some(idx) = lower.find(marker) {
            return title[..idx].trim().to_string();
        }
    }
    title.to_string()
}

fn parse_lrclib(track_uri: &str, data: LrcLibResponse) -> Option<LyricsData> {
    if let Some(synced) = data.synced_lyrics {
        let lines = parse_lrc(&synced);
        if !lines.is_empty() {
            return Some(LyricsData {
                track_uri: track_uri.to_string(),
                lines,
                is_synced: true,
            });
        }
    }
    if let Some(plain) = data.plain_lyrics {
        let lines: Vec<LyricLine> = plain
            .lines()
            .map(|l| LyricLine {
                time_ms: None,
                text: l.to_string(),
            })
            .collect();
        if !lines.is_empty() {
            return Some(LyricsData {
                track_uri: track_uri.to_string(),
                lines,
                is_synced: false,
            });
        }
    }
    None
}

fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for raw_line in lrc.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix('[') {
            if let Some((tag, text)) = rest.split_once(']') {
                if let Some(ms) = parse_lrc_timestamp(tag) {
                    out.push(LyricLine {
                        time_ms: Some(ms),
                        text: text.trim().to_string(),
                    });
                }
            }
        }
    }
    out
}

fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    // Format: mm:ss.xx or mm:ss.xxx
    let (mins_str, secs_str) = tag.split_once(':')?;
    let mins: u64 = mins_str.trim().parse().ok()?;
    let secs: f64 = secs_str.trim().parse().ok()?;
    Some((mins * 60 * 1000) + (secs * 1000.0) as u64)
}
