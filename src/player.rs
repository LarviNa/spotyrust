use crate::dsp::{EqSink, SharedDspConfig};
use crate::models::{AlbumSimple, ArtistSimple, Device, PlaybackState, SpotifyImage, Track};
use crate::settings::AudioQuality;
use librespot::core::{
    authentication::Credentials, cache::Cache, config::SessionConfig, session::Session,
    SpotifyUri,
};
use librespot::metadata::{Metadata, Playlist as LibrespotPlaylist, Track as LibrespotTrack};
use librespot::oauth::OAuthClientBuilder;
use librespot::playback::{
    audio_backend,
    config::{AudioFormat, Bitrate, PlayerConfig},
    mixer::{softmixer::SoftMixer, Mixer, MixerConfig},
    player::{Player, PlayerEvent},
};
use rand::Rng;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Clone)]
struct InternalState {
    queue: Vec<Track>,
    current_index: usize,
    history: Vec<usize>,
    forward_history: Vec<usize>,
    is_playing: bool,
    progress_ms: u64,
    last_tick: Instant,
    shuffle: bool,
    autoplay: bool,
    repeat_state: String, // "off" | "context" | "track"
    volume_percent: u32,
}

impl Default for InternalState {
    fn default() -> Self {
        Self {
            queue: Vec::new(),
            current_index: 0,
            history: Vec::new(),
            forward_history: Vec::new(),
            is_playing: false,
            progress_ms: 0,
            last_tick: Instant::now(),
            shuffle: false,
            autoplay: true,
            repeat_state: "off".to_string(),
            volume_percent: 70,
        }
    }
}

#[derive(Clone)]
pub struct SavedPlayerState {
    pub queue: Vec<Track>,
    pub current_index: usize,
    pub progress_ms: u64,
    pub shuffle: bool,
    pub autoplay: bool,
    pub repeat_state: String,
    pub volume_percent: u32,
}

#[derive(Clone)]
pub struct LocalPlayer {
    session: Session,
    player: Arc<Player>,
    mixer: SoftMixer,
    state: Arc<Mutex<InternalState>>,
    dsp: SharedDspConfig,
}

fn librespot_cache_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("spotirust")
        .join("librespot_cache")
}

impl LocalPlayer {
    pub async fn connect(
        rt: Handle,
        quality: AudioQuality,
        normalisation: bool,
        autoplay: bool,
        dsp: SharedDspConfig,
        autoplay_tx: UnboundedSender<Track>,
    ) -> Result<Self, String> {
        let session_config = SessionConfig::default();
        let cache_dir = librespot_cache_dir();
        let files_dir = cache_dir.join("files");

        let cache = Cache::new(Some(&cache_dir), Some(&cache_dir), Some(&files_dir), None)
            .map_err(|e| format!("Error creando caché de audio: {e}"))?;

        let credentials = if let Some(cached) = cache.credentials() {
            cached
        } else {
            let client_id = session_config.client_id.clone();
            let token = tokio::task::spawn_blocking(move || -> Result<String, String> {
                let oauth_client = OAuthClientBuilder::new(
                    &client_id,
                    "http://127.0.0.1:8898/login",
                    vec!["streaming"],
                )
                .open_in_browser()
                .build()
                .map_err(|e| format!("Error configurando OAuth de audio: {e}"))?;

                let t = oauth_client
                    .get_access_token()
                    .map_err(|e| format!("Error autorizando audio nativo: {e}"))?;
                Ok(t.access_token)
            })
            .await
            .map_err(|e| format!("Error interno OAuth de audio: {e}"))??;

            Credentials::with_access_token(token)
        };

        let session = Session::new(session_config, Some(cache));
        session
            .connect(credentials, true)
            .await
            .map_err(|e| format!("Error conectando motor de audio librespot: {e}"))?;

        let mixer = SoftMixer::open(MixerConfig::default())
            .map_err(|e| format!("Error iniciando mezclador de audio: {e}"))?;
        let initial_vol = (70u32 * 65535 / 100) as u16;
        mixer.set_volume(initial_vol);

        let backend = audio_backend::find(None)
            .ok_or_else(|| "No se encontró backend de audio en el sistema".to_string())?;
        let audio_format = AudioFormat::F32;

        let mut player_config = PlayerConfig::default();
        player_config.bitrate = match quality {
            AudioQuality::Low96 => Bitrate::Bitrate96,
            AudioQuality::Normal160 => Bitrate::Bitrate160,
            AudioQuality::High320 => Bitrate::Bitrate320,
        };
        player_config.normalisation = normalisation;

        let dsp_for_sink = dsp.clone();
        let player = Player::new(
            player_config,
            session.clone(),
            mixer.get_soft_volume(),
            move || Box::new(EqSink::new(backend(None, audio_format), dsp_for_sink.clone())),
        );

        let mut init_state = InternalState::default();
        init_state.autoplay = autoplay;
        let state = Arc::new(Mutex::new(init_state));
        let mut event_rx = player.get_player_event_channel();
        let state_clone = Arc::clone(&state);
        let player_clone = Arc::clone(&player);
        let dsp_events = dsp.clone();

        rt.spawn(async move {
            while let Some(event) = event_rx.recv().await {
                match event {
                    PlayerEvent::Playing { position_ms, .. } => {
                        let dur = if let Ok(mut st) = state_clone.lock() {
                            st.is_playing = true;
                            st.progress_ms = position_ms as u64;
                            st.last_tick = Instant::now();
                            st.queue
                                .get(st.current_index)
                                .map(|t| t.duration_ms)
                                .unwrap_or(0)
                        } else {
                            0
                        };
                        dsp_events.set_track_timing(dur, position_ms as u64);
                    }
                    PlayerEvent::Paused { position_ms, .. } => {
                        if let Ok(mut st) = state_clone.lock() {
                            st.is_playing = false;
                            st.progress_ms = position_ms as u64;
                            st.last_tick = Instant::now();
                        }
                    }
                    PlayerEvent::Stopped { .. } | PlayerEvent::Unavailable { .. } => {
                        if let Ok(mut st) = state_clone.lock() {
                            st.is_playing = false;
                        }
                    }
                    PlayerEvent::Seeked { position_ms, .. }
                    | PlayerEvent::PositionCorrection { position_ms, .. }
                    | PlayerEvent::PositionChanged { position_ms, .. } => {
                        let dur = if let Ok(mut st) = state_clone.lock() {
                            st.progress_ms = position_ms as u64;
                            st.last_tick = Instant::now();
                            st.queue
                                .get(st.current_index)
                                .map(|t| t.duration_ms)
                                .unwrap_or(0)
                        } else {
                            0
                        };
                        dsp_events.set_track_timing(dur, position_ms as u64);
                    }
                    PlayerEvent::TimeToPreloadNextTrack { .. } => {
                        let next_uri = {
                            let st = state_clone.lock().unwrap();
                            peek_next_uri(&st)
                        };
                        if let Some(uri_str) = next_uri {
                            if let Ok(uri) = SpotifyUri::from_uri(&uri_str) {
                                player_clone.preload(uri);
                            }
                        }
                    }
                    PlayerEvent::EndOfTrack { .. } => {
                        let (next_uri, next_dur, finished_for_autoplay) = {
                            let mut st = state_clone.lock().unwrap();
                            let next = advance_index(&mut st);
                            let dur = st
                                .queue
                                .get(st.current_index)
                                .map(|t| t.duration_ms)
                                .unwrap_or(0);
                            let seed = if next.is_none() && st.autoplay {
                                st.queue.get(st.current_index).cloned()
                            } else {
                                None
                            };
                            (next, dur, seed)
                        };
                        if let Some(uri_str) = next_uri {
                            dsp_events.set_track_timing(next_dur, 0);
                            if let Ok(uri) = SpotifyUri::from_uri(&uri_str) {
                                player_clone.load(uri, true, 0);
                            }
                        } else {
                            if let Ok(mut st) = state_clone.lock() {
                                st.is_playing = false;
                                st.progress_ms = 0;
                            }
                            if let Some(seed_track) = finished_for_autoplay {
                                let _ = autoplay_tx.send(seed_track);
                            }
                        }
                    }
                    _ => {}
                }
            }
        });

        Ok(Self {
            session,
            player,
            mixer,
            state,
            dsp,
        })
    }

    pub async fn get_playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>, String> {
        let uri_str = format!("spotify:playlist:{playlist_id}");
        let plist_uri = SpotifyUri::from_uri(&uri_str)
            .map_err(|e| format!("URI de playlist inválida: {e}"))?;

        let plist = LibrespotPlaylist::get(&self.session, &plist_uri)
            .await
            .map_err(|e| format!("Error obteniendo playlist por librespot: {e}"))?;

        let track_uris: Vec<SpotifyUri> = plist.tracks().cloned().take(500).collect();
        let mut results: Vec<Option<Track>> = vec![None; track_uris.len()];

        // Fetch track metadata concurrently in chunks of 16
        for (chunk_idx, chunk) in track_uris.chunks(16).enumerate() {
            let mut set = tokio::task::JoinSet::new();
            for (local_i, t_uri) in chunk.iter().enumerate() {
                let sess = self.session.clone();
                let uri = t_uri.clone();
                let global_i = chunk_idx * 16 + local_i;
                set.spawn(async move {
                    let meta = LibrespotTrack::get(&sess, &uri).await.ok()?;
                    Some((global_i, convert_librespot_track(meta)))
                });
            }
            while let Some(res) = set.join_next().await {
                if let Ok(Some((idx, tr))) = res {
                    results[idx] = Some(tr);
                }
            }
        }

        Ok(results.into_iter().flatten().collect())
    }

    pub fn play_tracks(&self, tracks: Vec<Track>, start_index: usize) -> Result<(), String> {
        if tracks.is_empty() {
            return Err("No hay canciones para reproducir.".to_string());
        }
        let idx = start_index.min(tracks.len() - 1);
        let uri_str = tracks[idx].uri.clone();
        let uri = SpotifyUri::from_uri(&uri_str)
            .map_err(|e| format!("URI de canción inválida ({uri_str}): {e}"))?;

        let dur_ms = tracks[idx].duration_ms;
        {
            let mut st = self.state.lock().unwrap();
            st.queue = tracks;
            st.current_index = idx;
            st.history.clear();
            st.forward_history.clear();
            st.progress_ms = 0;
            st.last_tick = Instant::now();
            st.is_playing = false;
        }

        self.dsp.set_track_timing(dur_ms, 0);
        self.player.load(uri, true, 0);
        Ok(())
    }

    pub fn pause(&self) {
        self.player.pause();
        if let Ok(mut st) = self.state.lock() {
            sync_elapsed(&mut st);
            st.is_playing = false;
        }
    }

    pub fn resume(&self) {
        self.player.play();
        if let Ok(mut st) = self.state.lock() {
            st.is_playing = true;
            st.last_tick = Instant::now();
        }
    }

    pub fn next(&self) -> Result<(), String> {
        let uri_str = {
            let mut st = self.state.lock().unwrap();
            if st.queue.is_empty() {
                return Err("No hay cola de reproducción.".to_string());
            }
            let prev_idx = st.current_index;
            st.history.push(prev_idx);
            if st.history.len() > 200 {
                st.history.remove(0);
            }
            if let Some(fwd_idx) = st.forward_history.pop().filter(|&i| i < st.queue.len()) {
                st.current_index = fwd_idx;
            } else if st.shuffle && st.queue.len() > 1 {
                let mut next_idx = rand::thread_rng().gen_range(0..st.queue.len());
                if next_idx == prev_idx {
                    next_idx = (next_idx + 1) % st.queue.len();
                }
                st.current_index = next_idx;
            } else {
                st.current_index = (st.current_index + 1) % st.queue.len();
            }
            st.progress_ms = 0;
            st.last_tick = Instant::now();
            st.is_playing = false;
            st.queue[st.current_index].uri.clone()
        };
        let uri = SpotifyUri::from_uri(&uri_str).map_err(|e| e.to_string())?;
        self.player.load(uri, true, 0);
        Ok(())
    }

    pub fn prev(&self) -> Result<(), String> {
        let uri_str = {
            let mut st = self.state.lock().unwrap();
            if st.queue.is_empty() {
                return Err("No hay cola de reproducción.".to_string());
            }
            sync_elapsed(&mut st);
            if st.progress_ms > 3500 {
                st.progress_ms = 0;
            } else if let Some(prev_idx) = st.history.pop() {
                if prev_idx < st.queue.len() {
                    let curr = st.current_index;
                    st.forward_history.push(curr);
                    if st.forward_history.len() > 200 {
                        st.forward_history.remove(0);
                    }
                    st.current_index = prev_idx;
                }
            } else {
                let curr = st.current_index;
                st.forward_history.push(curr);
                if st.current_index == 0 {
                    st.current_index = st.queue.len() - 1;
                } else {
                    st.current_index -= 1;
                }
            }
            st.progress_ms = 0;
            st.last_tick = Instant::now();
            st.is_playing = false;
            st.queue[st.current_index].uri.clone()
        };
        let uri = SpotifyUri::from_uri(&uri_str).map_err(|e| e.to_string())?;
        self.player.load(uri, true, 0);
        Ok(())
    }

    pub fn seek(&self, position_ms: u64) {
        self.player.seek(position_ms as u32);
        if let Ok(mut st) = self.state.lock() {
            st.progress_ms = position_ms;
            st.last_tick = Instant::now();
        }
    }

    pub fn set_volume(&self, volume_percent: u32) {
        let pct = volume_percent.min(100);
        let raw = (pct * 65535 / 100) as u16;
        self.mixer.set_volume(raw);
        if let Ok(mut st) = self.state.lock() {
            st.volume_percent = pct;
        }
    }

    pub fn set_shuffle(&self, shuffle: bool) {
        if let Ok(mut st) = self.state.lock() {
            st.shuffle = shuffle;
        }
    }

    pub fn is_shuffle(&self) -> bool {
        self.state.lock().map(|st| st.shuffle).unwrap_or(false)
    }

    pub fn extend_queue(&self, tracks: Vec<Track>) {
        if let Ok(mut st) = self.state.lock() {
            st.queue.extend(tracks);
        }
    }

    pub fn set_autoplay(&self, enabled: bool) {
        if let Ok(mut st) = self.state.lock() {
            st.autoplay = enabled;
        }
    }

    pub fn append_and_play(&self, tracks: Vec<Track>) -> Result<(), String> {
        if tracks.is_empty() {
            return Ok(());
        }
        let first_uri = tracks[0].uri.clone();
        let uri = SpotifyUri::from_uri(&first_uri)
            .map_err(|e| format!("URI inválida ({first_uri}): {e}"))?;
        {
            let mut st = self.state.lock().unwrap();
            let new_idx = st.queue.len();
            if !st.queue.is_empty() {
                let prev = st.current_index;
                st.history.push(prev);
            }
            st.queue.extend(tracks);
            st.current_index = new_idx;
            st.progress_ms = 0;
            st.last_tick = Instant::now();
            st.is_playing = false;
        }
        self.player.load(uri, true, 0);
        Ok(())
    }

    pub fn set_repeat(&self, state: &str) {
        if let Ok(mut st) = self.state.lock() {
            st.repeat_state = state.to_string();
        }
    }

    pub fn add_to_queue(&self, track: Track) {
        if let Ok(mut st) = self.state.lock() {
            if st.queue.is_empty() {
                st.queue.push(track);
            } else {
                let insert_at = (st.current_index + 1).min(st.queue.len());
                st.queue.insert(insert_at, track);
            }
        }
    }

    pub fn is_session_invalid(&self) -> bool {
        self.session.is_invalid()
    }

    pub fn snapshot_state(&self) -> SavedPlayerState {
        let mut st = self.state.lock().unwrap();
        sync_elapsed(&mut st);
        SavedPlayerState {
            queue: st.queue.clone(),
            current_index: st.current_index,
            progress_ms: st.progress_ms,
            shuffle: st.shuffle,
            autoplay: st.autoplay,
            repeat_state: st.repeat_state.clone(),
            volume_percent: st.volume_percent,
        }
    }

    pub fn restore_state(&self, saved: SavedPlayerState, auto_play: bool) -> Result<(), String> {
        let uri_opt = saved.queue.get(saved.current_index).map(|t| t.uri.clone());
        let dur_ms = saved
            .queue
            .get(saved.current_index)
            .map(|t| t.duration_ms)
            .unwrap_or(0);
        let pos_ms = saved.progress_ms;
        let vol = saved.volume_percent;

        {
            let mut st = self.state.lock().unwrap();
            st.queue = saved.queue;
            st.current_index = saved.current_index;
            st.progress_ms = pos_ms;
            st.last_tick = Instant::now();
            st.shuffle = saved.shuffle;
            st.autoplay = saved.autoplay;
            st.repeat_state = saved.repeat_state;
            st.is_playing = false;
        }
        self.set_volume(vol);

        if let Some(uri_str) = uri_opt {
            if let Ok(uri) = SpotifyUri::from_uri(&uri_str) {
                self.dsp.set_track_timing(dur_ms, pos_ms);
                self.player.load(uri, auto_play, pos_ms as u32);
            }
        }
        Ok(())
    }

    pub fn get_queue(&self) -> (Option<Track>, Vec<Track>) {
        let st = self.state.lock().unwrap();
        let current = st.queue.get(st.current_index).cloned();
        let upcoming = if st.current_index + 1 < st.queue.len() {
            st.queue[st.current_index + 1..].to_vec()
        } else {
            Vec::new()
        };
        (current, upcoming)
    }

    pub fn playback_state(&self) -> PlaybackState {
        let mut st = self.state.lock().unwrap();
        sync_elapsed(&mut st);
        let item = st.queue.get(st.current_index).cloned();
        PlaybackState {
            device: Some(Device {
                id: Some("local_spotirust".to_string()),
                is_active: true,
                is_private_session: Some(false),
                is_restricted: Some(false),
                name: "SpotiRust (Este PC)".to_string(),
                device_type: "Computer".to_string(),
                volume_percent: Some(st.volume_percent),
            }),
            shuffle_state: st.shuffle,
            repeat_state: st.repeat_state.clone(),
            is_playing: st.is_playing,
            progress_ms: Some(st.progress_ms),
            item,
        }
    }
}

fn sync_elapsed(st: &mut InternalState) {
    if st.is_playing {
        let elapsed = st.last_tick.elapsed().as_millis() as u64;
        let max_dur = st
            .queue
            .get(st.current_index)
            .map(|t| t.duration_ms)
            .unwrap_or(u64::MAX);
        st.progress_ms = st.progress_ms.saturating_add(elapsed).min(max_dur);
    }
    st.last_tick = Instant::now();
}

fn peek_next_uri(st: &InternalState) -> Option<String> {
    if st.queue.is_empty() {
        return None;
    }
    if st.repeat_state == "track" {
        return Some(st.queue[st.current_index].uri.clone());
    }
    if let Some(&fwd) = st.forward_history.last() {
        if let Some(t) = st.queue.get(fwd) {
            return Some(t.uri.clone());
        }
    }
    if st.shuffle {
        return None;
    }
    if st.current_index + 1 < st.queue.len() {
        Some(st.queue[st.current_index + 1].uri.clone())
    } else if st.repeat_state == "context" {
        Some(st.queue[0].uri.clone())
    } else {
        None
    }
}

fn advance_index(st: &mut InternalState) -> Option<String> {
    if st.queue.is_empty() {
        return None;
    }
    if st.repeat_state == "track" {
        st.progress_ms = 0;
        st.last_tick = Instant::now();
        return Some(st.queue[st.current_index].uri.clone());
    }
    let prev_idx = st.current_index;
    if let Some(fwd_idx) = st.forward_history.pop().filter(|&i| i < st.queue.len()) {
        st.current_index = fwd_idx;
    } else if st.shuffle && st.queue.len() > 1 {
        let mut next_idx = rand::thread_rng().gen_range(0..st.queue.len());
        if next_idx == prev_idx {
            next_idx = (next_idx + 1) % st.queue.len();
        }
        st.current_index = next_idx;
    } else if st.current_index + 1 < st.queue.len() {
        st.current_index += 1;
    } else if st.repeat_state == "context" {
        st.current_index = 0;
    } else {
        return None;
    }
    st.history.push(prev_idx);
    if st.history.len() > 200 {
        st.history.remove(0);
    }
    st.progress_ms = 0;
    st.last_tick = Instant::now();
    st.is_playing = false;
    Some(st.queue[st.current_index].uri.clone())
}

fn convert_librespot_track(t: LibrespotTrack) -> Track {
    let uri = t.id.to_uri().unwrap_or_default();
    let id = uri.rsplit(':').next().map(|s| s.to_string());

    let artists: Vec<ArtistSimple> = t
        .artists
        .iter()
        .map(|a| {
            let a_uri = a.id.to_uri().ok();
            let a_id = a_uri
                .as_deref()
                .and_then(|u| u.rsplit(':').next())
                .map(|s| s.to_string());
            ArtistSimple {
                id: a_id,
                name: a.name.clone(),
                uri: a_uri,
            }
        })
        .collect();

    let album_uri = t.album.id.to_uri().ok();
    let album_id = album_uri
        .as_deref()
        .and_then(|u| u.rsplit(':').next())
        .map(|s| s.to_string());

    let images: Vec<SpotifyImage> = t
        .album
        .covers
        .iter()
        .chain(t.album.cover_group.iter())
        .map(|img| SpotifyImage {
            url: format!("https://i.scdn.co/image/{}", img.id),
            height: Some(img.height.max(0) as u32),
            width: Some(img.width.max(0) as u32),
        })
        .collect();

    let album = AlbumSimple {
        id: album_id,
        name: t.album.name.clone(),
        uri: album_uri,
        images,
        artists: artists.clone(),
        release_date: None,
    };

    Track {
        id,
        name: t.name,
        uri,
        duration_ms: t.duration.max(0) as u64,
        artists,
        album: Some(album),
        track_number: Some(t.number.max(0) as u32),
        explicit: t.is_explicit,
    }
}
