use crate::auth::{self, StoredTokens};
use crate::models::*;
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;

const API_BASE: &str = "https://api.spotify.com/v1";

#[derive(Clone)]
pub struct SpotifyClient {
    http: Client,
    tokens: Arc<Mutex<StoredTokens>>,
}

impl SpotifyClient {
    pub fn new(tokens: StoredTokens) -> Self {
        Self {
            http: Client::new(),
            tokens: Arc::new(Mutex::new(tokens)),
        }
    }

    pub async fn get_valid_token(&self) -> Result<String, String> {
        let mut guard = self.tokens.lock().await;
        if auth::is_expired(&guard) {
            let refreshed = auth::refresh_tokens(&guard).await?;
            *guard = refreshed;
        }
        Ok(guard.access_token.clone())
    }

    async fn request_empty(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<(), String> {
        let token = self.get_valid_token().await?;
        let url = format!("{API_BASE}{path}");
        let mut req = self.http.request(method.clone(), &url).bearer_auth(token);
        if let Some(b) = body {
            req = req.json(&b);
        } else if matches!(method, Method::POST | Method::PUT | Method::DELETE) {
            req = req.header(reqwest::header::CONTENT_LENGTH, 0);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("Error de conexión: {e}"))?;

        if resp.status().is_success() || resp.status() == StatusCode::NO_CONTENT {
            return Ok(());
        }

        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        Err(format_api_error(status, &text))
    }

    async fn request_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
    ) -> Result<Option<T>, String> {
        let url = format!("{API_BASE}{path}");
        for attempt in 0..3 {
            let token = self.get_valid_token().await?;
            let resp = self
                .http
                .request(method.clone(), &url)
                .bearer_auth(token)
                .send()
                .await
                .map_err(|e| format!("Error de conexión: {e}"))?;

            if resp.status() == StatusCode::TOO_MANY_REQUESTS {
                let wait_secs = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(2);
                if wait_secs <= 10 && attempt < 2 {
                    tokio::time::sleep(std::time::Duration::from_secs(wait_secs.max(1))).await;
                    continue;
                }
                let wait_msg = if wait_secs >= 3600 {
                    format!("~{} h", (wait_secs + 1800) / 3600)
                } else if wait_secs >= 60 {
                    format!("~{} min", (wait_secs + 30) / 60)
                } else {
                    format!("{wait_secs} s")
                };
                return Err(format!(
                    "Límite temporal de Spotify Web API (429, reintentar en {wait_msg})."
                ));
            }

            if resp.status() == StatusCode::NO_CONTENT {
                return Ok(None);
            }

            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                return Err(format_api_error(status, &text));
            }

            let parsed = resp
                .json::<T>()
                .await
                .map_err(|e| format!("Error leyendo respuesta de Spotify: {e}"))?;
            return Ok(Some(parsed));
        }
        Err("Límite de peticiones de Spotify (429). Intenta en unos segundos.".to_string())
    }

    pub async fn get_me(&self) -> Result<UserProfile, String> {
        self.request_json::<UserProfile>(Method::GET, "/me")
            .await?
            .ok_or_else(|| "Respuesta vacía de /me".to_string())
    }

    pub async fn get_playlists(&self) -> Result<Vec<Playlist>, String> {
        let page: Paging<Option<Playlist>> = self
            .request_json(Method::GET, "/me/playlists?limit=50")
            .await?
            .ok_or_else(|| "Respuesta vacía de playlists".to_string())?;
        Ok(page.items.into_iter().flatten().collect())
    }

    pub async fn get_playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>, String> {
        let mut all_tracks = Vec::new();
        let mut offset = 0u32;
        let mut use_legacy = false;
        loop {
            let endpoint = if use_legacy { "tracks" } else { "items" };
            let path = format!("/playlists/{playlist_id}/{endpoint}?limit=100&offset={offset}");
            let page_res: Result<Option<Paging<PlaylistTrackItem>>, String> =
                self.request_json(Method::GET, &path).await;

            let page = match page_res {
                Ok(Some(p)) => p,
                Ok(None) => return Err("Respuesta vacía de canciones".to_string()),
                Err(e) if !use_legacy && offset == 0 => {
                    use_legacy = true;
                    let legacy_path =
                        format!("/playlists/{playlist_id}/tracks?limit=100&offset={offset}");
                    match self
                        .request_json::<Paging<PlaylistTrackItem>>(Method::GET, &legacy_path)
                        .await
                    {
                        Ok(Some(p)) => p,
                        Ok(None) => return Err("Respuesta vacía de canciones".to_string()),
                        Err(_) => return Err(e),
                    }
                }
                Err(e) => return Err(e),
            };

            let count = page.items.len();
            all_tracks.extend(page.items.into_iter().filter_map(|i| i.track));
            if count < 100 || all_tracks.len() >= 1000 {
                break;
            }
            offset += 100;
        }
        Ok(all_tracks)
    }

    pub async fn create_playlist(
        &self,
        user_id: &str,
        name: &str,
        description: &str,
        public: bool,
    ) -> Result<Playlist, String> {
        let token = self.get_valid_token().await?;
        let body = json!({
            "name": name,
            "description": description,
            "public": public,
        });

        let me_url = format!("{API_BASE}/me/playlists");
        let resp = self
            .http
            .post(&me_url)
            .bearer_auth(&token)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Error de conexión: {e}"))?;

        let resp = if resp.status().is_success() {
            resp
        } else {
            let legacy_url = format!("{API_BASE}/users/{user_id}/playlists");
            self.http
                .post(&legacy_url)
                .bearer_auth(&token)
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("Error de conexión: {e}"))?
        };

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(format_api_error(status, &text));
        }
        resp.json::<Playlist>()
            .await
            .map_err(|e| format!("Error leyendo playlist creada: {e}"))
    }

    pub async fn add_tracks_to_playlist(
        &self,
        playlist_id: &str,
        uris: Vec<String>,
    ) -> Result<(), String> {
        let body = json!({ "uris": uris });
        let items_path = format!("/playlists/{playlist_id}/items");
        match self.request_empty(Method::POST, &items_path, Some(body.clone())).await {
            Ok(()) => Ok(()),
            Err(_) => {
                let path = format!("/playlists/{playlist_id}/tracks");
                self.request_empty(Method::POST, &path, Some(body)).await
            }
        }
    }

    pub async fn remove_tracks_from_playlist(
        &self,
        playlist_id: &str,
        uris: Vec<String>,
    ) -> Result<(), String> {
        let items_json: Vec<_> = uris.iter().map(|u| json!({ "uri": u })).collect();
        let items_body = json!({ "items": items_json });
        let items_path = format!("/playlists/{playlist_id}/items");
        match self.request_empty(Method::DELETE, &items_path, Some(items_body)).await {
            Ok(()) => Ok(()),
            Err(_) => {
                let tracks_json: Vec<_> = uris.into_iter().map(|u| json!({ "uri": u })).collect();
                let body = json!({ "tracks": tracks_json });
                let path = format!("/playlists/{playlist_id}/tracks");
                self.request_empty(Method::DELETE, &path, Some(body)).await
            }
        }
    }

    pub async fn get_album_tracks(
        &self,
        album_id: &str,
        album_info: AlbumSimple,
    ) -> Result<Vec<Track>, String> {
        let path = format!("/albums/{album_id}/tracks?limit=50");
        let page: Paging<Track> = self
            .request_json(Method::GET, &path)
            .await?
            .ok_or_else(|| "Respuesta vacía del álbum".to_string())?;
        Ok(page
            .items
            .into_iter()
            .map(|mut t| {
                if t.album.is_none() {
                    t.album = Some(album_info.clone());
                }
                t
            })
            .collect())
    }

    pub async fn get_saved_tracks_page(
        &self,
        offset: u32,
        limit: u32,
    ) -> Result<(Vec<Track>, Option<u32>), String> {
        let lim = limit.min(50);
        let path = format!("/me/tracks?limit={lim}&offset={offset}");
        let page: Paging<SavedTrackItem> = self
            .request_json(Method::GET, &path)
            .await?
            .ok_or_else(|| "Respuesta vacía de Tus Me Gusta".to_string())?;
        let tracks = page.items.into_iter().map(|i| i.track).collect();
        Ok((tracks, page.total))
    }

    pub async fn get_artist(&self, artist_id: &str) -> Result<Artist, String> {
        let path = format!("/artists/{artist_id}");
        self.request_json(Method::GET, &path)
            .await?
            .ok_or_else(|| "Respuesta vacía del artista".to_string())
    }

    pub async fn get_artist_top_tracks(&self, artist_id: &str) -> Result<Vec<Track>, String> {
        let path = format!("/artists/{artist_id}/top-tracks");
        let resp: ArtistTopTracksResponse = self
            .request_json(Method::GET, &path)
            .await?
            .ok_or_else(|| "Respuesta vacía de top tracks del artista".to_string())?;
        Ok(resp.tracks)
    }

    pub async fn get_artist_albums(&self, artist_id: &str) -> Result<Vec<AlbumSimple>, String> {
        let path = format!("/artists/{artist_id}/albums?limit=10&include_groups=album,single");
        let page: Paging<AlbumSimple> = self
            .request_json(Method::GET, &path)
            .await?
            .ok_or_else(|| "Respuesta vacía de álbumes del artista".to_string())?;
        Ok(page.items)
    }

    pub async fn save_track(&self, track_id: &str) -> Result<(), String> {
        let path = format!("/me/tracks?ids={track_id}");
        self.request_empty(Method::PUT, &path, None).await
    }

    pub async fn remove_saved_track(&self, track_id: &str) -> Result<(), String> {
        let path = format!("/me/tracks?ids={track_id}");
        self.request_empty(Method::DELETE, &path, None).await
    }

    pub async fn get_saved_albums(&self) -> Result<Vec<AlbumSimple>, String> {
        let page: Paging<SavedAlbumItem> = self
            .request_json(Method::GET, "/me/albums?limit=50")
            .await?
            .ok_or_else(|| "Respuesta vacía de Álbumes".to_string())?;
        Ok(page.items.into_iter().map(|i| i.album).collect())
    }

    pub async fn save_album(&self, album_id: &str) -> Result<(), String> {
        let path = format!("/me/albums?ids={album_id}");
        match self.request_empty(Method::PUT, &path, None).await {
            Ok(()) => Ok(()),
            Err(_) => {
                let lib_path = format!("/me/library?uris=spotify:album:{album_id}");
                self.request_empty(Method::PUT, &lib_path, None).await
            }
        }
    }

    pub async fn remove_saved_album(&self, album_id: &str) -> Result<(), String> {
        let path = format!("/me/albums?ids={album_id}");
        match self.request_empty(Method::DELETE, &path, None).await {
            Ok(()) => Ok(()),
            Err(_) => {
                let lib_path = format!("/me/library?uris=spotify:album:{album_id}");
                self.request_empty(Method::DELETE, &lib_path, None).await
            }
        }
    }

    pub async fn get_recently_played(&self) -> Result<Vec<Track>, String> {
        let page: Paging<PlayHistoryItem> = self
            .request_json(Method::GET, "/me/player/recently-played?limit=20")
            .await?
            .ok_or_else(|| "Respuesta vacía de recientes".to_string())?;
        Ok(page.items.into_iter().map(|i| i.track).collect())
    }

    pub async fn get_top_tracks(&self) -> Result<Vec<Track>, String> {
        let page: Paging<Track> = self
            .request_json(Method::GET, "/me/top/tracks?limit=20&time_range=short_term")
            .await?
            .ok_or_else(|| "Respuesta vacía de top tracks".to_string())?;
        Ok(page.items)
    }

    pub async fn search(&self, query: &str) -> Result<SearchResponse, String> {
        let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        let path = format!("/search?q={encoded}&type=track,album,artist,playlist&limit=10");
        self.request_json(Method::GET, &path)
            .await?
            .ok_or_else(|| "Respuesta vacía de búsqueda".to_string())
    }

    pub async fn get_playback_state(&self) -> Result<Option<PlaybackState>, String> {
        self.request_json(Method::GET, "/me/player").await
    }

    pub async fn get_devices(&self) -> Result<Vec<Device>, String> {
        let resp: Option<DevicesResponse> = self
            .request_json(Method::GET, "/me/player/devices")
            .await?;
        Ok(resp.map(|r| r.devices).unwrap_or_default())
    }

    pub async fn get_queue(&self) -> Result<QueueResponse, String> {
        Ok(self
            .request_json(Method::GET, "/me/player/queue")
            .await?
            .unwrap_or_default())
    }

    pub async fn transfer_playback(&self, device_id: &str) -> Result<(), String> {
        let body = json!({
            "device_ids": [device_id],
            "play": true
        });
        self.request_empty(Method::PUT, "/me/player", Some(body))
            .await
    }

    async fn play_with_fallback(
        &self,
        body: serde_json::Value,
        device_id: Option<&str>,
    ) -> Result<(), String> {
        let initial_path = match device_id {
            Some(id) => format!("/me/player/play?device_id={id}"),
            None => "/me/player/play".to_string(),
        };

        let first_err = match self
            .request_empty(Method::PUT, &initial_path, Some(body.clone()))
            .await
        {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };

        // Fallback: query live devices, pick active or first available, transfer & retry
        if let Ok(devices) = self.get_devices().await {
            let target = devices
                .iter()
                .find(|d| d.is_active)
                .or_else(|| devices.first())
                .and_then(|d| d.id.as_deref());

            if let Some(id) = target {
                let _ = self.transfer_playback(id).await;
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                let retry_path = format!("/me/player/play?device_id={id}");
                return self
                    .request_empty(Method::PUT, &retry_path, Some(body))
                    .await
                    .map_err(|_| first_err);
            }
        }

        Err(first_err)
    }

    pub async fn play_tracks(
        &self,
        uris: Vec<String>,
        device_id: Option<&str>,
    ) -> Result<(), String> {
        self.play_with_fallback(json!({ "uris": uris }), device_id)
            .await
    }

    pub async fn play_context(
        &self,
        context_uri: &str,
        offset_uri: Option<&str>,
        device_id: Option<&str>,
    ) -> Result<(), String> {
        let body = if let Some(uri) = offset_uri {
            json!({
                "context_uri": context_uri,
                "offset": { "uri": uri }
            })
        } else {
            json!({ "context_uri": context_uri })
        };
        self.play_with_fallback(body, device_id).await
    }

    pub async fn resume(&self) -> Result<(), String> {
        self.request_empty(Method::PUT, "/me/player/play", None)
            .await
    }

    pub async fn pause(&self) -> Result<(), String> {
        self.request_empty(Method::PUT, "/me/player/pause", None)
            .await
    }

    pub async fn next_track(&self) -> Result<(), String> {
        self.request_empty(Method::POST, "/me/player/next", None)
            .await
    }

    pub async fn prev_track(&self) -> Result<(), String> {
        self.request_empty(Method::POST, "/me/player/previous", None)
            .await
    }

    pub async fn seek(&self, position_ms: u64) -> Result<(), String> {
        let path = format!("/me/player/seek?position_ms={position_ms}");
        self.request_empty(Method::PUT, &path, None).await
    }

    pub async fn set_volume(&self, volume_percent: u32) -> Result<(), String> {
        let vol = volume_percent.min(100);
        let path = format!("/me/player/volume?volume_percent={vol}");
        self.request_empty(Method::PUT, &path, None).await
    }

    pub async fn set_shuffle(&self, state: bool) -> Result<(), String> {
        let path = format!("/me/player/shuffle?state={state}");
        self.request_empty(Method::PUT, &path, None).await
    }

    pub async fn set_repeat(&self, state: &str) -> Result<(), String> {
        let path = format!("/me/player/repeat?state={state}");
        self.request_empty(Method::PUT, &path, None).await
    }

    pub async fn add_to_queue(&self, uri: &str) -> Result<(), String> {
        let encoded: String = url::form_urlencoded::byte_serialize(uri.as_bytes()).collect();
        let path = format!("/me/player/queue?uri={encoded}");
        self.request_empty(Method::POST, &path, None).await
    }
}

fn format_api_error(status: StatusCode, body: &str) -> String {
    if status == StatusCode::FORBIDDEN && body.contains("PREMIUM_REQUIRED") {
        return "Spotify requiere cuenta Premium para controlar la reproducción desde la API.".to_string();
    }
    if status == StatusCode::FORBIDDEN && body.contains("Restriction violated") {
        return "El dispositivo seleccionado rechazó el comando (Restriction violated). Si usas un reproductor de terceros o está inactivo, abre Spotify oficial (PC/móvil/web) o dale Play una vez allí y vuelve a intentarlo.".to_string();
    }
    if status == StatusCode::NOT_FOUND && body.contains("NO_ACTIVE_DEVICE") {
        return "No hay ningún dispositivo Spotify activo. Abre Spotify en tu PC o móvil y selecciona un dispositivo abajo a la derecha.".to_string();
    }
    if status == StatusCode::UNAUTHORIZED {
        return "Sesión expirada o sin permisos. Vuelve a iniciar sesión.".to_string();
    }
    format!("Error de Spotify ({status}): {body}")
}
