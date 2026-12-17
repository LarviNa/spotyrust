use crate::api::SpotifyClient;
use crate::auth::{self, DEFAULT_CLIENT_ID, REDIRECT_URI};
use crate::dsp::{SharedDspConfig, EQ_BAND_LABELS, EQ_PRESETS};
use crate::lyrics::{self, LyricsData};
use crate::models::*;
use crate::os_integration::{OsAction, OsIntegration};
use crate::player::LocalPlayer;
use crate::settings::{self, AppSettings, AudioQuality, ThemeMode};
use eframe::egui::{self, Color32, Margin, RichText, Rounding, Stroke, Vec2};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

const SPOTIFY_GREEN: Color32 = Color32::from_rgb(29, 185, 84);
const BG_BLACK: Color32 = Color32::from_rgb(0, 0, 0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HomeFilter {
    All,
    Playlists,
    Albums,
    Tracks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortOrder {
    Original,
    TitleAsc,
    ArtistAsc,
    AlbumAsc,
    DurationAsc,
    DurationDesc,
}

impl SortOrder {
    fn label(&self) -> &'static str {
        match self {
            Self::Original => "Orden original",
            Self::TitleAsc => "Título (A–Z)",
            Self::ArtistAsc => "Artista (A–Z)",
            Self::AlbumAsc => "Álbum (A–Z)",
            Self::DurationAsc => "Duración (menor)",
            Self::DurationDesc => "Duración (mayor)",
        }
    }

    fn apply(&self, tracks: &mut [Track]) {
        match self {
            Self::Original => {}
            Self::TitleAsc => tracks.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            Self::ArtistAsc => tracks.sort_by(|a, b| {
                a.artist_names()
                    .to_lowercase()
                    .cmp(&b.artist_names().to_lowercase())
            }),
            Self::AlbumAsc => tracks.sort_by(|a, b| {
                a.album_name()
                    .to_lowercase()
                    .cmp(&b.album_name().to_lowercase())
            }),
            Self::DurationAsc => tracks.sort_by_key(|t| t.duration_ms),
            Self::DurationDesc => tracks.sort_by(|a, b| b.duration_ms.cmp(&a.duration_ms)),
        }
    }
}

#[derive(Clone, Copy)]
struct Palette {
    bg_sidebar: Color32,
    bg_main: Color32,
    bg_card: Color32,
    bg_hover: Color32,
    bg_player: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    slider_rail: Color32,
    border: Color32,
    card_stroke: Stroke,
}

impl Palette {
    fn from_settings(settings: &AppSettings) -> Self {
        match settings.theme {
            ThemeMode::Dark => Self {
                bg_sidebar: Color32::from_rgb(0, 0, 0),
                bg_main: Color32::from_rgb(18, 18, 18),
                bg_card: Color32::from_rgb(24, 24, 24),
                bg_hover: Color32::from_rgb(40, 40, 40),
                bg_player: Color32::from_rgb(24, 24, 24),
                text_primary: Color32::from_rgb(255, 255, 255),
                text_secondary: Color32::from_rgb(179, 179, 179),
                slider_rail: Color32::from_rgb(72, 72, 72),
                border: Color32::from_rgb(40, 40, 40),
                card_stroke: Stroke::NONE,
            },
            ThemeMode::Light => Self {
                bg_sidebar: Color32::from_rgb(242, 243, 245),
                bg_main: Color32::from_rgb(255, 255, 255),
                bg_card: Color32::from_rgb(244, 245, 247),
                bg_hover: Color32::from_rgb(228, 230, 235),
                bg_player: Color32::from_rgb(246, 247, 249),
                text_primary: Color32::from_rgb(18, 18, 18),
                text_secondary: Color32::from_rgb(90, 95, 105),
                slider_rail: Color32::from_rgb(200, 204, 210),
                border: Color32::from_rgb(220, 222, 226),
                card_stroke: Stroke::new(1.0_f32, Color32::from_rgb(232, 235, 240)),
            },
            ThemeMode::LiquidGlass => {
                let op = settings.glass_opacity.clamp(0.15, 0.90);
                Self {
                    bg_sidebar: Color32::from_rgba_unmultiplied(
                        10,
                        12,
                        18,
                        (op * 235.0).clamp(55.0, 235.0) as u8,
                    ),
                    bg_main: Color32::from_rgba_unmultiplied(
                        8,
                        10,
                        16,
                        (op * 145.0).clamp(20.0, 185.0) as u8,
                    ),
                    // Dark smoked frosted glass so white/light text is always crisp even on white album covers
                    bg_card: Color32::from_rgba_unmultiplied(
                        12,
                        15,
                        22,
                        (op * 215.0).clamp(48.0, 225.0) as u8,
                    ),
                    bg_hover: Color32::from_rgba_unmultiplied(
                        28,
                        34,
                        48,
                        (op * 235.0).clamp(80.0, 240.0) as u8,
                    ),
                    bg_player: Color32::from_rgba_unmultiplied(
                        10,
                        12,
                        18,
                        (op * 245.0).clamp(95.0, 245.0) as u8,
                    ),
                    text_primary: Color32::from_rgb(252, 253, 255),
                    text_secondary: Color32::from_rgb(208, 214, 226),
                    slider_rail: Color32::from_rgba_unmultiplied(255, 255, 255, 72),
                    border: Color32::from_rgba_unmultiplied(255, 255, 255, 42),
                    card_stroke: Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 34),
                    ),
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum View {
    Home,
    Search,
    LikedSongs,
    SavedAlbums,
    Playlist(String),
    Album(String),
    Artist(String),
    Queue,
    Lyrics,
    Settings,
}

enum AppMessage {
    AuthSuccess(auth::StoredTokens),
    AuthError(String),
    UserLoaded(UserProfile),
    PlaylistsLoaded(Vec<Playlist>),
    PlaylistCreated(Playlist),
    HomeDataLoaded {
        top: Vec<Track>,
        recent: Vec<Track>,
    },
    PlaylistTracksLoaded {
        playlist_id: String,
        tracks: Vec<Track>,
    },
    PlaylistRecommendationsLoaded {
        playlist_id: String,
        tracks: Vec<Track>,
    },
    AlbumTracksLoaded {
        album_id: String,
        tracks: Vec<Track>,
        auto_play: bool,
    },
    SavedTracksLoaded {
        tracks: Vec<Track>,
        total: Option<u32>,
        append: bool,
    },
    SavedAlbumsLoaded(Vec<AlbumSimple>),
    AutoplayTracksReady {
        tracks: Vec<Track>,
        replace_queue: bool,
    },
    ArtistLoaded {
        artist_id: String,
        artist: Artist,
        top_tracks: Vec<Track>,
        albums: Vec<AlbumSimple>,
    },
    SearchLoaded(SearchResponse),
    PlaybackUpdated(Option<PlaybackState>),
    DevicesLoaded(Vec<Device>),
    QueueLoaded(QueueResponse),
    LyricsLoaded {
        track_uri: String,
        result: Result<LyricsData, String>,
    },
    CoverColorsLoaded {
        track_uri: String,
        colors: [Color32; 3],
    },
    LocalPlayerReady(Result<LocalPlayer, String>),
    ActionOk(Option<String>),
    Error(String),
}

pub struct SpotiRustApp {
    rt: Arc<Runtime>,
    tx: mpsc::UnboundedSender<AppMessage>,
    rx: mpsc::UnboundedReceiver<AppMessage>,
    client: Option<SpotifyClient>,

    // Settings & OS integration
    settings: AppSettings,
    os: OsIntegration,
    force_quit: bool,

    // Auth UI
    client_id_input: String,
    is_logging_in: bool,

    // User & Library
    user: Option<UserProfile>,
    playlists: Vec<Playlist>,
    saved_tracks: Vec<Track>,
    saved_ids: HashSet<String>,
    saved_tracks_total: Option<u32>,
    loading_more_saved: bool,
    saved_albums: Vec<AlbumSimple>,
    saved_album_ids: HashSet<String>,

    // Navigation & Views
    current_view: View,
    home_filter: HomeFilter,
    nav_back: Vec<View>,
    nav_forward: Vec<View>,
    liked_filter: String,
    liked_sort: SortOrder,
    playlist_filter: String,
    playlist_sort: SortOrder,
    creating_playlist: bool,
    new_playlist_name: String,
    new_playlist_public: bool,
    top_tracks: Vec<Track>,
    recent_tracks: Vec<Track>,
    current_playlist_tracks: Vec<Track>,
    loading_playlist_id: Option<String>,
    current_album: Option<AlbumSimple>,
    current_album_tracks: Vec<Track>,
    loading_album_id: Option<String>,
    current_artist: Option<Artist>,
    current_artist_top: Vec<Track>,
    current_artist_albums: Vec<AlbumSimple>,
    loading_artist_id: Option<String>,

    // Search
    search_query: String,
    search_results: Option<SearchResponse>,
    is_searching: bool,

    // Playback & Devices
    playback: Option<PlaybackState>,
    devices: Vec<Device>,
    selected_device_id: Option<String>,
    queue: QueueResponse,
    last_poll: Instant,
    last_progress_tick: Instant,
    volume_slider: f32,
    is_dragging_volume: bool,
    seek_slider: f32,
    is_dragging_seek: bool,

    // Notifications
    status_message: Option<(String, bool, Instant)>, // (msg, is_error, timestamp)

    // Lyrics
    lyrics: Option<LyricsData>,
    lyrics_track_uri: Option<String>,
    lyrics_loading: bool,
    lyrics_error: Option<String>,

    // Built-in Librespot Audio Player
    local_player: Option<LocalPlayer>,
    local_player_connecting: bool,
    use_local_player: bool,
    playing_from_liked: bool,
    pending_restore_state: Option<(crate::player::SavedPlayerState, bool)>,
    last_session_check: Instant,
    dsp_config: SharedDspConfig,
    autoplay_tx: mpsc::UnboundedSender<Track>,
    autoplay_rx: mpsc::UnboundedReceiver<Track>,

    // Ambient cover colors (Liquid Glass & Lyrics)
    ambient_colors: [Color32; 3],
    target_ambient_colors: [Color32; 3],
    ambient_track_uri: Option<String>,

    // Drag & Drop to playlists + Playlist Recommendations
    dragging_track: Option<Track>,
    playlist_recs: Vec<Track>,
    playlist_recs_for_id: Option<String>,
    loading_playlist_recs: bool,
}

impl SpotiRustApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: Arc<Runtime>,
        instance_listener: Option<std::net::TcpListener>,
    ) -> Self {
        cc.egui_ctx.add_bytes_loader(Arc::new(
            crate::image_loader::ReqwestBytesLoader::new(rt.handle().clone()),
        ));
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let loaded_settings = settings::load_settings();
        configure_theme(&cc.egui_ctx, &loaded_settings);
        let os = OsIntegration::init(cc, loaded_settings.media_keys, instance_listener);

        let (tx, rx) = mpsc::unbounded_channel();
        let (autoplay_tx, autoplay_rx) = mpsc::unbounded_channel();
        let dsp_config = SharedDspConfig::new(
            loaded_settings.eq_enabled,
            loaded_settings.eq_bands_db,
            loaded_settings.fade_secs,
            loaded_settings.karaoke_enabled,
            loaded_settings.karaoke_strength,
        );
        let default_ambient = [
            Color32::from_rgb(16, 48, 72),
            Color32::from_rgb(24, 92, 68),
            Color32::from_rgb(38, 28, 74),
        ];

        let mut app = Self {
            rt,
            tx,
            rx,
            client: None,
            settings: loaded_settings,
            os,
            force_quit: false,
            client_id_input: DEFAULT_CLIENT_ID.to_string(),
            is_logging_in: false,
            user: None,
            playlists: Vec::new(),
            saved_tracks: Vec::new(),
            saved_ids: HashSet::new(),
            saved_tracks_total: None,
            loading_more_saved: false,
            saved_albums: Vec::new(),
            saved_album_ids: HashSet::new(),
            current_view: View::Home,
            home_filter: HomeFilter::All,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            liked_filter: String::new(),
            liked_sort: SortOrder::Original,
            playlist_filter: String::new(),
            playlist_sort: SortOrder::Original,
            creating_playlist: false,
            new_playlist_name: String::new(),
            new_playlist_public: false,
            top_tracks: Vec::new(),
            recent_tracks: Vec::new(),
            current_playlist_tracks: Vec::new(),
            loading_playlist_id: None,
            current_album: None,
            current_album_tracks: Vec::new(),
            loading_album_id: None,
            current_artist: None,
            current_artist_top: Vec::new(),
            current_artist_albums: Vec::new(),
            loading_artist_id: None,
            search_query: String::new(),
            search_results: None,
            is_searching: false,
            playback: None,
            devices: Vec::new(),
            selected_device_id: None,
            queue: QueueResponse::default(),
            last_poll: Instant::now(),
            last_progress_tick: Instant::now(),
            volume_slider: 50.0,
            is_dragging_volume: false,
            seek_slider: 0.0,
            is_dragging_seek: false,
            status_message: None,
            lyrics: None,
            lyrics_track_uri: None,
            lyrics_loading: false,
            lyrics_error: None,
            local_player: None,
            local_player_connecting: false,
            use_local_player: true,
            playing_from_liked: false,
            pending_restore_state: None,
            last_session_check: Instant::now(),
            dsp_config,
            autoplay_tx,
            autoplay_rx,
            ambient_colors: default_ambient,
            target_ambient_colors: default_ambient,
            ambient_track_uri: None,
            dragging_track: None,
            playlist_recs: Vec::new(),
            playlist_recs_for_id: None,
            loading_playlist_recs: false,
        };

        if let Some(tokens) = auth::load_tokens() {
            app.client_id_input = tokens.client_id.clone();
            if !tokens.has_streaming {
                app.set_status(
                    "Autoriza el permiso de streaming una vez para reproducir audio directamente sin abrir Spotify.".to_string(),
                    false,
                );
            } else {
                // Hydrate instantly from local library cache (0 API calls on startup)
                let mut cache_is_fresh = false;
                if let Some(cache) = settings::load_library_cache() {
                    if app.user.is_none() {
                        app.user = cache.user;
                    }
                    if !cache.playlists.is_empty() {
                        app.playlists = cache.playlists;
                    }
                    if !cache.saved_albums.is_empty() {
                        app.saved_album_ids = cache
                            .saved_albums
                            .iter()
                            .filter_map(|a| a.id.clone())
                            .collect();
                        app.saved_albums = cache.saved_albums;
                    }
                    if !cache.saved_tracks.is_empty() {
                        app.saved_ids = cache
                            .saved_tracks
                            .iter()
                            .filter_map(|t| t.id.clone())
                            .collect();
                        app.saved_tracks = cache.saved_tracks;
                        app.saved_tracks_total = cache.saved_tracks_total;
                    }
                    if !cache.top_tracks.is_empty() {
                        app.top_tracks = cache.top_tracks;
                    }
                    if !cache.recent_tracks.is_empty() {
                        app.recent_tracks = cache.recent_tracks;
                    }
                    let age = settings::now_unix_secs().saturating_sub(cache.updated_at_secs);
                    cache_is_fresh = age < 1800 && !app.saved_tracks.is_empty();
                }

                let client = SpotifyClient::new(tokens);
                app.client = Some(client);
                app.fetch_initial_data_opts(&cc.egui_ctx, cache_is_fresh);
                app.connect_local_player(&cc.egui_ctx);
            }
        }

        app
    }

    fn palette(&self) -> Palette {
        Palette::from_settings(&self.settings)
    }

    fn navigate_to(&mut self, target: View, ctx: &egui::Context) {
        if self.current_view == target {
            return;
        }
        let prev = std::mem::replace(&mut self.current_view, target.clone());
        self.nav_back.push(prev);
        if self.nav_back.len() > 50 {
            self.nav_back.remove(0);
        }
        self.nav_forward.clear();
        self.on_view_entered(&target, ctx);
    }

    fn go_back(&mut self, ctx: &egui::Context) {
        if let Some(prev) = self.nav_back.pop() {
            let curr = std::mem::replace(&mut self.current_view, prev.clone());
            self.nav_forward.push(curr);
            self.on_view_entered(&prev, ctx);
        }
    }

    fn go_forward(&mut self, ctx: &egui::Context) {
        if let Some(next) = self.nav_forward.pop() {
            let curr = std::mem::replace(&mut self.current_view, next.clone());
            self.nav_back.push(curr);
            self.on_view_entered(&next, ctx);
        }
    }

    fn on_view_entered(&mut self, view: &View, ctx: &egui::Context) {
        match view {
            View::Queue => self.fetch_queue(ctx),
            View::Lyrics => self.ensure_lyrics_for_current(ctx),
            View::Playlist(id) => {
                self.playlist_filter.clear();
                if self.loading_playlist_id.as_deref() != Some(id.as_str()) {
                    self.fetch_playlist_tracks_only(id.clone(), ctx);
                }
            }
            _ => {}
        }
    }

    fn connect_local_player(&mut self, ctx: &egui::Context) {
        if self.client.is_none() || self.local_player_connecting || self.local_player.is_some() {
            return;
        }
        self.local_player_connecting = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let handle = self.rt.handle().clone();
        let quality = self.settings.audio_quality;
        let norm = self.settings.normalisation;
        let autoplay = self.settings.autoplay;
        let dsp = self.dsp_config.clone();
        let autoplay_tx = self.autoplay_tx.clone();

        self.rt.spawn(async move {
            let res = LocalPlayer::connect(handle, quality, norm, autoplay, dsp, autoplay_tx).await;
            let _ = tx.send(AppMessage::LocalPlayerReady(res));
            ctx.request_repaint();
        });
    }


    fn restart_local_player(&mut self, ctx: &egui::Context) {
        self.local_player = None;
        self.local_player_connecting = false;
        self.connect_local_player(ctx);
    }

    fn ensure_local_player_alive(
        &mut self,
        auto_play_on_restore: bool,
        ctx: &egui::Context,
    ) -> bool {
        if let Some(lp) = &self.local_player {
            if !lp.is_session_invalid() {
                return true;
            }
            let saved = lp.snapshot_state();
            self.pending_restore_state = Some((saved, auto_play_on_restore));
            self.set_status(
                "Sesión de audio inactiva, reconectando automáticamente...".to_string(),
                false,
            );
            self.restart_local_player(ctx);
            return false;
        }
        if !self.local_player_connecting {
            self.connect_local_player(ctx);
        }
        false
    }

    fn set_status(&mut self, msg: String, is_error: bool) {
        self.status_message = Some((msg, is_error, Instant::now()));
    }

    fn start_login(&mut self, ctx: &egui::Context) {
        let client_id = self.client_id_input.trim().to_string();
        if client_id.is_empty() {
            self.set_status("Ingresa un Client ID válido.".to_string(), true);
            return;
        }
        self.is_logging_in = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();

        self.rt.spawn(async move {
            match auth::authenticate_pkce(client_id).await {
                Ok(tokens) => {
                    let _ = tx.send(AppMessage::AuthSuccess(tokens));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::AuthError(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn logout(&mut self) {
        auth::clear_tokens();
        self.client = None;
        self.user = None;
        self.playlists.clear();
        self.saved_tracks.clear();
        self.saved_ids.clear();
        self.top_tracks.clear();
        self.recent_tracks.clear();
        self.playback = None;
        self.devices.clear();
        self.local_player = None;
        self.local_player_connecting = false;
        self.search_results = None;
        self.current_view = View::Home;
    }

    fn persist_library_cache(&self) {
        let cache = settings::LibraryCache {
            updated_at_secs: settings::now_unix_secs(),
            user: self.user.clone(),
            playlists: self.playlists.clone(),
            saved_albums: self.saved_albums.clone(),
            saved_tracks: self.saved_tracks.clone(),
            saved_tracks_total: self.saved_tracks_total,
            top_tracks: self.top_tracks.clone(),
            recent_tracks: self.recent_tracks.clone(),
        };
        settings::save_library_cache(&cache);
    }

    fn fetch_initial_data(&self, ctx: &egui::Context) {
        self.fetch_initial_data_opts(ctx, false);
    }

    fn fetch_initial_data_opts(&self, ctx: &egui::Context, skip_full_liked_sync: bool) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();

        self.rt.spawn(async move {
            if let Ok(me) = client.get_me().await {
                let _ = tx.send(AppMessage::UserLoaded(me));
            }
            match client.get_playlists().await {
                Ok(pls) => {
                    let _ = tx.send(AppMessage::PlaylistsLoaded(pls));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            if let Ok(albs) = client.get_saved_albums().await {
                let _ = tx.send(AppMessage::SavedAlbumsLoaded(albs));
            }
            let mut all_saved = Vec::new();
            let mut total_saved = None;
            let mut next_offset = 0u32;
            let mut more_pages = false;
            if !skip_full_liked_sync {
                for page_idx in 0..2 {
                    let offset = page_idx * 50;
                    match client.get_saved_tracks_page(offset, 50).await {
                        Ok((mut items, tot)) => {
                            if tot.is_some() {
                                total_saved = tot;
                            }
                            let count = items.len();
                            all_saved.append(&mut items);
                            next_offset = offset + count as u32;
                            if count < 50 {
                                more_pages = false;
                                break;
                            }
                            more_pages = true;
                        }
                        Err(_) => {
                            more_pages = false;
                            break;
                        }
                    }
                }
            }
            if !all_saved.is_empty() {
                let _ = tx.send(AppMessage::SavedTracksLoaded {
                    tracks: all_saved,
                    total: total_saved,
                    append: false,
                });
                ctx.request_repaint();
            }

            // Load Home data, playback, and devices first before background liked-songs paging
            let top = client.get_top_tracks().await.unwrap_or_default();
            let recent = client.get_recently_played().await.unwrap_or_default();
            let _ = tx.send(AppMessage::HomeDataLoaded { top, recent });

            if let Ok(pb) = client.get_playback_state().await {
                let _ = tx.send(AppMessage::PlaybackUpdated(pb));
            }
            if let Ok(devs) = client.get_devices().await {
                let _ = tx.send(AppMessage::DevicesLoaded(devs));
            }
            ctx.request_repaint();

            // Continue loading all remaining liked songs gently in the background (avoids 429 rate limits)
            if more_pages {
                let bg_client = client.clone();
                let bg_tx = tx.clone();
                let bg_ctx = ctx.clone();
                tokio::spawn(async move {
                    let mut offset = next_offset;
                    loop {
                        let mut batch = Vec::new();
                        let mut batch_total = None;
                        let mut reached_end = false;
                        for _ in 0..2 {
                            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                            match bg_client.get_saved_tracks_page(offset, 50).await {
                                Ok((mut items, tot)) => {
                                    if tot.is_some() {
                                        batch_total = tot;
                                    }
                                    let count = items.len();
                                    offset += count as u32;
                                    batch.append(&mut items);
                                    if count < 50 {
                                        reached_end = true;
                                        break;
                                    }
                                }
                                Err(_) => {
                                    reached_end = true;
                                    break;
                                }
                            }
                        }
                        if !batch.is_empty() {
                            let _ = bg_tx.send(AppMessage::SavedTracksLoaded {
                                tracks: batch,
                                total: batch_total,
                                append: true,
                            });
                            bg_ctx.request_repaint();
                        }
                        if reached_end {
                            break;
                        }
                    }
                });
            }
        });
    }


    fn load_more_saved_tracks(&mut self, ctx: &egui::Context) {
        if self.loading_more_saved {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        self.loading_more_saved = true;
        let start_offset = self.saved_tracks.len() as u32;
        let tx = self.tx.clone();
        let ctx = ctx.clone();

        self.rt.spawn(async move {
            let mut batch = Vec::new();
            let mut total_saved = None;
            for page_idx in 0..3 {
                let offset = start_offset + page_idx * 50;
                match client.get_saved_tracks_page(offset, 50).await {
                    Ok((mut items, tot)) => {
                        if tot.is_some() {
                            total_saved = tot;
                        }
                        let count = items.len();
                        batch.append(&mut items);
                        if count < 50 {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(AppMessage::Error(e));
                        break;
                    }
                }
            }
            let _ = tx.send(AppMessage::SavedTracksLoaded {
                tracks: batch,
                total: total_saved,
                append: true,
            });
            ctx.request_repaint();
        });
    }


    fn open_artist(&mut self, artist_id: String, ctx: &egui::Context) {
        self.navigate_to(View::Artist(artist_id.clone()), ctx);
        self.current_artist = None;
        self.current_artist_top.clear();
        self.current_artist_albums.clear();
        self.loading_artist_id = Some(artist_id.clone());

        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.get_artist(&artist_id).await {
                Ok(artist) => {
                    let top_tracks = client.get_artist_top_tracks(&artist_id).await.unwrap_or_default();
                    let albums = client.get_artist_albums(&artist_id).await.unwrap_or_default();
                    let _ = tx.send(AppMessage::ArtistLoaded {
                        artist_id,
                        artist,
                        top_tracks,
                        albums,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn poll_playback(&self, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let refresh_devs = self.devices.is_empty() || self.playback.is_none();
        self.rt.spawn(async move {
            if let Ok(pb) = client.get_playback_state().await {
                let _ = tx.send(AppMessage::PlaybackUpdated(pb));
            }
            if refresh_devs {
                if let Ok(devs) = client.get_devices().await {
                    let _ = tx.send(AppMessage::DevicesLoaded(devs));
                }
            }
            ctx.request_repaint();
        });
    }


    fn refresh_devices(&self, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.get_devices().await {
                Ok(devs) => {
                    let _ = tx.send(AppMessage::DevicesLoaded(devs));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn open_playlist(&mut self, playlist_id: String, ctx: &egui::Context) {
        self.playlist_filter.clear();
        self.navigate_to(View::Playlist(playlist_id.clone()), ctx);
        self.fetch_playlist_tracks_only(playlist_id, ctx);
    }

    fn fetch_playlist_tracks_only(&mut self, playlist_id: String, ctx: &egui::Context) {
        self.loading_playlist_id = Some(playlist_id.clone());
        self.current_playlist_tracks.clear();

        let Some(client) = self.client.clone() else {
            return;
        };
        let lp = self.local_player.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let web_res = client.get_playlist_tracks(&playlist_id).await;
            let final_res = match web_res {
                Ok(tracks) => Ok(tracks),
                Err(web_err) => {
                    if let Some(player) = lp {
                        player
                            .get_playlist_tracks(&playlist_id)
                            .await
                            .map_err(|_| web_err)
                    } else {
                        Err(web_err)
                    }
                }
            };
            match final_res {
                Ok(tracks) => {
                    let _ = tx.send(AppMessage::PlaylistTracksLoaded {
                        playlist_id,
                        tracks,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn create_playlist(&mut self, name: String, public: bool, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let Some(user_id) = self.user.as_ref().map(|u| u.id.clone()) else {
            self.set_status("Usuario no cargado todavía.".to_string(), true);
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.create_playlist(&user_id, &name, "", public).await {
                Ok(pl) => {
                    let _ = tx.send(AppMessage::PlaylistCreated(pl));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn add_to_playlist_named(
        &mut self,
        playlist_id: String,
        playlist_name: String,
        track: Track,
        ctx: &egui::Context,
    ) {
        let track_uri = track.uri.clone();
        let track_name = track.name.clone();
        let track_key = track_dedup_key(&track);
        // If we are currently viewing this playlist, update it live too
        if matches!(&self.current_view, View::Playlist(id) if id == &playlist_id) {
            let was_empty = self.current_playlist_tracks.is_empty();
            if !self
                .current_playlist_tracks
                .iter()
                .any(|t| t.uri == track_uri || track_dedup_key(t) == track_key)
            {
                self.current_playlist_tracks.push(track.clone());
            }
            self.playlist_recs
                .retain(|t| t.uri != track_uri && track_dedup_key(t) != track_key);
            if was_empty || self.playlist_recs.is_empty() {
                let seeds = self.current_playlist_tracks.clone();
                self.fetch_playlist_recommendations(playlist_id.clone(), seeds, ctx);
            }
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.add_tracks_to_playlist(&playlist_id, vec![track_uri]).await {
                Ok(()) => {
                    let _ = tx.send(AppMessage::ActionOk(Some(format!(
                        "Añadida \"{track_name}\" a \"{playlist_name}\""
                    ))));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }

    fn fetch_playlist_recommendations(
        &mut self,
        playlist_id: String,
        seed_tracks: Vec<Track>,
        ctx: &egui::Context,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if seed_tracks.is_empty() {
            self.playlist_recs.clear();
            self.playlist_recs_for_id = Some(playlist_id);
            self.loading_playlist_recs = false;
            return;
        }
        self.loading_playlist_recs = true;
        self.playlist_recs_for_id = Some(playlist_id.clone());

        let existing_uris: HashSet<String> = seed_tracks.iter().map(|t| t.uri.clone()).collect();
        let existing_keys: HashSet<(String, String)> =
            seed_tracks.iter().map(track_dedup_key).collect();
        let mut artists: Vec<(Option<String>, String)> = Vec::new();
        let mut seen_artists = HashSet::new();
        for t in &seed_tracks {
            for a in &t.artists {
                let key = a.name.to_lowercase();
                if seen_artists.insert(key) {
                    artists.push((a.id.clone(), a.name.clone()));
                }
            }
        }
        {
            use rand::seq::SliceRandom;
            let mut rng = rand::thread_rng();
            artists.shuffle(&mut rng);
        }
        artists.truncate(4);

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let mut pool = Vec::new();
            for (art_id, art_name) in artists {
                if let Some(id) = art_id {
                    if let Ok(mut top) = client.get_artist_top_tracks(&id).await {
                        pool.append(&mut top);
                    }
                }
                if let Ok(search_res) = client.search(&art_name).await {
                    if let Some(t_page) = search_res.tracks {
                        pool.extend(t_page.items);
                    }
                }
            }

            let mut seen_uris = existing_uris;
            let mut seen_keys = existing_keys;
            pool.retain(|t| {
                let uri_ok = seen_uris.insert(t.uri.clone());
                let key_ok = seen_keys.insert(track_dedup_key(t));
                uri_ok && key_ok
            });
            {
                use rand::seq::SliceRandom;
                let mut rng = rand::thread_rng();
                pool.shuffle(&mut rng);
            }
            pool.truncate(10);

            let _ = tx.send(AppMessage::PlaylistRecommendationsLoaded {
                playlist_id,
                tracks: pool,
            });
            ctx.request_repaint();
        });
    }


    fn remove_from_playlist(&mut self, playlist_id: String, track_uri: String, ctx: &egui::Context) {
        self.current_playlist_tracks.retain(|t| t.uri != track_uri);
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client
                .remove_tracks_from_playlist(&playlist_id, vec![track_uri])
                .await
            {
                Ok(()) => {
                    let _ = tx.send(AppMessage::ActionOk(Some(
                        "Canción quitada de la playlist".to_string(),
                    )));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn fetch_album_tracks(
        &mut self,
        album: AlbumSimple,
        auto_play: bool,
        open_view: bool,
        ctx: &egui::Context,
    ) {
        let Some(album_id) = album.id.clone() else {
            return;
        };
        if !self.use_local_player && auto_play && !open_view {
            if let Some(uri) = album.uri.clone() {
                self.play_context(uri, None, ctx);
                return;
            }
        }
        if open_view {
            self.navigate_to(View::Album(album_id.clone()), ctx);
            self.current_album = Some(album.clone());
            self.current_album_tracks.clear();
            self.loading_album_id = Some(album_id.clone());
        }

        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.get_album_tracks(&album_id, album).await {
                Ok(tracks) => {
                    let _ = tx.send(AppMessage::AlbumTracksLoaded {
                        album_id,
                        tracks,
                        auto_play,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn run_search(&mut self, ctx: &egui::Context) {
        let q = self.search_query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.is_searching = true;
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.search(&q).await {
                Ok(res) => {
                    let _ = tx.send(AppMessage::SearchLoaded(res));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn ensure_lyrics_for_current(&mut self, ctx: &egui::Context) {
        let Some(track) = self.playback.as_ref().and_then(|p| p.item.clone()) else {
            return;
        };
        if self.lyrics_track_uri.as_deref() == Some(track.uri.as_str()) {
            return;
        }
        self.lyrics_track_uri = Some(track.uri.clone());
        self.lyrics = None;
        self.lyrics_error = None;
        self.lyrics_loading = true;

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let uri = track.uri.clone();
        let artist = track.artist_names();
        let title = track.name.clone();
        let album = track.album_name().to_string();
        let duration_ms = track.duration_ms;

        self.rt.spawn(async move {
            let result = lyrics::fetch_lyrics(uri.clone(), artist, title, album, duration_ms).await;
            let _ = tx.send(AppMessage::LyricsLoaded {
                track_uri: uri,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn ensure_cover_colors_for_current(&mut self, ctx: &egui::Context) {
        let Some(track) = self.playback.as_ref().and_then(|p| p.item.clone()) else {
            return;
        };
        if self.ambient_track_uri.as_deref() == Some(track.uri.as_str()) {
            return;
        }
        let Some(url) = track
            .cover_url_small()
            .or_else(|| track.cover_url())
            .map(|s| s.to_string())
        else {
            return;
        };
        self.ambient_track_uri = Some(track.uri.clone());
        let uri = track.uri.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();

        self.rt.spawn(async move {
            if let Ok(resp) = reqwest::get(&url).await {
                if let Ok(bytes) = resp.bytes().await {
                    if let Some(colors) = extract_dominant_colors(&bytes) {
                        let _ = tx.send(AppMessage::CoverColorsLoaded {
                            track_uri: uri,
                            colors,
                        });
                        ctx.request_repaint();
                    }
                }
            }
        });
    }


    fn fetch_queue(&mut self, ctx: &egui::Context) {
        if self.use_local_player {
            if let Some(lp) = &self.local_player {
                let (curr, upcoming) = lp.get_queue();
                self.queue = QueueResponse {
                    currently_playing: curr,
                    queue: upcoming,
                };
                return;
            }
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.get_queue().await {
                Ok(q) => {
                    let _ = tx.send(AppMessage::QueueLoaded(q));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn play_tracks_smart(
        &mut self,
        tracks: &[Track],
        start_idx: usize,
        context_uri: Option<&str>,
        ctx: &egui::Context,
    ) {
        if self.use_local_player {
            if self.ensure_local_player_alive(false, ctx) {
                if let Some(lp) = &self.local_player {
                    self.playing_from_liked = self.current_view == View::LikedSongs;
                    if let Err(e) = lp.play_tracks(tracks.to_vec(), start_idx) {
                        self.set_status(e, true);
                    }
                }
            } else {
                self.playing_from_liked = self.current_view == View::LikedSongs;
                let vol = self
                    .pending_restore_state
                    .as_ref()
                    .map(|(s, _)| s.volume_percent)
                    .unwrap_or(self.volume_slider as u32);
                self.pending_restore_state = Some((
                    crate::player::SavedPlayerState {
                        queue: tracks.to_vec(),
                        current_index: start_idx.min(tracks.len().saturating_sub(1)),
                        progress_ms: 0,
                        shuffle: self
                            .playback
                            .as_ref()
                            .map(|p| p.shuffle_state)
                            .unwrap_or(false),
                        autoplay: self.settings.autoplay,
                        repeat_state: self
                            .playback
                            .as_ref()
                            .map(|p| p.repeat_state.clone())
                            .unwrap_or_else(|| "off".to_string()),
                        volume_percent: vol,
                    },
                    true,
                ));
                self.set_status(
                    "Reconectando motor de audio, reproduciendo en un segundo...".to_string(),
                    false,
                );
            }
            return;
        }
        self.playing_from_liked = false;

        if let Some(ctx_uri) = context_uri {
            let offset_uri = tracks.get(start_idx).map(|t| t.uri.clone());
            self.play_context(ctx_uri.to_string(), offset_uri, ctx);
        } else if let Some(track) = tracks.get(start_idx) {
            self.play_track_list(vec![track.uri.clone()], ctx);
        }
    }

    fn add_track_to_queue_smart(&mut self, track: &Track, ctx: &egui::Context) {
        if self.use_local_player {
            if let Some(lp) = &self.local_player {
                lp.add_to_queue(track.clone());
                self.set_status("Canción añadida a la cola local".to_string(), false);
                return;
            }
        }
        self.add_to_queue(track.uri.clone(), ctx);
    }

    fn play_track_list(&self, uris: Vec<String>, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let dev = self.selected_device_id.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.play_tracks(uris, dev.as_deref()).await {
                Ok(()) => {
                    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                    if let Ok(pb) = client.get_playback_state().await {
                        let _ = tx.send(AppMessage::PlaybackUpdated(pb));
                    }
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn play_context(&self, context_uri: String, offset_uri: Option<String>, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let dev = self.selected_device_id.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client
                .play_context(&context_uri, offset_uri.as_deref(), dev.as_deref())
                .await
            {
                Ok(()) => {
                    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                    if let Ok(pb) = client.get_playback_state().await {
                        let _ = tx.send(AppMessage::PlaybackUpdated(pb));
                    }
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn toggle_like(&mut self, track: &Track, ctx: &egui::Context) {
        let Some(id) = track.id.clone() else { return };
        let Some(client) = self.client.clone() else {
            return;
        };
        let is_liked = self.saved_ids.contains(&id);
        if is_liked {
            self.saved_ids.remove(&id);
            self.saved_tracks.retain(|t| t.id.as_deref() != Some(&id));
        } else {
            self.saved_ids.insert(id.clone());
            self.saved_tracks.insert(0, track.clone());
        }

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = if is_liked {
                client.remove_saved_track(&id).await
            } else {
                client.save_track(&id).await
            };
            match res {
                Ok(()) => {
                    let msg = if is_liked {
                        "Eliminado de Tus Me Gusta"
                    } else {
                        "Añadido a Tus Me Gusta"
                    };
                    let _ = tx.send(AppMessage::ActionOk(Some(msg.to_string())));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn toggle_save_album(&mut self, album: &AlbumSimple, ctx: &egui::Context) {
        let Some(id) = album.id.clone() else { return };
        let Some(client) = self.client.clone() else {
            return;
        };
        let is_saved = self.saved_album_ids.contains(&id);
        if is_saved {
            self.saved_album_ids.remove(&id);
            self.saved_albums.retain(|a| a.id.as_deref() != Some(&id));
        } else {
            self.saved_album_ids.insert(id.clone());
            self.saved_albums.insert(0, album.clone());
        }

        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = if is_saved {
                client.remove_saved_album(&id).await
            } else {
                client.save_album(&id).await
            };
            match res {
                Ok(()) => {
                    let msg = if is_saved {
                        "Álbum eliminado de tu biblioteca"
                    } else {
                        "Álbum guardado en tu biblioteca"
                    };
                    let _ = tx.send(AppMessage::ActionOk(Some(msg.to_string())));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }

    fn start_radio_for_seed(
        &self,
        artist_id: Option<String>,
        artist_name: String,
        exclude_uri: Option<String>,
        replace_queue: bool,
        ctx: &egui::Context,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let mut pool = Vec::new();
            if let Some(id) = artist_id {
                if let Ok(mut top) = client.get_artist_top_tracks(&id).await {
                    pool.append(&mut top);
                }
            }
            if let Ok(search_res) = client.search(&artist_name).await {
                if let Some(t_page) = search_res.tracks {
                    pool.extend(t_page.items);
                }
            }
            let mut seen = std::collections::HashSet::new();
            if let Some(ref ex) = exclude_uri {
                seen.insert(ex.clone());
            }
            pool.retain(|t| seen.insert(t.uri.clone()));

            {
                use rand::seq::SliceRandom;
                let mut rng = rand::thread_rng();
                pool.shuffle(&mut rng);
            }

            if !pool.is_empty() {
                let _ = tx.send(AppMessage::AutoplayTracksReady {
                    tracks: pool,
                    replace_queue,
                });
            }
            ctx.request_repaint();
        });
    }

    fn add_to_queue(&self, uri: String, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.add_to_queue(&uri).await {
                Ok(()) => {
                    let _ = tx.send(AppMessage::ActionOk(Some(
                        "Canción añadida a la cola".to_string(),
                    )));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }


    fn process_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                AppMessage::AuthSuccess(tokens) => {
                    self.is_logging_in = false;
                    self.client = Some(SpotifyClient::new(tokens));
                    self.set_status("Conectado con Spotify correctamente.".to_string(), false);
                    self.fetch_initial_data(ctx);
                    self.connect_local_player(ctx);
                }
                AppMessage::LocalPlayerReady(res) => {
                    self.local_player_connecting = false;
                    match res {
                        Ok(lp) => {
                            if let Some((saved, auto_play)) = self.pending_restore_state.take() {
                                let _ = lp.restore_state(saved, auto_play);
                            }
                            self.local_player = Some(lp);
                            self.use_local_player = true;
                            self.set_status(
                                "Audio nativo activado: reproduce directo en este PC sin abrir Spotify.".to_string(),
                                false,
                            );
                        }
                        Err(e) => {
                            self.pending_restore_state = None;
                            self.use_local_player = false;
                            self.set_status(format!("Motor de audio local no disponible ({e}). Usando Spotify Connect."), true);
                        }
                    }
                }
                AppMessage::AuthError(e) => {
                    self.is_logging_in = false;
                    self.set_status(e, true);
                }
                AppMessage::UserLoaded(u) => {
                    self.user = Some(u);
                    self.persist_library_cache();
                }
                AppMessage::PlaylistsLoaded(pls) => {
                    self.playlists = pls;
                    self.persist_library_cache();
                }
                AppMessage::SavedAlbumsLoaded(albs) => {
                    self.saved_album_ids = albs.iter().filter_map(|a| a.id.clone()).collect();
                    self.saved_albums = albs;
                    self.persist_library_cache();
                }
                AppMessage::AutoplayTracksReady {
                    tracks,
                    replace_queue,
                } => {
                    if let Some(lp) = &self.local_player {
                        if replace_queue {
                            if let Err(e) = lp.play_tracks(tracks, 0) {
                                self.set_status(e, true);
                            }
                        } else if let Err(e) = lp.append_and_play(tracks) {
                            self.set_status(e, true);
                        }
                    }
                }
                AppMessage::PlaylistCreated(pl) => {
                    let id = pl.id.clone();
                    let name = pl.name.clone();
                    self.playlists.insert(0, pl);
                    self.set_status(format!("Playlist \"{name}\" creada."), false);
                    self.open_playlist(id, ctx);
                }
                AppMessage::HomeDataLoaded { top, recent } => {
                    if !top.is_empty() {
                        self.top_tracks = top;
                    }
                    if !recent.is_empty() {
                        self.recent_tracks = recent;
                    }
                    self.persist_library_cache();
                }
                AppMessage::PlaylistTracksLoaded {
                    playlist_id,
                    tracks,
                } => {
                    if self.loading_playlist_id.as_deref() == Some(&playlist_id) {
                        self.loading_playlist_id = None;
                        self.current_playlist_tracks = tracks.clone();
                        if self.playlist_recs_for_id.as_deref() != Some(&playlist_id) {
                            self.playlist_recs.clear();
                        }
                        if !tracks.is_empty() {
                            self.fetch_playlist_recommendations(playlist_id, tracks, ctx);
                        } else {
                            self.loading_playlist_recs = false;
                        }
                    }
                }
                AppMessage::PlaylistRecommendationsLoaded {
                    playlist_id,
                    mut tracks,
                } => {
                    if self.playlist_recs_for_id.as_deref() == Some(&playlist_id) {
                        self.loading_playlist_recs = false;
                        // Re-filter against current playlist tracks (both URI and title+artist)
                        let cur_uris: HashSet<String> = self
                            .current_playlist_tracks
                            .iter()
                            .map(|t| t.uri.clone())
                            .collect();
                        let cur_keys: HashSet<(String, String)> = self
                            .current_playlist_tracks
                            .iter()
                            .map(track_dedup_key)
                            .collect();
                        tracks.retain(|t| {
                            !cur_uris.contains(&t.uri) && !cur_keys.contains(&track_dedup_key(t))
                        });
                        self.playlist_recs = tracks;
                    }
                }
                AppMessage::AlbumTracksLoaded {
                    album_id,
                    tracks,
                    auto_play,
                } => {
                    if self.loading_album_id.as_deref() == Some(&album_id) {
                        self.loading_album_id = None;
                        self.current_album_tracks = tracks.clone();
                    }
                    if auto_play {
                        self.play_tracks_smart(&tracks, 0, None, ctx);
                    }
                }
                AppMessage::SavedTracksLoaded {
                    tracks,
                    total,
                    append,
                } => {
                    self.loading_more_saved = false;
                    if total.is_some() {
                        self.saved_tracks_total = total;
                    }
                    if append {
                        if self.playing_from_liked {
                            if let Some(lp) = &self.local_player {
                                lp.extend_queue(tracks.clone());
                            }
                        }
                        for t in tracks {
                            if let Some(id) = &t.id {
                                self.saved_ids.insert(id.clone());
                            }
                            self.saved_tracks.push(t);
                        }
                    } else {
                        self.saved_ids = tracks.iter().filter_map(|t| t.id.clone()).collect();
                        self.saved_tracks = tracks;
                    }
                    self.persist_library_cache();
                }
                AppMessage::ArtistLoaded {
                    artist_id,
                    artist,
                    top_tracks,
                    albums,
                } => {
                    if self.loading_artist_id.as_deref() == Some(&artist_id) {
                        self.loading_artist_id = None;
                        self.current_artist = Some(artist);
                        self.current_artist_top = top_tracks;
                        self.current_artist_albums = albums;
                    }
                }
                AppMessage::SearchLoaded(res) => {
                    self.is_searching = false;
                    self.search_results = Some(res);
                }
                AppMessage::PlaybackUpdated(pb) => {
                    if self.use_local_player && self.local_player.is_some() {
                        continue;
                    }
                    if let Some(ref state) = pb {
                        if !self.is_dragging_volume {
                            if let Some(vol) = state.device.as_ref().and_then(|d| d.volume_percent)
                            {
                                self.volume_slider = vol as f32;
                            }
                        }
                        if !self.is_dragging_seek {
                            self.seek_slider = state.progress_ms.unwrap_or(0) as f32;
                        }
                        if let Some(dev_id) = state.device.as_ref().and_then(|d| d.id.clone()) {
                            if state.device.as_ref().map(|d| d.is_active).unwrap_or(false) {
                                self.selected_device_id = Some(dev_id);
                            }
                        }
                    }
                    self.playback = pb;
                    self.ensure_lyrics_for_current(ctx);
                }
                AppMessage::LyricsLoaded { track_uri, result } => {
                    if self.lyrics_track_uri.as_deref() == Some(track_uri.as_str()) {
                        self.lyrics_loading = false;
                        match result {
                            Ok(data) => {
                                self.lyrics = Some(data);
                                self.lyrics_error = None;
                            }
                            Err(e) => {
                                self.lyrics = None;
                                self.lyrics_error = Some(e);
                            }
                        }
                    }
                }
                AppMessage::CoverColorsLoaded { track_uri, colors } => {
                    if self.ambient_track_uri.as_deref() == Some(track_uri.as_str()) {
                        self.target_ambient_colors = colors;
                    }
                }
                AppMessage::DevicesLoaded(devs) => {
                    let still_valid = self
                        .selected_device_id
                        .as_deref()
                        .map(|sel| devs.iter().any(|d| d.id.as_deref() == Some(sel)))
                        .unwrap_or(false);
                    if !still_valid {
                        self.selected_device_id = devs
                            .iter()
                            .find(|d| d.is_active)
                            .or_else(|| devs.first())
                            .and_then(|d| d.id.clone());
                    }
                    self.devices = devs;
                }
                AppMessage::QueueLoaded(q) => {
                    self.queue = q;
                }
                AppMessage::ActionOk(Some(m)) => {
                    self.set_status(m, false);
                }
                AppMessage::ActionOk(None) => {}
                AppMessage::Error(e) => {
                    self.is_searching = false;
                    self.loading_playlist_id = None;
                    self.loading_album_id = None;
                    self.loading_artist_id = None;
                    self.loading_more_saved = false;
                    self.set_status(e, true);
                }
            }
        }
    }

    fn toggle_play_pause(&mut self, ctx: &egui::Context) {
        let is_playing = self.playback.as_ref().map(|p| p.is_playing).unwrap_or(false);
        if self.use_local_player {
            if is_playing {
                if let Some(lp) = &self.local_player {
                    lp.pause();
                }
            } else if self.ensure_local_player_alive(true, ctx) {
                if let Some(lp) = &self.local_player {
                    lp.resume();
                }
            }
        } else {
            self.send_player_cmd(ctx, move |c| async move {
                if is_playing {
                    c.pause().await
                } else {
                    c.resume().await
                }
            });
        }
    }

    fn trigger_next(&mut self, ctx: &egui::Context) {
        if self.use_local_player {
            if let Some(lp) = &self.local_player {
                if let Err(e) = lp.next() {
                    self.set_status(e, true);
                }
            }
        } else {
            self.send_player_cmd(ctx, |c| async move { c.next_track().await });
        }
    }

    fn trigger_prev(&mut self, ctx: &egui::Context) {
        if self.use_local_player {
            if let Some(lp) = &self.local_player {
                if let Err(e) = lp.prev() {
                    self.set_status(e, true);
                }
            }
        } else {
            self.send_player_cmd(ctx, |c| async move { c.prev_track().await });
        }
    }

    fn handle_os_and_keyboard(&mut self, ctx: &egui::Context) {
        // 1. Tray & Hardware Media Keys (SMTC)
        let actions = self.os.poll_actions();
        for act in actions {
            match act {
                OsAction::ShowWindow => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                OsAction::Play => {
                    if self.use_local_player {
                        if let Some(lp) = &self.local_player {
                            lp.resume();
                        }
                    } else {
                        self.send_player_cmd(ctx, |c| async move { c.resume().await });
                    }
                }
                OsAction::Pause => {
                    if self.use_local_player {
                        if let Some(lp) = &self.local_player {
                            lp.pause();
                        }
                    } else {
                        self.send_player_cmd(ctx, |c| async move { c.pause().await });
                    }
                }
                OsAction::TogglePlay => self.toggle_play_pause(ctx),
                OsAction::Next => self.trigger_next(ctx),
                OsAction::Prev => self.trigger_prev(ctx),
                OsAction::Quit => {
                    self.force_quit = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        // 2. Mouse back/forward buttons
        let (mouse_back, mouse_fwd) = ctx.input(|i| {
            (
                i.pointer.button_clicked(egui::PointerButton::Extra1),
                i.pointer.button_clicked(egui::PointerButton::Extra2),
            )
        });
        if mouse_back {
            self.go_back(ctx);
        }
        if mouse_fwd {
            self.go_forward(ctx);
        }

        // 3. Keyboard shortcuts (only when no text input is focused)
        if self.settings.keyboard_shortcuts && !ctx.wants_keyboard_input() {
            let (space, ctrl_left, ctrl_right, left, right) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Space),
                    i.modifiers.ctrl && i.key_pressed(egui::Key::ArrowLeft),
                    i.modifiers.ctrl && i.key_pressed(egui::Key::ArrowRight),
                    !i.modifiers.ctrl && i.key_pressed(egui::Key::ArrowLeft),
                    !i.modifiers.ctrl && i.key_pressed(egui::Key::ArrowRight),
                )
            });
            if space {
                self.toggle_play_pause(ctx);
            } else if ctrl_right {
                self.trigger_next(ctx);
            } else if ctrl_left {
                self.trigger_prev(ctx);
            } else if right || left {
                let curr_ms = self.playback.as_ref().and_then(|p| p.progress_ms).unwrap_or(0);
                let dur_ms = self
                    .playback
                    .as_ref()
                    .and_then(|p| p.item.as_ref())
                    .map(|t| t.duration_ms)
                    .unwrap_or(u64::MAX);
                let target_ms = if right {
                    curr_ms.saturating_add(5000).min(dur_ms)
                } else {
                    curr_ms.saturating_sub(5000)
                };
                if self.use_local_player {
                    if let Some(lp) = &self.local_player {
                        lp.seek(target_ms);
                    }
                } else {
                    self.send_player_cmd(ctx, move |c| async move { c.seek(target_ms).await });
                }
            }
        }
    }
}

impl eframe::App for SpotiRustApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.settings.minimize_to_tray
            && !self.force_quit
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        self.process_messages(ctx);
        while let Ok(seed) = self.autoplay_rx.try_recv() {
            if self.settings.autoplay {
                let art_id = seed.artists.first().and_then(|a| a.id.clone());
                let art_name = seed
                    .artists
                    .first()
                    .map(|a| a.name.clone())
                    .unwrap_or_else(|| seed.name.clone());
                self.start_radio_for_seed(art_id, art_name, Some(seed.uri), false, ctx);
            }
        }
        self.handle_os_and_keyboard(ctx);

        // Auto-clear non-error status after 4s
        if let Some((_, is_err, ts)) = &self.status_message {
            if !*is_err && ts.elapsed().as_secs() >= 4 {
                self.status_message = None;
            }
        }

        if self.client.is_none() {
            self.render_login_screen(ctx);
            return;
        }

        // Sync local player OR poll Spotify Connect
        let now = Instant::now();
        let dt_ms = now.duration_since(self.last_progress_tick).as_millis() as u64;
        self.last_progress_tick = now;

        if self.use_local_player {
            if self.last_session_check.elapsed().as_secs() >= 5 {
                self.last_session_check = now;
                if let Some(lp) = &self.local_player {
                    if lp.is_session_invalid() {
                        self.ensure_local_player_alive(false, ctx);
                    }
                }
            }
            if let Some(lp) = &self.local_player {
                let state = lp.playback_state();
                if !self.is_dragging_seek {
                    self.seek_slider = state.progress_ms.unwrap_or(0) as f32;
                }
                if !self.is_dragging_volume {
                    if let Some(v) = state.device.as_ref().and_then(|d| d.volume_percent) {
                        self.volume_slider = v as f32;
                    }
                }
                if state.is_playing {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
                self.playback = Some(state);
                self.ensure_lyrics_for_current(ctx);
            }
        } else {
            if let Some(pb) = &mut self.playback {
                if pb.is_playing && !self.is_dragging_seek {
                    let dur = pb.item.as_ref().map(|t| t.duration_ms).unwrap_or(u64::MAX);
                    let next_pos = pb.progress_ms.unwrap_or(0).saturating_add(dt_ms).min(dur);
                    pb.progress_ms = Some(next_pos);
                    self.seek_slider = next_pos as f32;
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                }
            }

            if self.last_poll.elapsed().as_secs() >= 3 {
                self.last_poll = Instant::now();
                self.poll_playback(ctx);
            }
        }

        // Update Windows SMTC metadata & playback state
        if self.settings.media_keys {
            if let Some(pb) = &self.playback {
                if let Some(track) = &pb.item {
                    let artist = track.artist_names();
                    self.os.update_playback(
                        Some(&track.uri),
                        Some(&track.name),
                        Some(&artist),
                        Some(track.album_name()),
                        track.cover_url(),
                        track.duration_ms,
                        pb.progress_ms.unwrap_or(0),
                        pb.is_playing,
                    );
                } else {
                    self.os.update_playback(None, None, None, None, None, 0, 0, false);
                }
            }
        }

        self.ensure_cover_colors_for_current(ctx);

        // Smoothly interpolate ambient gradient colors
        let mut animating_ambient = false;
        for i in 0..3 {
            let next = lerp_color(self.ambient_colors[i], self.target_ambient_colors[i], 0.08);
            if next != self.ambient_colors[i] {
                self.ambient_colors[i] = next;
                animating_ambient = true;
            }
        }
        if animating_ambient {
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }

        let pal = self.palette();

        // Full-window dynamic ambient aura for Liquid Glass mode
        if self.settings.theme == ThemeMode::LiquidGlass {
            let screen_rect = ctx.screen_rect();
            let bg_painter = ctx.layer_painter(egui::LayerId::background());
            paint_ambient_gradient(
                &bg_painter,
                screen_rect,
                self.ambient_colors,
                false,
                self.settings.glass_tint,
            );
        }

        // Bottom Player Bar
        egui::TopBottomPanel::bottom("player_bar")
            .exact_height(88.0)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_player)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(Margin::symmetric(16.0, 10.0)),
            )
            .show(ctx, |ui| {
                self.render_player_bar(ui, ctx);
            });

        // Left Sidebar
        egui::SidePanel::left("sidebar")
            .default_width(240.0)
            .min_width(200.0)
            .max_width(320.0)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_sidebar)
                    .stroke(if self.settings.theme == ThemeMode::LiquidGlass {
                        Stroke::new(1.0_f32, pal.border)
                    } else {
                        Stroke::NONE
                    })
                    .inner_margin(Margin::symmetric(12.0, 14.0)),
            )
            .show(ctx, |ui| {
                self.render_sidebar(ui, ctx);
            });

        // Main Content Area
        let main_fill = if self.current_view == View::Lyrics
            && self.settings.theme != ThemeMode::LiquidGlass
        {
            Color32::TRANSPARENT
        } else {
            pal.bg_main
        };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(main_fill)
                    .inner_margin(Margin::symmetric(24.0, 14.0)),
            )
            .show(ctx, |ui| {
                if self.current_view == View::Lyrics
                    && self.settings.theme != ThemeMode::LiquidGlass
                {
                    let rect = ui.max_rect().expand2(Vec2::new(24.0, 14.0));
                    paint_ambient_gradient(
                        ui.painter(),
                        rect,
                        self.ambient_colors,
                        self.settings.theme == ThemeMode::Light,
                        0.75,
                    );
                }
                // Top Back / Forward navigation bar
                ui.horizontal(|ui| {
                    let back_btn = egui::Button::new(
                        RichText::new("←").size(15.0).color(if self.nav_back.is_empty() {
                            pal.text_secondary
                        } else {
                            pal.text_primary
                        }),
                    )
                    .fill(pal.bg_card)
                    .rounding(Rounding::same(14.0))
                    .min_size(Vec2::splat(28.0));
                    if ui
                        .add_enabled(!self.nav_back.is_empty(), back_btn)
                        .on_hover_text("Atrás")
                        .clicked()
                    {
                        self.go_back(ctx);
                    }

                    let fwd_btn = egui::Button::new(
                        RichText::new("→").size(15.0).color(if self.nav_forward.is_empty() {
                            pal.text_secondary
                        } else {
                            pal.text_primary
                        }),
                    )
                    .fill(pal.bg_card)
                    .rounding(Rounding::same(14.0))
                    .min_size(Vec2::splat(28.0));
                    if ui
                        .add_enabled(!self.nav_forward.is_empty(), fwd_btn)
                        .on_hover_text("Adelante")
                        .clicked()
                    {
                        self.go_forward(ctx);
                    }
                });
                ui.add_space(8.0);
                if let Some((msg, is_err, _)) = self.status_message.clone() {
                    let bg = if is_err {
                        Color32::from_rgb(130, 32, 32)
                    } else {
                        Color32::from_rgb(24, 110, 56)
                    };
                    egui::Frame::none()
                        .fill(bg)
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::symmetric(12.0, 8.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(msg).color(Color32::WHITE).size(13.0),
                                    )
                                    .wrap(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("✕").clicked() {
                                            self.status_message = None;
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(10.0);
                }

                match self.current_view.clone() {
                    View::Home => self.render_home(ui, ctx),
                    View::Search => self.render_search(ui, ctx),
                    View::LikedSongs => self.render_liked_songs(ui, ctx),
                    View::SavedAlbums => self.render_saved_albums_view(ui, ctx),
                    View::Playlist(id) => self.render_playlist_view(ui, &id, ctx),
                    View::Album(id) => self.render_album_view(ui, &id, ctx),
                    View::Artist(id) => self.render_artist_view(ui, &id, ctx),
                    View::Queue => self.render_queue_view(ui, ctx),
                    View::Lyrics => self.render_lyrics_view(ui, ctx),
                    View::Settings => self.render_settings_view(ui, ctx),
                }
            });

        // Floating Drag & Drop preview badge when dragging a track to a playlist
        if let Some(dragged) = self.dragging_track.clone() {
            let primary_down = ctx.input(|i| i.pointer.primary_down());
            if !primary_down {
                self.dragging_track = None;
            } else {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some(pos) = ctx.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()))
                {
                    let label = format!("♪ {} — {}", dragged.name, dragged.artist_names());
                    let short = if label.chars().count() > 44 {
                        let s: String = label.chars().take(43).collect();
                        format!("{s}…")
                    } else {
                        label
                    };
                    egui::Area::new(egui::Id::new("drag_track_ghost"))
                        .order(egui::Order::Tooltip)
                        .fixed_pos(pos + Vec2::new(14.0, 14.0))
                        .interactable(false)
                        .show(ctx, |ui| {
                            egui::Frame::none()
                                .fill(Color32::from_rgba_unmultiplied(16, 20, 28, 235))
                                .stroke(Stroke::new(1.5_f32, SPOTIFY_GREEN))
                                .rounding(Rounding::same(8.0))
                                .inner_margin(Margin::symmetric(10.0, 6.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(short)
                                            .size(12.5)
                                            .strong()
                                            .color(Color32::WHITE),
                                    );
                                });
                        });
                }
            }
        }
    }
}

impl SpotiRustApp {
    fn render_login_screen(&mut self, ctx: &egui::Context) {
        let pal = self.palette();
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal.bg_main))
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(90.0);
                    egui::Frame::none()
                        .fill(pal.bg_card)
                        .rounding(Rounding::same(14.0))
                        .inner_margin(Margin::same(32.0))
                        .show(ui, |ui| {
                            ui.set_max_width(460.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("SpotiRust")
                                        .size(34.0)
                                        .strong()
                                        .color(SPOTIFY_GREEN),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Cliente de escritorio para Spotify en Rust")
                                        .size(14.0)
                                        .color(pal.text_secondary),
                                );
                                ui.add_space(24.0);
                            });

                            ui.label(RichText::new("Spotify Client ID:").color(pal.text_primary));
                            ui.add_space(4.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.client_id_input)
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(10.0);

                            ui.label(
                                RichText::new(format!(
                                    "Asegúrate de tener esta Redirect URI en tu Spotify Developer Dashboard:\n{REDIRECT_URI}"
                                ))
                                .size(12.0)
                                .color(pal.text_secondary),
                            );
                            ui.add_space(20.0);

                            if let Some((msg, is_err, _)) = &self.status_message {
                                let col = if *is_err {
                                    Color32::from_rgb(255, 110, 110)
                                } else {
                                    SPOTIFY_GREEN
                                };
                                ui.label(RichText::new(msg).color(col).size(13.0));
                                ui.add_space(12.0);
                            }

                            ui.vertical_centered(|ui| {
                                if self.is_logging_in {
                                    ui.spinner();
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("Esperando autorización en el navegador...")
                                            .color(pal.text_secondary),
                                    );
                                } else {
                                    let btn = egui::Button::new(
                                        RichText::new("Conectar con Spotify")
                                            .size(15.0)
                                            .strong()
                                            .color(BG_BLACK),
                                    )
                                    .fill(SPOTIFY_GREEN)
                                    .rounding(Rounding::same(22.0))
                                    .min_size(Vec2::new(220.0, 42.0));

                                    if ui.add(btn).clicked() {
                                        self.start_login(ctx);
                                    }
                                }
                            });
                        });
                });
            });
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("SpotiRust")
                    .size(22.0)
                    .strong()
                    .color(SPOTIFY_GREEN),
            );
        });

        let pal = self.palette();
        let has_native_player = self.local_player.is_some();
        let user_summary = self.user.as_ref().map(|u| {
            let name = u.display_name.as_deref().unwrap_or(&u.id);
            match u.product.as_deref() {
                Some(plan) if !plan.is_empty() => format!("{name} ({plan})"),
                _ if has_native_player => format!("{name} (premium)"),
                _ => name.to_string(),
            }
        });
        if let Some(summary) = user_summary {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(summary).size(12.0).color(pal.text_secondary));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Salir").clicked() {
                        self.logout();
                    }
                });
            });
        }

        ui.add_space(14.0);
        ui.separator();
        ui.add_space(8.0);

        let nav_items = [
            ("Inicio", View::Home),
            ("Buscar", View::Search),
            ("Tus Me Gusta", View::LikedSongs),
            ("Álbumes", View::SavedAlbums),
            ("Cola de reproducción", View::Queue),
            ("Letras", View::Lyrics),
            ("Ajustes", View::Settings),
        ];

        for (label, target) in nav_items {
            let selected = self.current_view == target;
            let text_color = if selected {
                pal.text_primary
            } else {
                pal.text_secondary
            };
            let bg = if selected {
                pal.bg_hover
            } else {
                Color32::TRANSPARENT
            };
            let btn = egui::Button::new(RichText::new(label).size(15.0).color(text_color))
                .fill(bg)
                .min_size(Vec2::new(ui.available_width(), 34.0));
            if ui.add(btn).clicked() {
                self.navigate_to(target, ctx);
            }
        }

        ui.add_space(14.0);
        ui.separator();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("TUS PLAYLISTS")
                    .size(11.0)
                    .strong()
                    .color(pal.text_secondary),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("+ Nueva")
                    .on_hover_text("Crear nueva playlist")
                    .clicked()
                {
                    self.creating_playlist = !self.creating_playlist;
                    self.new_playlist_name.clear();
                }
            });
        });

        if self.creating_playlist {
            ui.add_space(6.0);
            egui::Frame::none()
                .fill(pal.bg_card)
                .rounding(Rounding::same(6.0))
                .inner_margin(Margin::same(8.0))
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_playlist_name)
                            .hint_text("Nombre de playlist")
                            .desired_width(f32::INFINITY),
                    );
                    ui.checkbox(&mut self.new_playlist_public, "Pública");
                    ui.horizontal(|ui| {
                        let create_btn = egui::Button::new(
                            RichText::new("Crear").strong().color(BG_BLACK),
                        )
                        .fill(SPOTIFY_GREEN);
                        if ui.add(create_btn).clicked() {
                            let name = self.new_playlist_name.trim().to_string();
                            if !name.is_empty() {
                                self.create_playlist(name, self.new_playlist_public, ctx);
                                self.creating_playlist = false;
                                self.new_playlist_name.clear();
                            }
                        }
                        if ui.small_button("Cancelar").clicked() {
                            self.creating_playlist = false;
                        }
                    });
                });
        }
        ui.add_space(6.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            let pls = self.playlists.clone();
            let pointer_pos = ctx.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()));
            let pointer_released = ctx.input(|i| i.pointer.any_released());
            let is_dragging = self.dragging_track.is_some();

            for pl in pls {
                let selected = matches!(&self.current_view, View::Playlist(id) if id == &pl.id);
                let col = if selected {
                    SPOTIFY_GREEN
                } else {
                    pal.text_secondary
                };
                let btn = egui::Button::new(RichText::new(&pl.name).size(13.5).color(col))
                    .fill(if selected {
                        pal.bg_hover
                    } else {
                        Color32::TRANSPARENT
                    })
                    .min_size(Vec2::new(ui.available_width(), 28.0));
                let btn_resp = ui.add(btn);

                if is_dragging {
                    let hovered_drop =
                        pointer_pos.map(|p| btn_resp.rect.contains(p)).unwrap_or(false);
                    if hovered_drop {
                        ui.painter().rect(
                            btn_resp.rect,
                            Rounding::same(6.0),
                            Color32::from_rgba_unmultiplied(29, 185, 84, 55),
                            Stroke::new(1.5_f32, SPOTIFY_GREEN),
                        );
                        if pointer_released {
                            if let Some(dragged) = self.dragging_track.take() {
                                self.add_to_playlist_named(
                                    pl.id.clone(),
                                    pl.name.clone(),
                                    dragged,
                                    ctx,
                                );
                            }
                        }
                    }
                } else if btn_resp.clicked() {
                    self.open_playlist(pl.id.clone(), ctx);
                }
            }
        });
    }

    fn render_home(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        egui::ScrollArea::vertical().show(ui, |ui| {
            // Greeting + Spotify-style filter pills
            let greeting = if let Some(u) = &self.user {
                format!("Hola, {}", u.display_name.as_deref().unwrap_or(&u.id))
            } else {
                "Inicio".to_string()
            };
            ui.label(
                RichText::new(greeting)
                    .size(26.0)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (filt, label) in [
                    (HomeFilter::All, "Todo"),
                    (HomeFilter::Playlists, "Playlists"),
                    (HomeFilter::Albums, "Álbumes"),
                    (HomeFilter::Tracks, "Canciones"),
                ] {
                    let active = self.home_filter == filt;
                    let (bg, fg) = if active {
                        if self.settings.theme == ThemeMode::Light {
                            (SPOTIFY_GREEN, Color32::WHITE)
                        } else {
                            (Color32::WHITE, BG_BLACK)
                        }
                    } else {
                        (pal.bg_card, pal.text_primary)
                    };
                    let pill = egui::Button::new(RichText::new(label).size(13.0).strong().color(fg))
                        .fill(bg)
                        .stroke(if active { Stroke::NONE } else { pal.card_stroke })
                        .rounding(Rounding::same(16.0))
                        .min_size(Vec2::new(62.0, 28.0));
                    if ui.add(pill).clicked() {
                        self.home_filter = filt;
                    }
                }
            });
            ui.add_space(16.0);

            let avail_w = ui.available_width().max(380.0);

            // 1. Quick-Access 2-Column Grid (Spotify-style top 8 horizontal tiles with covers)
            if self.home_filter == HomeFilter::All {
                #[derive(Clone)]
                enum QuickTile {
                    Liked,
                    Playlist(Playlist),
                    Album(AlbumSimple),
                }

                let mut tiles: Vec<QuickTile> = Vec::with_capacity(8);
                tiles.push(QuickTile::Liked);

                // Interleave saved albums and playlists that have cover art first
                let mut albums_iter = self.saved_albums.iter().cloned();
                let mut pls_iter = self
                    .playlists
                    .iter()
                    .filter(|p| p.cover_url().is_some())
                    .cloned();
                while tiles.len() < 8 {
                    let mut added = false;
                    if let Some(alb) = albums_iter.next() {
                        tiles.push(QuickTile::Album(alb));
                        added = true;
                    }
                    if tiles.len() < 8 {
                        if let Some(pl) = pls_iter.next() {
                            tiles.push(QuickTile::Playlist(pl));
                            added = true;
                        }
                    }
                    if !added {
                        break;
                    }
                }

                let tile_w = ((avail_w - 12.0) / 2.0).floor().max(180.0);
                let tile_h = 56.0_f32;
                for (row_idx, row) in tiles.chunks(2).enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        for (col_idx, tile) in row.iter().enumerate() {
                            let (card_rect, _) = ui.allocate_exact_size(
                                Vec2::new(tile_w, tile_h),
                                egui::Sense::hover(),
                            );

                            // Clickable hit-box (left/middle area excluding Play button)
                            let mut click_rect = card_rect;
                            click_rect.max.x = (card_rect.max.x - 46.0).max(card_rect.min.x);
                            let tile_resp = ui
                                .interact(
                                    click_rect,
                                    ui.make_persistent_id(("quick_tile", row_idx, col_idx)),
                                    egui::Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);

                            // Card background + hover highlight + crisp border
                            let bg = if tile_resp.hovered() {
                                pal.bg_hover
                            } else {
                                pal.bg_card
                            };
                            ui.painter().rect(
                                card_rect,
                                Rounding::same(8.0),
                                bg,
                                pal.card_stroke,
                            );

                            // Left 56x56 flush cover rect
                            let cover_rect = egui::Rect::from_min_size(
                                card_rect.min,
                                Vec2::splat(tile_h),
                            );
                            let cover_rounding = Rounding {
                                nw: 8.0,
                                sw: 8.0,
                                ne: 0.0,
                                se: 0.0,
                            };

                            let title_text: String = match tile {
                                QuickTile::Liked => {
                                    ui.painter().rect_filled(
                                        cover_rect,
                                        cover_rounding,
                                        Color32::from_rgb(84, 58, 224),
                                    );
                                    ui.painter().text(
                                        cover_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "♥",
                                        egui::FontId::proportional(24.0),
                                        Color32::WHITE,
                                    );
                                    "Tus Me Gusta".to_string()
                                }
                                QuickTile::Playlist(pl) => {
                                    if let Some(url) = pl.cover_url() {
                                        ui.put(
                                            cover_rect,
                                            egui::Image::new(url)
                                                .fit_to_exact_size(Vec2::splat(tile_h))
                                                .rounding(cover_rounding),
                                        );
                                    } else {
                                        ui.painter().rect_filled(
                                            cover_rect,
                                            cover_rounding,
                                            pal.bg_hover,
                                        );
                                        ui.painter().text(
                                            cover_rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "♪",
                                            egui::FontId::proportional(22.0),
                                            pal.text_secondary,
                                        );
                                    }
                                    pl.name.clone()
                                }
                                QuickTile::Album(alb) => {
                                    if let Some(url) =
                                        alb.images.first().map(|i| i.url.as_str())
                                    {
                                        ui.put(
                                            cover_rect,
                                            egui::Image::new(url)
                                                .fit_to_exact_size(Vec2::splat(tile_h))
                                                .rounding(cover_rounding),
                                        );
                                    }
                                    alb.name.clone()
                                }
                            };

                            // Left-aligned, vertically-centered truncated title
                            let text_rect = egui::Rect::from_min_max(
                                egui::pos2(card_rect.min.x + tile_h + 12.0, card_rect.min.y),
                                egui::pos2(card_rect.max.x - 48.0, card_rect.max.y),
                            );
                            ui.allocate_new_ui(
                                egui::UiBuilder::new()
                                    .max_rect(text_rect)
                                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                                |ui| {
                                    ui.set_clip_rect(ui.clip_rect().intersect(text_rect));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&title_text)
                                                .size(14.0)
                                                .strong()
                                                .color(pal.text_primary),
                                        )
                                        .truncate(),
                                    );
                                },
                            );

                            // Right-aligned vertically-centered Play button
                            let play_rect = egui::Rect::from_center_size(
                                egui::pos2(card_rect.max.x - 24.0, card_rect.center().y),
                                Vec2::splat(30.0),
                            );
                            let play_btn = egui::Button::new(
                                RichText::new("▶").size(13.0).color(BG_BLACK),
                            )
                            .fill(SPOTIFY_GREEN)
                            .rounding(Rounding::same(15.0))
                            .min_size(Vec2::splat(30.0));
                            if ui.put(play_rect, play_btn).clicked() {
                                match tile {
                                    QuickTile::Liked => {
                                        if !self.saved_tracks.is_empty() {
                                            let liked = self.saved_tracks.clone();
                                            self.playing_from_liked = true;
                                            self.play_tracks_smart(&liked, 0, None, ctx);
                                        }
                                    }
                                    QuickTile::Playlist(pl) => {
                                        self.open_playlist(pl.id.clone(), ctx);
                                        self.play_context(pl.uri.clone(), None, ctx);
                                    }
                                    QuickTile::Album(alb) => {
                                        self.fetch_album_tracks(alb.clone(), true, false, ctx);
                                    }
                                }
                            }

                            if tile_resp.clicked() {
                                match tile {
                                    QuickTile::Liked => self.navigate_to(View::LikedSongs, ctx),
                                    QuickTile::Playlist(pl) => {
                                        self.open_playlist(pl.id.clone(), ctx);
                                    }
                                    QuickTile::Album(alb) => {
                                        self.fetch_album_tracks(alb.clone(), false, true, ctx);
                                    }
                                }
                            }
                        }
                    });
                    ui.add_space(8.0);
                }

                ui.add_space(16.0);

                // 2. Spotlight Banner ("Destacado para ti" — big cover + controls like Spotify)
                let spotlight = self
                    .recent_tracks
                    .first()
                    .or_else(|| self.top_tracks.first())
                    .cloned();
                if let Some(spot) = spotlight {
                    ui.label(
                        RichText::new("Destacado para ti")
                            .size(19.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    egui::Frame::none()
                        .fill(pal.bg_card)
                        .stroke(pal.card_stroke)
                        .rounding(Rounding::same(12.0))
                        .inner_margin(Margin::same(16.0))
                        .show(ui, |ui| {
                            ui.set_width((avail_w - 32.0).max(320.0));
                            ui.horizontal(|ui| {
                                if let Some(cover) =
                                    spot.cover_url().or_else(|| spot.cover_url_small())
                                {
                                    let img_resp = ui.add(
                                        egui::Image::new(cover)
                                            .fit_to_exact_size(Vec2::splat(138.0))
                                            .rounding(Rounding::same(10.0))
                                            .sense(egui::Sense::click()),
                                    );
                                    if let Some(alb) = &spot.album {
                                        if alb.id.is_some()
                                            && img_resp.on_hover_text("Ver álbum").clicked()
                                        {
                                            self.fetch_album_tracks(alb.clone(), false, true, ctx);
                                        }
                                    }
                                    ui.add_space(18.0);
                                }
                                ui.vertical(|ui| {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(format!("CANCIÓN • {}", spot.album_name()))
                                            .size(11.5)
                                            .strong()
                                            .color(pal.text_secondary),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(&spot.name)
                                            .size(23.0)
                                            .strong()
                                            .color(pal.text_primary),
                                    );
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        self.render_clickable_artists(
                                            ui,
                                            &spot.artists,
                                            pal.text_secondary,
                                            14.0,
                                            ctx,
                                        );
                                    });
                                    ui.add_space(14.0);
                                    ui.horizontal(|ui| {
                                        let play_btn = egui::Button::new(
                                            RichText::new("▶  Reproducir")
                                                .size(13.5)
                                                .strong()
                                                .color(BG_BLACK),
                                        )
                                        .fill(SPOTIFY_GREEN)
                                        .rounding(Rounding::same(18.0))
                                        .min_size(Vec2::new(118.0, 34.0));
                                        if ui.add(play_btn).clicked() {
                                            let list = if !self.recent_tracks.is_empty() {
                                                self.recent_tracks.clone()
                                            } else {
                                                self.top_tracks.clone()
                                            };
                                            self.play_tracks_smart(&list, 0, None, ctx);
                                        }
                                        ui.add_space(8.0);
                                        let liked = spot
                                            .id
                                            .as_ref()
                                            .map(|id| self.saved_ids.contains(id))
                                            .unwrap_or(false);
                                        let like_btn = egui::Button::new(
                                            RichText::new(if liked { "♥" } else { "♡" })
                                                .size(16.0)
                                                .color(if liked {
                                                    SPOTIFY_GREEN
                                                } else {
                                                    pal.text_primary
                                                }),
                                        )
                                        .fill(pal.bg_hover)
                                        .rounding(Rounding::same(18.0))
                                        .min_size(Vec2::splat(34.0));
                                        if ui.add(like_btn).clicked() {
                                            self.toggle_like(&spot, ctx);
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("+ Cola")
                                                        .size(12.5)
                                                        .color(pal.text_primary),
                                                )
                                                .fill(pal.bg_hover)
                                                .rounding(Rounding::same(18.0))
                                                .min_size(Vec2::new(68.0, 34.0)),
                                            )
                                            .clicked()
                                        {
                                            self.add_track_to_queue_smart(&spot, ctx);
                                        }
                                    });
                                });
                            });
                        });
                    ui.add_space(22.0);
                }
            }

            // 3. Visual Playlists Grid
            if matches!(self.home_filter, HomeFilter::All | HomeFilter::Playlists)
                && !self.playlists.is_empty()
            {
                ui.label(
                    RichText::new("Tus playlists")
                        .size(19.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(10.0);
                let pls: Vec<Playlist> = if self.home_filter == HomeFilter::All {
                    self.playlists.iter().take(10).cloned().collect()
                } else {
                    self.playlists.clone()
                };
                self.render_playlist_card_grid(ui, &pls, ctx);
                ui.add_space(22.0);
            }

            // 4. Visual Saved Albums Grid
            if matches!(self.home_filter, HomeFilter::All | HomeFilter::Albums)
                && !self.saved_albums.is_empty()
            {
                ui.label(
                    RichText::new("Tus álbumes guardados")
                        .size(19.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(10.0);
                let albums: Vec<AlbumSimple> = if self.home_filter == HomeFilter::All {
                    self.saved_albums.iter().take(10).cloned().collect()
                } else {
                    self.saved_albums.clone()
                };
                self.render_album_grid(ui, &albums, ctx);
                ui.add_space(22.0);
            }

            // 5. Visual Top Tracks Cover Grid
            if matches!(self.home_filter, HomeFilter::All | HomeFilter::Tracks)
                && !self.top_tracks.is_empty()
            {
                ui.label(
                    RichText::new("Tus canciones más escuchadas")
                        .size(19.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(10.0);
                let tracks = self.top_tracks.clone();
                self.render_track_card_grid(ui, &tracks, 10, ctx);
                ui.add_space(22.0);
            }

            // 6. Visual Recently Played Cover Grid (deduplicated)
            if matches!(self.home_filter, HomeFilter::All | HomeFilter::Tracks) {
                ui.label(
                    RichText::new("Escuchado recientemente")
                        .size(19.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(10.0);
                if self.recent_tracks.is_empty() {
                    ui.label(
                        RichText::new("No hay historial reciente o está cargando...")
                            .color(pal.text_secondary),
                    );
                } else {
                    let mut seen = HashSet::new();
                    let deduped: Vec<Track> = self
                        .recent_tracks
                        .iter()
                        .filter(|t| seen.insert(t.uri.clone()))
                        .cloned()
                        .collect();
                    self.render_track_card_grid(ui, &deduped, 10, ctx);
                }
            }
        });
    }

    fn render_playlist_card_grid(
        &mut self,
        ui: &mut egui::Ui,
        playlists: &[Playlist],
        ctx: &egui::Context,
    ) {
        let pal = self.palette();
        let avail_w = ui.available_width();
        let cols = ((avail_w + 10.0) / 178.0).floor().max(1.0) as usize;

        for row in playlists.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for pl in row {
                    egui::Frame::none()
                        .fill(pal.bg_card)
                        .stroke(pal.card_stroke)
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::same(10.0))
                        .show(ui, |ui| {
                            ui.set_width(148.0);
                            ui.vertical(|ui| {
                                let cover_clicked = if let Some(url) = pl.cover_url() {
                                    ui.add(
                                        egui::Image::new(url)
                                            .fit_to_exact_size(Vec2::splat(148.0))
                                            .rounding(Rounding::same(6.0))
                                            .sense(egui::Sense::click()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                } else {
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::splat(148.0),
                                        egui::Sense::click(),
                                    );
                                    ui.painter().rect_filled(
                                        rect,
                                        Rounding::same(6.0),
                                        pal.bg_hover,
                                    );
                                    ui.painter().text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "♪",
                                        egui::FontId::proportional(42.0),
                                        pal.text_secondary,
                                    );
                                    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                                };
                                if cover_clicked {
                                    self.open_playlist(pl.id.clone(), ctx);
                                }
                                ui.add_space(8.0);
                                let title_resp = ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(&pl.name)
                                                .size(13.5)
                                                .strong()
                                                .color(pal.text_primary),
                                        )
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if title_resp.clicked() {
                                    self.open_playlist(pl.id.clone(), ctx);
                                }
                                let sub = pl
                                    .tracks
                                    .as_ref()
                                    .map(|t| format!("{} canciones", t.total))
                                    .unwrap_or_else(|| "Playlist".to_string());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(sub).size(11.5).color(pal.text_secondary),
                                    )
                                    .truncate(),
                                );
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    let play_btn = egui::Button::new(
                                        RichText::new("▶").size(12.0).color(BG_BLACK),
                                    )
                                    .fill(SPOTIFY_GREEN)
                                    .rounding(Rounding::same(14.0))
                                    .min_size(Vec2::splat(26.0));
                                    if ui.add(play_btn).clicked() {
                                        self.open_playlist(pl.id.clone(), ctx);
                                        self.play_context(pl.uri.clone(), None, ctx);
                                    }
                                    if ui.small_button("Abrir").clicked() {
                                        self.open_playlist(pl.id.clone(), ctx);
                                    }
                                });
                            });
                        });
                }
            });
            ui.add_space(10.0);
        }
    }

    fn render_track_card_grid(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        max_items: usize,
        ctx: &egui::Context,
    ) {
        let pal = self.palette();
        let avail_w = ui.available_width();
        let cols = ((avail_w + 10.0) / 178.0).floor().max(1.0) as usize;
        let shown: Vec<(usize, Track)> = tracks
            .iter()
            .enumerate()
            .take(max_items)
            .map(|(i, t)| (i, t.clone()))
            .collect();

        for row in shown.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for (orig_idx, track) in row {
                    egui::Frame::none()
                        .fill(pal.bg_card)
                        .stroke(pal.card_stroke)
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::same(10.0))
                        .show(ui, |ui| {
                            ui.set_width(148.0);
                            ui.vertical(|ui| {
                                if let Some(url) =
                                    track.cover_url().or_else(|| track.cover_url_small())
                                {
                                    let img_resp = ui
                                        .add(
                                            egui::Image::new(url)
                                                .fit_to_exact_size(Vec2::splat(148.0))
                                                .rounding(Rounding::same(6.0))
                                                .sense(egui::Sense::click()),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text("Reproducir");
                                    if img_resp.clicked() {
                                        self.play_tracks_smart(tracks, *orig_idx, None, ctx);
                                    }
                                }
                                ui.add_space(8.0);
                                let title_resp = ui
                                    .add(
                                        egui::Label::new(
                                            RichText::new(&track.name)
                                                .size(13.5)
                                                .strong()
                                                .color(pal.text_primary),
                                        )
                                        .truncate()
                                        .sense(egui::Sense::drag()),
                                    )
                                    .on_hover_text("Arrastra a una playlist para añadir");
                                if title_resp.drag_started() {
                                    self.dragging_track = Some(track.clone());
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(track.artist_names())
                                            .size(11.5)
                                            .color(pal.text_secondary),
                                    )
                                    .truncate(),
                                );
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    let play_btn = egui::Button::new(
                                        RichText::new("▶").size(12.0).color(BG_BLACK),
                                    )
                                    .fill(SPOTIFY_GREEN)
                                    .rounding(Rounding::same(14.0))
                                    .min_size(Vec2::splat(26.0));
                                    if ui.add(play_btn).clicked() {
                                        self.play_tracks_smart(tracks, *orig_idx, None, ctx);
                                    }
                                    if let Some(alb) = &track.album {
                                        if alb.id.is_some() && ui.small_button("Álbum").clicked() {
                                            self.fetch_album_tracks(alb.clone(), false, true, ctx);
                                        }
                                    }
                                });
                            });
                        });
                }
            });
            ui.add_space(10.0);
        }
    }

    fn render_search(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        ui.label(RichText::new("Buscar").size(26.0).strong().color(pal.text_primary));
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.search_query)
                    .hint_text("¿Qué quieres escuchar? (canción, artista, álbum, playlist)")
                    .desired_width(420.0),
            );
            let enter_pressed =
                resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            let search_btn = egui::Button::new(
                RichText::new("Buscar").strong().color(BG_BLACK),
            )
            .fill(SPOTIFY_GREEN)
            .rounding(Rounding::same(16.0));

            if ui.add(search_btn).clicked() || enter_pressed {
                self.run_search(ctx);
            }
            if self.is_searching {
                ui.spinner();
            }
        });

        ui.add_space(16.0);

        let Some(res) = self.search_results.clone() else {
            ui.label(
                RichText::new("Escribe un término y presiona Enter o Buscar.")
                    .color(pal.text_secondary),
            );
            return;
        };

        egui::ScrollArea::vertical().show(ui, |ui| {
            if let Some(artists) = &res.artists {
                if !artists.items.is_empty() {
                    ui.label(RichText::new("Artistas").size(18.0).strong().color(pal.text_primary));
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for art in artists.items.iter().take(6) {
                            egui::Frame::none()
                                .fill(pal.bg_card)
                                .rounding(Rounding::same(8.0))
                                .inner_margin(Margin::same(10.0))
                                .show(ui, |ui| {
                                    ui.set_width(130.0);
                                    ui.vertical_centered(|ui| {
                                        if let Some(img) = art.images.first() {
                                            ui.add(
                                                egui::Image::new(&img.url)
                                                    .fit_to_exact_size(Vec2::splat(100.0))
                                                    .rounding(Rounding::same(50.0)),
                                            );
                                            ui.add_space(6.0);
                                        }
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&art.name).strong().color(pal.text_primary),
                                            )
                                            .truncate(),
                                        );
                                        ui.add_space(4.0);
                                        if ui.small_button("Ver perfil").clicked() {
                                            self.open_artist(art.id.clone(), ctx);
                                        }
                                    });
                                });
                        }
                    });
                    ui.add_space(18.0);
                }
            }

            if let Some(tracks) = &res.tracks {
                if !tracks.items.is_empty() {
                    ui.label(RichText::new("Canciones").size(18.0).strong().color(pal.text_primary));
                    ui.add_space(6.0);
                    self.render_track_list(ui, &tracks.items, None, ctx);
                    ui.add_space(18.0);
                }
            }

            if let Some(albums) = &res.albums {
                if !albums.items.is_empty() {
                    ui.label(RichText::new("Álbumes").size(18.0).strong().color(pal.text_primary));
                    ui.add_space(6.0);
                    let list: Vec<AlbumSimple> = albums.items.iter().take(8).cloned().collect();
                    self.render_album_grid(ui, &list, ctx);
                    ui.add_space(18.0);
                }
            }

            if let Some(playlists) = &res.playlists {
                let valid_pls: Vec<&Playlist> =
                    playlists.items.iter().filter_map(|p| p.as_ref()).collect();
                if !valid_pls.is_empty() {
                    ui.label(RichText::new("Playlists").size(18.0).strong().color(pal.text_primary));
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        for pl in valid_pls.into_iter().take(8) {
                            egui::Frame::none()
                                .fill(pal.bg_card)
                                .rounding(Rounding::same(8.0))
                                .inner_margin(Margin::same(10.0))
                                .show(ui, |ui| {
                                    ui.set_width(150.0);
                                    if let Some(url) = pl.cover_url() {
                                        ui.add(
                                            egui::Image::new(url)
                                                .fit_to_exact_size(Vec2::splat(130.0))
                                                .rounding(Rounding::same(4.0)),
                                        );
                                    }
                                    ui.add_space(6.0);
                                    ui.label(RichText::new(&pl.name).strong().color(pal.text_primary));
                                    if ui.small_button("Abrir").clicked() {
                                        self.open_playlist(pl.id.clone(), ctx);
                                    }
                                });
                        }
                    });
                }
            }
        });
    }

    fn render_liked_songs(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("♥ Tus Me Gusta")
                    .size(26.0)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(12.0);
            if !self.saved_tracks.is_empty() {
                let btn = egui::Button::new(
                    RichText::new("▶ Reproducir todo").strong().color(BG_BLACK),
                )
                .fill(SPOTIFY_GREEN)
                .rounding(Rounding::same(18.0));
                if ui.add(btn).clicked() {
                    let tracks = self.saved_tracks.clone();
                    let start_idx = if self
                        .local_player
                        .as_ref()
                        .map(|lp| lp.is_shuffle())
                        .unwrap_or(false)
                        && tracks.len() > 1
                    {
                        use rand::Rng;
                        rand::thread_rng().gen_range(0..tracks.len())
                    } else {
                        0
                    };
                    self.play_tracks_smart(&tracks, start_idx, None, ctx);
                }
            }
            ui.add_space(10.0);
            let count_text = match self.saved_tracks_total {
                Some(tot) => format!("Mostrando {} de {}", self.saved_tracks.len(), tot),
                None => format!("{} canciones", self.saved_tracks.len()),
            };
            ui.label(RichText::new(count_text).size(13.0).color(pal.text_secondary));
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.liked_filter)
                    .hint_text("Filtrar por canción, artista o álbum...")
                    .desired_width(280.0),
            );
            if !self.liked_filter.is_empty() && ui.small_button("✕").clicked() {
                self.liked_filter.clear();
            }
            ui.add_space(12.0);
            ui.label(RichText::new("Ordenar:").size(12.5).color(pal.text_secondary));
            egui::ComboBox::from_id_salt("liked_sort")
                .selected_text(self.liked_sort.label())
                .width(145.0)
                .show_ui(ui, |ui| {
                    for opt in [
                        SortOrder::Original,
                        SortOrder::TitleAsc,
                        SortOrder::ArtistAsc,
                        SortOrder::AlbumAsc,
                        SortOrder::DurationAsc,
                        SortOrder::DurationDesc,
                    ] {
                        ui.selectable_value(&mut self.liked_sort, opt, opt.label());
                    }
                });
        });
        ui.add_space(10.0);

        let has_more = self
            .saved_tracks_total
            .map(|tot| self.saved_tracks.len() < tot as usize)
            .unwrap_or(false);

        let filter_q = self.liked_filter.trim().to_lowercase();
        let mut tracks: Vec<Track> = if filter_q.is_empty() {
            self.saved_tracks.clone()
        } else {
            self.saved_tracks
                .iter()
                .filter(|t| {
                    t.name.to_lowercase().contains(&filter_q)
                        || t.artist_names().to_lowercase().contains(&filter_q)
                        || t.album_name().to_lowercase().contains(&filter_q)
                })
                .cloned()
                .collect()
        };
        self.liked_sort.apply(&mut tracks);

        egui::ScrollArea::vertical().show(ui, |ui| {
            self.render_track_list(ui, &tracks, None, ctx);

            if has_more {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    if self.loading_more_saved {
                        ui.spinner();
                    } else {
                        let more_btn = egui::Button::new(
                            RichText::new("Cargar más canciones").strong().color(pal.text_primary),
                        )
                        .fill(pal.bg_hover)
                        .rounding(Rounding::same(16.0))
                        .min_size(Vec2::new(200.0, 34.0));
                        if ui.add(more_btn).clicked() {
                            self.load_more_saved_tracks(ctx);
                        }
                    }
                });
                ui.add_space(16.0);
            }
        });
    }

    fn render_playlist_view(&mut self, ui: &mut egui::Ui, playlist_id: &str, ctx: &egui::Context) {
        let pal = self.palette();
        let playlist = self.playlists.iter().find(|p| p.id == playlist_id).cloned();

        if let Some(pl) = &playlist {
            ui.horizontal(|ui| {
                if let Some(url) = pl.cover_url() {
                    ui.add(
                        egui::Image::new(url)
                            .fit_to_exact_size(Vec2::splat(110.0))
                            .rounding(Rounding::same(6.0)),
                    );
                    ui.add_space(14.0);
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new("PLAYLIST").size(11.0).color(pal.text_secondary));
                    ui.label(RichText::new(&pl.name).size(26.0).strong().color(pal.text_primary));
                    if let Some(desc) = &pl.description {
                        if !desc.is_empty() {
                            ui.label(RichText::new(desc).size(12.5).color(pal.text_secondary));
                        }
                    }
                    ui.add_space(8.0);
                    let btn = egui::Button::new(
                        RichText::new("▶ Reproducir").strong().color(BG_BLACK),
                    )
                    .fill(SPOTIFY_GREEN)
                    .rounding(Rounding::same(18.0));
                    if ui.add(btn).clicked() {
                        if self.use_local_player && !self.current_playlist_tracks.is_empty() {
                            let tracks = self.current_playlist_tracks.clone();
                            self.play_tracks_smart(&tracks, 0, Some(&pl.uri), ctx);
                        } else {
                            self.play_context(pl.uri.clone(), None, ctx);
                        }
                    }
                });
            });
            ui.add_space(16.0);
        }

        if self.loading_playlist_id.as_deref() == Some(playlist_id) {
            ui.spinner();
            return;
        }

        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.playlist_filter)
                    .hint_text("Filtrar en esta playlist...")
                    .desired_width(260.0),
            );
            if !self.playlist_filter.is_empty() && ui.small_button("✕").clicked() {
                self.playlist_filter.clear();
            }
            ui.add_space(12.0);
            ui.label(RichText::new("Ordenar:").size(12.5).color(pal.text_secondary));
            egui::ComboBox::from_id_salt("playlist_sort")
                .selected_text(self.playlist_sort.label())
                .width(145.0)
                .show_ui(ui, |ui| {
                    for opt in [
                        SortOrder::Original,
                        SortOrder::TitleAsc,
                        SortOrder::ArtistAsc,
                        SortOrder::AlbumAsc,
                        SortOrder::DurationAsc,
                        SortOrder::DurationDesc,
                    ] {
                        ui.selectable_value(&mut self.playlist_sort, opt, opt.label());
                    }
                });
        });
        ui.add_space(10.0);

        let pl_name_for_add = playlist
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Playlist".to_string());
        let context_uri = playlist.map(|p| p.uri);
        let filter_q = self.playlist_filter.trim().to_lowercase();
        let mut tracks: Vec<Track> = if filter_q.is_empty() {
            self.current_playlist_tracks.clone()
        } else {
            self.current_playlist_tracks
                .iter()
                .filter(|t| {
                    t.name.to_lowercase().contains(&filter_q)
                        || t.artist_names().to_lowercase().contains(&filter_q)
                        || t.album_name().to_lowercase().contains(&filter_q)
                })
                .cloned()
                .collect()
        };
        self.playlist_sort.apply(&mut tracks);
        egui::ScrollArea::vertical().show(ui, |ui| {
            if tracks.is_empty() && filter_q.is_empty() {
                ui.label(
                    RichText::new("Esta playlist está vacía. Arrastra cualquier canción hacia esta playlist en la barra lateral para empezar.")
                        .size(13.5)
                        .color(pal.text_secondary),
                );
            } else {
                self.render_track_list(ui, &tracks, context_uri.as_deref(), ctx);
            }

            // Recommended tracks section (shown whenever the playlist has at least 1 song)
            if !self.current_playlist_tracks.is_empty() {
                ui.add_space(22.0);
                ui.separator();
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Recomendado")
                                .size(19.0)
                                .strong()
                                .color(pal.text_primary),
                        );
                        ui.label(
                            RichText::new("Basado en lo que hay en esta playlist")
                                .size(12.5)
                                .color(pal.text_secondary),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new("↻ Actualizar").size(12.5))
                            .clicked()
                        {
                            let seeds = self.current_playlist_tracks.clone();
                            self.fetch_playlist_recommendations(
                                playlist_id.to_string(),
                                seeds,
                                ctx,
                            );
                        }
                    });
                });
                ui.add_space(10.0);

                if self.loading_playlist_recs {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Buscando canciones recomendadas...")
                                .color(pal.text_secondary),
                        );
                    });
                } else {
                    let recs = self.playlist_recs.clone();
                    let total_row_width = ui.available_width().max(360.0);
                    let inner_row_width = (total_row_width - 20.0).max(320.0);
                    let right_col_width = 135.0_f32;
                    for (rec_idx, rec) in recs.iter().enumerate() {
                        egui::Frame::none()
                            .fill(pal.bg_card)
                            .stroke(pal.card_stroke)
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::symmetric(10.0, 6.0))
                            .show(ui, |ui| {
                                ui.set_width(inner_row_width);
                                ui.set_max_width(inner_row_width);
                                ui.horizontal(|ui| {
                                    let has_cover = rec.cover_url_small().is_some();
                                    let left_fixed = if has_cover { 48.0 } else { 4.0 };
                                    let text_max_w =
                                        (inner_row_width - left_fixed - right_col_width).max(110.0);

                                    if let Some(cover) = rec.cover_url_small() {
                                        ui.add(
                                            egui::Image::new(cover)
                                                .fit_to_exact_size(Vec2::splat(36.0))
                                                .rounding(Rounding::same(4.0)),
                                        );
                                        ui.add_space(6.0);
                                    }

                                    ui.allocate_ui_with_layout(
                                        Vec2::new(text_max_w, 36.0),
                                        egui::Layout::top_down(egui::Align::LEFT),
                                        |ui| {
                                            let clip = ui.clip_rect().intersect(ui.max_rect());
                                            ui.set_clip_rect(clip);
                                            ui.set_max_width(text_max_w);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&rec.name)
                                                        .size(13.5)
                                                        .strong()
                                                        .color(pal.text_primary),
                                                )
                                                .truncate(),
                                            );
                                            ui.horizontal(|ui| {
                                                self.render_clickable_artists(
                                                    ui,
                                                    &rec.artists,
                                                    pal.text_secondary,
                                                    12.0,
                                                    ctx,
                                                );
                                                ui.label(
                                                    RichText::new("•")
                                                        .size(12.0)
                                                        .color(pal.text_secondary),
                                                );
                                                self.render_clickable_album(
                                                    ui,
                                                    rec.album.as_ref(),
                                                    pal.text_secondary,
                                                    12.0,
                                                    ctx,
                                                );
                                            });
                                        },
                                    );

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let add_btn = egui::Button::new(
                                                RichText::new("+ Añadir")
                                                    .size(12.0)
                                                    .strong()
                                                    .color(BG_BLACK),
                                            )
                                            .fill(SPOTIFY_GREEN)
                                            .rounding(Rounding::same(14.0));
                                            if ui.add(add_btn).clicked() {
                                                self.add_to_playlist_named(
                                                    playlist_id.to_string(),
                                                    pl_name_for_add.clone(),
                                                    rec.clone(),
                                                    ctx,
                                                );
                                            }
                                            if ui
                                                .small_button("▶")
                                                .on_hover_text("Escuchar")
                                                .clicked()
                                            {
                                                self.play_tracks_smart(&recs, rec_idx, None, ctx);
                                            }
                                        },
                                    );
                                });
                            });
                        ui.add_space(4.0);
                    }
                }
            }
        });
    }

    fn render_saved_albums_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        ui.label(
            RichText::new("Álbumes guardados")
                .size(26.0)
                .strong()
                .color(pal.text_primary),
        );
        ui.add_space(14.0);

        if self.saved_albums.is_empty() {
            ui.label(
                RichText::new("No tienes álbumes guardados todavía. Abre cualquier álbum y pulsa 'Guardar álbum'.")
                    .color(pal.text_secondary),
            );
            return;
        }

        let albums = self.saved_albums.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            self.render_album_grid(ui, &albums, ctx);
        });
    }

    fn render_album_grid(
        &mut self,
        ui: &mut egui::Ui,
        albums: &[AlbumSimple],
        ctx: &egui::Context,
    ) {
        let pal = self.palette();
        let avail_w = ui.available_width();
        let cols = ((avail_w + 10.0) / 184.0).floor().max(1.0) as usize;

        for row in albums.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for alb in row {
                    egui::Frame::none()
                        .fill(pal.bg_card)
                        .rounding(Rounding::same(8.0))
                        .inner_margin(Margin::same(10.0))
                        .show(ui, |ui| {
                            ui.set_width(154.0);
                            ui.vertical(|ui| {
                                if let Some(img) = alb.images.first() {
                                    let img_resp = ui.add(
                                        egui::Image::new(&img.url)
                                            .fit_to_exact_size(Vec2::splat(134.0))
                                            .rounding(Rounding::same(4.0))
                                            .sense(egui::Sense::click()),
                                    );
                                    if img_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if img_resp.on_hover_text("Abrir álbum").clicked() {
                                        self.fetch_album_tracks(alb.clone(), false, true, ctx);
                                    }
                                }
                                ui.add_space(6.0);
                                let title_resp = ui.add(
                                    egui::Label::new(
                                        RichText::new(&alb.name).strong().color(pal.text_primary),
                                    )
                                    .truncate()
                                    .sense(egui::Sense::click()),
                                );
                                if title_resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if title_resp.on_hover_text("Abrir álbum").clicked() {
                                    self.fetch_album_tracks(alb.clone(), false, true, ctx);
                                }
                                ui.horizontal(|ui| {
                                    self.render_clickable_artists(
                                        ui,
                                        &alb.artists,
                                        pal.text_secondary,
                                        12.0,
                                        ctx,
                                    );
                                });
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if ui.small_button("▶ Reproducir").clicked() {
                                        self.fetch_album_tracks(alb.clone(), true, false, ctx);
                                    }
                                    if ui.small_button("Abrir").clicked() {
                                        self.fetch_album_tracks(alb.clone(), false, true, ctx);
                                    }
                                });
                            });
                        });
                }
            });
            ui.add_space(10.0);
        }
    }

    fn render_album_view(&mut self, ui: &mut egui::Ui, album_id: &str, ctx: &egui::Context) {
        let pal = self.palette();
        let album = self.current_album.clone();
        if let Some(alb) = &album {
            ui.horizontal(|ui| {
                if let Some(img) = alb.images.first() {
                    ui.add(
                        egui::Image::new(&img.url)
                            .fit_to_exact_size(Vec2::splat(110.0))
                            .rounding(Rounding::same(6.0)),
                    );
                    ui.add_space(14.0);
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new("ÁLBUM").size(11.0).color(pal.text_secondary));
                    ui.label(RichText::new(&alb.name).size(26.0).strong().color(pal.text_primary));
                    let artists = alb
                        .artists
                        .iter()
                        .map(|a| a.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    if !artists.is_empty() {
                        ui.label(RichText::new(artists).size(13.0).color(pal.text_secondary));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if !self.current_album_tracks.is_empty() {
                            let btn = egui::Button::new(
                                RichText::new("▶ Reproducir").strong().color(BG_BLACK),
                            )
                            .fill(SPOTIFY_GREEN)
                            .rounding(Rounding::same(18.0));
                            if ui.add(btn).clicked() {
                                let tracks = self.current_album_tracks.clone();
                                let uri = alb.uri.as_deref();
                                self.play_tracks_smart(&tracks, 0, uri, ctx);
                            }
                        }
                        let is_saved = alb
                            .id
                            .as_ref()
                            .map(|id| self.saved_album_ids.contains(id))
                            .unwrap_or(false);
                        let save_label = if is_saved {
                            "♥ Guardado"
                        } else {
                            "♡ Guardar álbum"
                        };
                        let save_col = if is_saved {
                            SPOTIFY_GREEN
                        } else {
                            pal.text_primary
                        };
                        let save_btn = egui::Button::new(
                            RichText::new(save_label).strong().color(save_col),
                        )
                        .fill(pal.bg_hover)
                        .rounding(Rounding::same(18.0));
                        if ui.add(save_btn).clicked() {
                            self.toggle_save_album(alb, ctx);
                        }
                    });
                });
            });
            ui.add_space(16.0);
        }

        if self.loading_album_id.as_deref() == Some(album_id) {
            ui.spinner();
            return;
        }

        let context_uri = album.and_then(|a| a.uri);
        let tracks = self.current_album_tracks.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            self.render_track_list(ui, &tracks, context_uri.as_deref(), ctx);
        });
    }

    fn render_artist_view(&mut self, ui: &mut egui::Ui, artist_id: &str, ctx: &egui::Context) {
        let pal = self.palette();
        if self.loading_artist_id.as_deref() == Some(artist_id) {
            ui.spinner();
            return;
        }

        let artist = self.current_artist.clone();
        if let Some(art) = &artist {
            ui.horizontal(|ui| {
                if let Some(img) = art.images.first() {
                    ui.add(
                        egui::Image::new(&img.url)
                            .fit_to_exact_size(Vec2::splat(120.0))
                            .rounding(Rounding::same(60.0)),
                    );
                    ui.add_space(16.0);
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new("ARTISTA").size(11.0).color(pal.text_secondary));
                    ui.label(RichText::new(&art.name).size(28.0).strong().color(pal.text_primary));
                    if !art.genres.is_empty() {
                        ui.label(
                            RichText::new(art.genres.join(" • "))
                                .size(12.5)
                                .color(pal.text_secondary),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if !self.current_artist_top.is_empty() {
                            let btn = egui::Button::new(
                                RichText::new("▶ Reproducir populares").strong().color(BG_BLACK),
                            )
                            .fill(SPOTIFY_GREEN)
                            .rounding(Rounding::same(18.0));
                            if ui.add(btn).clicked() {
                                let tracks = self.current_artist_top.clone();
                                self.play_tracks_smart(&tracks, 0, None, ctx);
                            }
                        }
                        let radio_btn = egui::Button::new(
                            RichText::new("📻 Radio del artista")
                                .strong()
                                .color(pal.text_primary),
                        )
                        .fill(pal.bg_hover)
                        .rounding(Rounding::same(18.0));
                        if ui.add(radio_btn).clicked() {
                            self.start_radio_for_seed(
                                Some(art.id.clone()),
                                art.name.clone(),
                                None,
                                true,
                                ctx,
                            );
                        }
                    });
                });
            });
            ui.add_space(18.0);
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            if !self.current_artist_top.is_empty() {
                ui.label(
                    RichText::new("Canciones populares")
                        .size(18.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(8.0);
                let tracks = self.current_artist_top.clone();
                self.render_track_list(ui, &tracks, None, ctx);
                ui.add_space(20.0);
            }

            if !self.current_artist_albums.is_empty() {
                ui.label(
                    RichText::new("Álbumes y sencillos")
                        .size(18.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(8.0);
                let albums = self.current_artist_albums.clone();
                self.render_album_grid(ui, &albums, ctx);
            }
        });
    }

    fn render_queue_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Cola de reproducción")
                    .size(24.0)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(12.0);
            if ui.button("↻ Actualizar").clicked() {
                self.fetch_queue(ctx);
            }
        });
        ui.add_space(14.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            if let Some(curr) = self.queue.currently_playing.clone() {
                ui.label(
                    RichText::new("Sonando ahora")
                        .size(15.0)
                        .strong()
                        .color(SPOTIFY_GREEN),
                );
                ui.add_space(6.0);
                self.render_track_list(ui, &[curr], None, ctx);
                ui.add_space(16.0);
            }

            ui.label(
                RichText::new("A continuación")
                    .size(15.0)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(6.0);
            if self.queue.queue.is_empty() {
                ui.label(RichText::new("La cola está vacía.").color(pal.text_secondary));
            } else {
                let q = self.queue.queue.clone();
                self.render_track_list(ui, &q, None, ctx);
            }
        });
    }

    fn render_settings_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        ui.label(
            RichText::new("Ajustes")
                .size(26.0)
                .strong()
                .color(pal.text_primary),
        );
        ui.add_space(14.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut changed = false;
            let mut audio_changed = false;

            // 1. Apariencia
            egui::Frame::none()
                .fill(pal.bg_card)
                .stroke(pal.card_stroke)
                .rounding(Rounding::same(10.0))
                .inner_margin(Margin::same(16.0))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width().min(620.0));
                    ui.label(
                        RichText::new("Apariencia")
                            .size(16.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Tema:").color(pal.text_secondary));
                        if ui
                            .selectable_label(self.settings.theme == ThemeMode::Dark, "🌙 Modo Oscuro")
                            .clicked()
                        {
                            self.settings.theme = ThemeMode::Dark;
                            configure_theme(ctx, &self.settings);
                            changed = true;
                        }
                        if ui
                            .selectable_label(self.settings.theme == ThemeMode::Light, "☀ Modo Claro")
                            .clicked()
                        {
                            self.settings.theme = ThemeMode::Light;
                            configure_theme(ctx, &self.settings);
                            changed = true;
                        }
                        if ui
                            .selectable_label(
                                self.settings.theme == ThemeMode::LiquidGlass,
                                "✦ Liquid Glass",
                            )
                            .clicked()
                        {
                            self.settings.theme = ThemeMode::LiquidGlass;
                            configure_theme(ctx, &self.settings);
                            changed = true;
                        }
                    });
                    if self.settings.theme == ThemeMode::LiquidGlass {
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Opacidad del vidrio:").color(pal.text_secondary),
                            );
                            let mut pct = (self.settings.glass_opacity * 100.0).round();
                            if ui
                                .add(
                                    egui::Slider::new(&mut pct, 15.0..=90.0)
                                        .suffix("%")
                                        .max_decimals(0),
                                )
                                .changed()
                            {
                                self.settings.glass_opacity = (pct / 100.0).clamp(0.15, 0.90);
                                configure_theme(ctx, &self.settings);
                                changed = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Intensidad de color:").color(pal.text_secondary),
                            );
                            let mut pct = (self.settings.glass_tint * 100.0).round();
                            if ui
                                .add(
                                    egui::Slider::new(&mut pct, 0.0..=100.0)
                                        .suffix("%")
                                        .max_decimals(0),
                                )
                                .changed()
                            {
                                self.settings.glass_tint = (pct / 100.0).clamp(0.0, 1.0);
                                changed = true;
                            }
                        });
                    }
                });

            ui.add_space(12.0);

            // 1b. Ecualizador y Transición suave
            egui::Frame::none()
                .fill(pal.bg_card)
                .stroke(pal.card_stroke)
                .rounding(Rounding::same(10.0))
                .inner_margin(Margin::same(16.0))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width().min(620.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Ecualizador (5 bandas) y Transiciones")
                                .size(16.0)
                                .strong()
                                .color(pal.text_primary),
                        );
                        ui.add_space(12.0);
                        if ui
                            .checkbox(&mut self.settings.eq_enabled, "Activar EQ")
                            .changed()
                        {
                            self.dsp_config
                                .update_eq(self.settings.eq_enabled, self.settings.eq_bands_db);
                            changed = true;
                        }
                    });
                    ui.add_space(8.0);

                    // Presets
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Presets:").color(pal.text_secondary));
                        for (preset_name, bands) in EQ_PRESETS {
                            if ui.small_button(preset_name).clicked() {
                                self.settings.eq_bands_db = bands;
                                self.settings.eq_enabled = preset_name != "Plano";
                                self.dsp_config
                                    .update_eq(self.settings.eq_enabled, self.settings.eq_bands_db);
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(10.0);

                    // 5 EQ Sliders
                    let mut eq_moved = false;
                    for i in 0..5 {
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [62.0, 18.0],
                                egui::Label::new(
                                    RichText::new(EQ_BAND_LABELS[i])
                                        .size(12.5)
                                        .color(pal.text_secondary),
                                ),
                            );
                            let slider =
                                egui::Slider::new(&mut self.settings.eq_bands_db[i], -12.0..=12.0)
                                    .suffix(" dB")
                                    .step_by(0.5);
                            if ui.add_enabled(self.settings.eq_enabled, slider).changed() {
                                eq_moved = true;
                            }
                        });
                    }
                    if eq_moved {
                        self.dsp_config
                            .update_eq(self.settings.eq_enabled, self.settings.eq_bands_db);
                        changed = true;
                    }

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(8.0);

                    // Smooth Fade-in / Fade-out
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Transición suave (Fade-in / Fade-out):")
                                .color(pal.text_secondary),
                        );
                        let fade_slider =
                            egui::Slider::new(&mut self.settings.fade_secs, 0.0..=6.0)
                                .suffix(" s")
                                .step_by(0.5);
                        if ui.add(fade_slider).changed() {
                            self.dsp_config.update_fade(self.settings.fade_secs);
                            changed = true;
                        }
                    });

                    ui.add_space(6.0);

                    // Karaoke / Vocal reduction (Mid/Side DSP)
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(
                                &mut self.settings.karaoke_enabled,
                                "Modo Karaoke (reducir voz):",
                            )
                            .changed()
                        {
                            self.dsp_config.update_karaoke(
                                self.settings.karaoke_enabled,
                                self.settings.karaoke_strength,
                            );
                            changed = true;
                        }
                        let mut pct = (self.settings.karaoke_strength * 100.0).round();
                        if ui
                            .add_enabled(
                                self.settings.karaoke_enabled,
                                egui::Slider::new(&mut pct, 0.0..=100.0)
                                    .suffix("%")
                                    .max_decimals(0),
                            )
                            .changed()
                        {
                            self.settings.karaoke_strength = (pct / 100.0).clamp(0.0, 1.0);
                            self.dsp_config.update_karaoke(
                                self.settings.karaoke_enabled,
                                self.settings.karaoke_strength,
                            );
                            changed = true;
                        }
                    });
                });

            ui.add_space(12.0);

            // 2. Calidad de Audio (librespot)
            egui::Frame::none()
                .fill(pal.bg_card)
                .stroke(pal.card_stroke)
                .rounding(Rounding::same(10.0))
                .inner_margin(Margin::same(16.0))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width().min(620.0));
                    ui.label(
                        RichText::new("Audio nativo (SpotiRust)")
                            .size(16.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Calidad de streaming:").color(pal.text_secondary));
                        for q in [
                            AudioQuality::Low96,
                            AudioQuality::Normal160,
                            AudioQuality::High320,
                        ] {
                            if ui
                                .selectable_label(self.settings.audio_quality == q, q.label())
                                .clicked()
                            {
                                self.settings.audio_quality = q;
                                changed = true;
                                audio_changed = true;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    if ui
                        .checkbox(
                            &mut self.settings.normalisation,
                            "Normalización de volumen (mantiene un nivel parejo entre canciones)",
                        )
                        .changed()
                    {
                        changed = true;
                        audio_changed = true;
                    }
                    ui.add_space(4.0);
                    if ui
                        .checkbox(
                            &mut self.settings.autoplay,
                            "Auto-play (Radio): seguir reproduciendo música similar al terminar la cola",
                        )
                        .changed()
                    {
                        changed = true;
                        if let Some(lp) = &self.local_player {
                            lp.set_autoplay(self.settings.autoplay);
                        }
                    }
                    ui.add_space(8.0);
                    let restart_btn = egui::Button::new(
                        RichText::new("Reiniciar motor de audio para aplicar")
                            .strong()
                            .color(BG_BLACK),
                    )
                    .fill(SPOTIFY_GREEN)
                    .rounding(Rounding::same(14.0));
                    if ui.add(restart_btn).clicked() || audio_changed {
                        if audio_changed {
                            settings::save_settings(&self.settings);
                        }
                        self.restart_local_player(ctx);
                    }
                });

            ui.add_space(12.0);

            // 3. Controles y Atajos
            egui::Frame::none()
                .fill(pal.bg_card)
                .rounding(Rounding::same(10.0))
                .inner_margin(Margin::same(16.0))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width().min(620.0));
                    ui.label(
                        RichText::new("Controles y atajos")
                            .size(16.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    if ui
                        .checkbox(
                            &mut self.settings.keyboard_shortcuts,
                            "Atajos de teclado (Espacio: Play/Pausa, ←/→: ±5s, Ctrl+←/→: Anterior/Siguiente)",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.add_space(4.0);
                    if ui
                        .checkbox(
                            &mut self.settings.media_keys,
                            "Integración con teclas multimedia de Windows (SMTC) [requiere reiniciar]",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });

            ui.add_space(12.0);

            // 4. Ventana y Caché
            egui::Frame::none()
                .fill(pal.bg_card)
                .rounding(Rounding::same(10.0))
                .inner_margin(Margin::same(16.0))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width().min(620.0));
                    ui.label(
                        RichText::new("Sistema y caché")
                            .size(16.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    if ui
                        .checkbox(
                            &mut self.settings.minimize_to_tray,
                            "Minimizar a la bandeja del sistema (reloj de Windows) al cerrar la ventana",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.add_space(8.0);
                    let cache_mb = settings::audio_cache_size_mb();
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Caché de audio en disco: {cache_mb:.1} MB"))
                                .color(pal.text_secondary),
                        );
                        ui.add_space(10.0);
                        if ui.button("Limpiar caché").clicked() {
                            match settings::clear_audio_cache() {
                                Ok(()) => {
                                    self.set_status("Caché de audio limpiada.".to_string(), false);
                                }
                                Err(e) => self.set_status(e, true),
                            }
                        }
                    });
                });

            if changed {
                settings::save_settings(&self.settings);
            }
        });
    }

    fn render_lyrics_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        let Some(track) = self.playback.as_ref().and_then(|p| p.item.clone()) else {
            ui.vertical_centered(|ui| {
                ui.add_space(80.0);
                ui.label(
                    RichText::new("Reproduce una canción para ver su portada y letra.")
                        .size(18.0)
                        .color(pal.text_secondary),
                );
            });
            return;
        };

        let progress_ms = self
            .playback
            .as_ref()
            .and_then(|p| p.progress_ms)
            .unwrap_or(0);

        ui.columns(2, |cols| {
            // Left: Big Album Cover + Track info
            cols[0].vertical_centered(|ui| {
                ui.add_space(24.0);
                if let Some(cover) = track.cover_url().or_else(|| track.cover_url_small()) {
                    ui.add(
                        egui::Image::new(cover)
                            .fit_to_exact_size(Vec2::splat(300.0))
                            .rounding(Rounding::same(10.0)),
                    );
                }
                ui.add_space(18.0);
                ui.label(
                    RichText::new(&track.name)
                        .size(22.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(track.artist_names())
                        .size(15.0)
                        .color(pal.text_secondary),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(track.album_name())
                        .size(13.0)
                        .color(pal.text_secondary),
                );
            });

            // Right: Synced / Plain Lyrics
            cols[1].vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Letra")
                            .size(22.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    ui.add_space(14.0);
                    let k_on = self.settings.karaoke_enabled;
                    let k_btn = egui::Button::new(
                        RichText::new(if k_on { "🎤 Karaoke ON" } else { "🎤 Karaoke" })
                            .size(12.5)
                            .strong()
                            .color(if k_on { Color32::BLACK } else { pal.text_primary }),
                    )
                    .fill(if k_on { SPOTIFY_GREEN } else { pal.bg_card })
                    .stroke(pal.card_stroke)
                    .rounding(Rounding::same(14.0));
                    if ui
                        .add(k_btn)
                        .on_hover_text("Atenúa la voz principal en tiempo real (DSP Mid/Side)")
                        .clicked()
                    {
                        self.settings.karaoke_enabled = !self.settings.karaoke_enabled;
                        self.dsp_config.update_karaoke(
                            self.settings.karaoke_enabled,
                            self.settings.karaoke_strength,
                        );
                        settings::save_settings(&self.settings);
                    }
                    if self.settings.karaoke_enabled {
                        ui.add_space(6.0);
                        ui.spacing_mut().slider_width = 110.0;
                        let mut pct = (self.settings.karaoke_strength * 100.0).round();
                        if ui
                            .add(
                                egui::Slider::new(&mut pct, 0.0..=100.0)
                                    .suffix("%")
                                    .max_decimals(0)
                                    .trailing_fill(true),
                            )
                            .on_hover_text("Intensidad de reducción vocal")
                            .changed()
                        {
                            self.settings.karaoke_strength = (pct / 100.0).clamp(0.0, 1.0);
                            self.dsp_config.update_karaoke(
                                self.settings.karaoke_enabled,
                                self.settings.karaoke_strength,
                            );
                            settings::save_settings(&self.settings);
                        }
                    }
                });
                ui.add_space(10.0);

                if self.lyrics_loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Buscando letra...").color(pal.text_secondary));
                    });
                    return;
                }

                if let Some(err) = &self.lyrics_error {
                    ui.label(RichText::new(err).size(15.0).color(pal.text_secondary));
                    return;
                }

                let Some(lyrics_data) = self.lyrics.clone() else {
                    ui.label(RichText::new("Sin letra disponible.").color(pal.text_secondary));
                    return;
                };

                let active_idx = if lyrics_data.is_synced {
                    lyrics_data
                        .lines
                        .iter()
                        .enumerate()
                        .rev()
                        .find(|(_, l)| l.time_ms.map(|t| t <= progress_ms).unwrap_or(false))
                        .map(|(i, _)| i)
                } else {
                    None
                };

                egui::ScrollArea::vertical()
                    .id_salt(("lyrics_scroll", &track.uri))
                    .show(ui, |ui| {
                    ui.add_space(12.0);
                    for (idx, line) in lyrics_data.lines.iter().enumerate() {
                        let is_active = active_idx == Some(idx);
                        let is_past = active_idx.map(|a| idx < a).unwrap_or(false);

                        let active_green = match self.settings.theme {
                            ThemeMode::Dark => SPOTIFY_GREEN,
                            ThemeMode::Light => Color32::from_rgb(16, 138, 60),
                            ThemeMode::LiquidGlass => Color32::from_rgb(110, 255, 165),
                        };
                        let (text_col, font_size) = if is_active {
                            (active_green, 20.0)
                        } else if is_past {
                            (pal.text_secondary, 16.0)
                        } else {
                            (pal.text_primary, 16.5)
                        };

                        let display_text = if line.text.is_empty() { "♪" } else { &line.text };
                        let mut rich = RichText::new(display_text).size(font_size).color(text_col);
                        if is_active {
                            rich = rich.strong();
                        }

                        let resp = ui.add(
                            egui::Label::new(rich)
                                .wrap()
                                .sense(egui::Sense::click()),
                        );

                        if is_active {
                            resp.scroll_to_me(Some(egui::Align::Center));
                        }

                        if resp.clicked() {
                            if let Some(ms) = line.time_ms {
                                if self.use_local_player {
                                    if let Some(lp) = &self.local_player {
                                        lp.seek(ms);
                                    }
                                } else {
                                    self.send_player_cmd(ctx, move |c| async move { c.seek(ms).await });
                                }
                            }
                        }

                        ui.add_space(8.0);
                    }
                    ui.add_space(40.0);
                });
            });
        });
    }

    fn render_clickable_artists(
        &mut self,
        ui: &mut egui::Ui,
        artists: &[ArtistSimple],
        color: Color32,
        size: f32,
        ctx: &egui::Context,
    ) {
        if artists.is_empty() {
            ui.label(RichText::new("Artista desconocido").size(size).color(color));
            return;
        }
        let prev_spacing = ui.spacing().item_spacing.x;
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, artist) in artists.iter().enumerate() {
            if i > 0 {
                ui.label(RichText::new(", ").size(size).color(color));
            }
            if let Some(id) = &artist.id {
                let resp = ui.add(
                    egui::Label::new(RichText::new(&artist.name).size(size).color(color))
                        .sense(egui::Sense::click()),
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.on_hover_text("Ver perfil del artista").clicked() {
                    self.open_artist(id.clone(), ctx);
                }
            } else {
                ui.label(RichText::new(&artist.name).size(size).color(color));
            }
        }
        ui.spacing_mut().item_spacing.x = prev_spacing;
    }

    fn render_clickable_album(
        &mut self,
        ui: &mut egui::Ui,
        album: Option<&AlbumSimple>,
        color: Color32,
        size: f32,
        ctx: &egui::Context,
    ) {
        let Some(alb) = album else {
            ui.label(RichText::new("Álbum desconocido").size(size).color(color));
            return;
        };
        if alb.id.is_some() {
            let resp = ui.add(
                egui::Label::new(RichText::new(&alb.name).size(size).color(color))
                    .sense(egui::Sense::click()),
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.on_hover_text("Ver álbum").clicked() {
                self.fetch_album_tracks(alb.clone(), false, true, ctx);
            }
        } else {
            ui.label(RichText::new(&alb.name).size(size).color(color));
        }
    }

    fn render_track_list(
        &mut self,
        ui: &mut egui::Ui,
        tracks: &[Track],
        context_uri: Option<&str>,
        ctx: &egui::Context,
    ) {
        let pal = self.palette();
        let current_uri = self
            .playback
            .as_ref()
            .and_then(|p| p.item.as_ref())
            .map(|t| t.uri.clone())
            .unwrap_or_default();

        let total_row_width = ui.available_width().max(360.0);
        let inner_row_width = (total_row_width - 20.0).max(320.0);
        let right_col_width = 185.0_f32;

        for (idx, track) in tracks.iter().enumerate() {
            let is_current = track.uri == current_uri;
            let row_bg = if is_current { pal.bg_hover } else { pal.bg_card };

            let frame_resp = egui::Frame::none()
                .fill(row_bg)
                .stroke(pal.card_stroke)
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::symmetric(10.0, 6.0))
                .show(ui, |ui| {
                    ui.set_width(inner_row_width);
                    ui.set_max_width(inner_row_width);
                    ui.horizontal(|ui| {
                        let has_cover = track.cover_url_small().is_some();
                        let left_fixed = if has_cover { 96.0 } else { 50.0 };
                        let text_max_w = (inner_row_width - left_fixed - right_col_width).max(110.0);

                        let grip_resp = ui
                            .add_sized(
                                [14.0, 38.0],
                                egui::Label::new(
                                    RichText::new("⋮⋮")
                                        .size(12.0)
                                        .color(pal.text_secondary),
                                )
                                .sense(egui::Sense::drag()),
                            )
                            .on_hover_cursor(egui::CursorIcon::Grab)
                            .on_hover_text("Arrastra a una playlist para añadir");
                        if grip_resp.drag_started() {
                            self.dragging_track = Some(track.clone());
                        }

                        let idx_resp = ui.add_sized(
                            [24.0, 38.0],
                            egui::Label::new(
                                RichText::new(format!("{:>2}", idx + 1))
                                    .size(12.0)
                                    .color(if is_current {
                                        SPOTIFY_GREEN
                                    } else {
                                        pal.text_secondary
                                    }),
                            )
                            .sense(egui::Sense::drag()),
                        );
                        if idx_resp.drag_started() {
                            self.dragging_track = Some(track.clone());
                        }

                        if let Some(cover) = track.cover_url_small() {
                            let (cover_rect, img_resp) = ui.allocate_exact_size(
                                Vec2::splat(38.0),
                                egui::Sense::click(),
                            );
                            if ui.is_rect_visible(cover_rect) {
                                ui.put(
                                    cover_rect,
                                    egui::Image::new(cover)
                                        .fit_to_exact_size(Vec2::splat(38.0))
                                        .rounding(Rounding::same(4.0)),
                                );
                            }
                            if let Some(alb) = &track.album {
                                if alb.id.is_some() {
                                    if img_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if img_resp.on_hover_text("Ver álbum").clicked() {
                                        self.fetch_album_tracks(alb.clone(), false, true, ctx);
                                    }
                                }
                            }
                            ui.add_space(6.0);
                        }

                        // Clip title + artists + album strictly to text_max_w so long names never push action buttons off-screen
                        ui.allocate_ui_with_layout(
                            Vec2::new(text_max_w, 38.0),
                            egui::Layout::top_down(egui::Align::LEFT),
                            |ui| {
                                let clip = ui.clip_rect().intersect(ui.max_rect());
                                ui.set_clip_rect(clip);
                                ui.set_max_width(text_max_w);
                                let title_col =
                                    if is_current { SPOTIFY_GREEN } else { pal.text_primary };
                                let title_resp = ui.add(
                                    egui::Label::new(
                                        RichText::new(&track.name)
                                            .size(14.0)
                                            .strong()
                                            .color(title_col),
                                    )
                                    .truncate()
                                    .sense(egui::Sense::drag()),
                                );
                                if title_resp.drag_started() {
                                    self.dragging_track = Some(track.clone());
                                }
                                ui.horizontal(|ui| {
                                    self.render_clickable_artists(
                                        ui,
                                        &track.artists,
                                        pal.text_secondary,
                                        12.0,
                                        ctx,
                                    );
                                    ui.label(
                                        RichText::new("•").size(12.0).color(pal.text_secondary),
                                    );
                                    self.render_clickable_album(
                                        ui,
                                        track.album.as_ref(),
                                        pal.text_secondary,
                                        12.0,
                                        ctx,
                                    );
                                });
                            },
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("▶").on_hover_text("Reproducir").clicked() {
                                self.play_tracks_smart(tracks, idx, context_uri, ctx);
                            }

                            ui.menu_button("⋯", |ui| {
                                if ui.button("Añadir a la cola").clicked() {
                                    self.add_track_to_queue_smart(track, ctx);
                                    ui.close_menu();
                                }
                                if let Some(url) = track_share_url(track) {
                                    if ui.button("Compartir (copiar enlace)").clicked() {
                                        ctx.copy_text(url.clone());
                                        self.set_status(format!("Enlace copiado: {url}"), false);
                                        ui.close_menu();
                                    }
                                }
                                if ui.button("Ir a Radio de la canción").clicked() {
                                    let art_id = track.artists.first().and_then(|a| a.id.clone());
                                    let art_name = track
                                        .artists
                                        .first()
                                        .map(|a| a.name.clone())
                                        .unwrap_or_else(|| track.name.clone());
                                    self.start_radio_for_seed(
                                        art_id,
                                        art_name,
                                        Some(track.uri.clone()),
                                        true,
                                        ctx,
                                    );
                                    ui.close_menu();
                                }
                                ui.menu_button("Añadir a playlist", |ui| {
                                    let pls = self.playlists.clone();
                                    for pl in pls {
                                        if ui.button(&pl.name).clicked() {
                                            self.add_to_playlist_named(
                                                pl.id,
                                                pl.name,
                                                track.clone(),
                                                ctx,
                                            );
                                            ui.close_menu();
                                        }
                                    }
                                });
                                if let View::Playlist(pl_id) = self.current_view.clone() {
                                    if ui.button("Quitar de esta playlist").clicked() {
                                        self.remove_from_playlist(pl_id, track.uri.clone(), ctx);
                                        ui.close_menu();
                                    }
                                }
                            });

                            if ui
                                .small_button("+")
                                .on_hover_text("Añadir a la cola")
                                .clicked()
                            {
                                self.add_track_to_queue_smart(track, ctx);
                            }

                            let liked = track
                                .id
                                .as_ref()
                                .map(|id| self.saved_ids.contains(id))
                                .unwrap_or(false);
                            let heart = if liked { "♥" } else { "♡" };
                            let heart_col = if liked { SPOTIFY_GREEN } else { pal.text_secondary };
                            if ui
                                .add(egui::Button::new(
                                    RichText::new(heart).color(heart_col).size(14.0),
                                ))
                                .clicked()
                            {
                                self.toggle_like(track, ctx);
                            }

                            ui.label(
                                RichText::new(format_duration(track.duration_ms))
                                    .size(12.0)
                                    .color(pal.text_secondary),
                            );
                        });
                    });
                });
            // Restrict drag hit-box to the left/middle area, strictly excluding the right-side action buttons
            let mut drag_rect = frame_resp.response.rect;
            drag_rect.max.x = (drag_rect.max.x - right_col_width - 14.0).max(drag_rect.min.x);
            let row_drag = ui.interact(
                drag_rect,
                ui.make_persistent_id(("track_row_drag", idx, &track.uri)),
                egui::Sense::drag(),
            );
            if row_drag.drag_started() {
                self.dragging_track = Some(track.clone());
            }
            ui.add_space(4.0);
        }
    }

    fn render_player_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        let pb = self.playback.clone();
        let current_track = pb.as_ref().and_then(|p| p.item.clone());
        let is_playing = pb.as_ref().map(|p| p.is_playing).unwrap_or(false);
        let shuffle = pb.as_ref().map(|p| p.shuffle_state).unwrap_or(false);
        let repeat = pb
            .as_ref()
            .map(|p| p.repeat_state.clone())
            .unwrap_or_else(|| "off".to_string());

        // Ensure slider rail is clearly visible on both Dark and Light player bar
        ui.style_mut().visuals.widgets.inactive.bg_fill = pal.slider_rail;
        ui.style_mut().visuals.widgets.hovered.bg_fill = pal.bg_hover;
        ui.style_mut().visuals.selection.bg_fill = SPOTIFY_GREEN;

        let bar_rect = ui.available_rect_before_wrap();
        let total_w = bar_rect.width();
        let side_w = (total_w * 0.26).clamp(230.0, 300.0);
        let center_w = (total_w - side_w * 2.0 - 24.0).max(240.0);
        let center_x = bar_rect.center().x;

        let left_rect = egui::Rect::from_min_size(
            egui::pos2(bar_rect.left(), bar_rect.top()),
            Vec2::new(side_w, bar_rect.height()),
        );
        let center_rect = egui::Rect::from_min_size(
            egui::pos2(center_x - center_w * 0.5, bar_rect.top()),
            Vec2::new(center_w, bar_rect.height()),
        );
        let right_rect = egui::Rect::from_min_size(
            egui::pos2(bar_rect.right() - side_w, bar_rect.top()),
            Vec2::new(side_w, bar_rect.height()),
        );

        // Left: Track info (clicking cover opens Lyrics)
        ui.allocate_ui_at_rect(left_rect, |ui| {
            ui.set_clip_rect(left_rect);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(track) = &current_track {
                    if let Some(cover) = track.cover_url_small() {
                        let img_resp = ui
                            .add(
                                egui::Image::new(cover)
                                    .fit_to_exact_size(Vec2::splat(54.0))
                                    .rounding(Rounding::same(4.0))
                                    .sense(egui::Sense::click_and_drag()),
                            )
                            .on_hover_text("Clic: ver letra • Arrastrar: añadir a playlist");
                        if img_resp.drag_started() {
                            self.dragging_track = Some(track.clone());
                        } else if img_resp.clicked() {
                            self.ensure_lyrics_for_current(ctx);
                            self.current_view = View::Lyrics;
                        }
                        ui.add_space(4.0);
                    }
                    let text_w = (side_w - 110.0).max(70.0);
                    let (text_rect, _) =
                        ui.allocate_exact_size(Vec2::new(text_w, 44.0), egui::Sense::hover());
                    ui.allocate_new_ui(
                        egui::UiBuilder::new()
                            .max_rect(text_rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            ui.set_clip_rect(ui.clip_rect().intersect(text_rect));
                            ui.set_max_width(text_w);
                            let title_resp = ui.add(
                                egui::Label::new(
                                    RichText::new(&track.name).strong().color(pal.text_primary),
                                )
                                .truncate()
                                .sense(egui::Sense::click_and_drag()),
                            );
                            if title_resp.drag_started() {
                                self.dragging_track = Some(track.clone());
                            } else if let Some(alb) = &track.album {
                                if alb.id.is_some() {
                                    if title_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if title_resp
                                        .on_hover_text(format!("Ir al álbum: {}", alb.name))
                                        .clicked()
                                    {
                                        self.fetch_album_tracks(alb.clone(), false, true, ctx);
                                    }
                                }
                            }
                            ui.horizontal(|ui| {
                                self.render_clickable_artists(
                                    ui,
                                    &track.artists,
                                    pal.text_secondary,
                                    12.0,
                                    ctx,
                                );
                            });
                        },
                    );
                    let liked = track
                        .id
                        .as_ref()
                        .map(|id| self.saved_ids.contains(id))
                        .unwrap_or(false);
                    let heart_col = if liked { SPOTIFY_GREEN } else { pal.text_secondary };
                    let heart_btn = egui::Button::new(
                        RichText::new(if liked { "♥" } else { "♡" })
                            .size(16.0)
                            .color(heart_col),
                    )
                    .frame(false)
                    .min_size(Vec2::splat(24.0));
                    if ui.add(heart_btn).on_hover_text("Me gusta").clicked() {
                        self.toggle_like(track, ctx);
                    }
                } else {
                    ui.label(RichText::new("Nada reproduciéndose").color(pal.text_secondary));
                }
            });
        });

        // Center: Fixed-position Controls + Full-width Seekbar
        ui.allocate_ui_at_rect(center_rect, |ui| {
            ui.vertical_centered(|ui| {
                let row_width = 4.0 * 30.0 + 36.0 + 4.0 * 8.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(row_width, 36.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        let shf_col = if shuffle { SPOTIFY_GREEN } else { pal.text_secondary };
                        let shf_btn = egui::Button::new(
                            RichText::new("⇄").size(16.0).color(shf_col),
                        )
                        .fill(pal.bg_hover)
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::splat(30.0));
                        if ui.add(shf_btn).on_hover_text("Aleatorio").clicked() {
                            if self.use_local_player {
                                if let Some(lp) = &self.local_player {
                                    lp.set_shuffle(!shuffle);
                                }
                            } else {
                                self.send_player_cmd(ctx, move |c| async move {
                                    c.set_shuffle(!shuffle).await
                                });
                            }
                        }

                        let prev_btn = egui::Button::new(
                            RichText::new("⏮").size(15.0).color(pal.text_primary),
                        )
                        .fill(pal.bg_hover)
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::splat(30.0));
                        if ui.add(prev_btn).on_hover_text("Anterior").clicked() {
                            if self.use_local_player {
                                if let Some(lp) = &self.local_player {
                                    if let Err(e) = lp.prev() {
                                        self.set_status(e, true);
                                    }
                                }
                            } else {
                                self.send_player_cmd(ctx, |c| async move { c.prev_track().await });
                            }
                        }

                        let play_label = if is_playing { "⏸" } else { "▶" };
                        let (play_fill, play_fg, play_stroke) = match self.settings.theme {
                            ThemeMode::LiquidGlass => (
                                pal.bg_hover,
                                pal.text_primary,
                                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 55)),
                            ),
                            ThemeMode::Dark => (pal.text_primary, Color32::from_rgb(18, 18, 18), Stroke::NONE),
                            ThemeMode::Light => (pal.text_primary, Color32::WHITE, Stroke::NONE),
                        };
                        let play_btn = egui::Button::new(
                            RichText::new(play_label)
                                .size(17.0)
                                .strong()
                                .color(play_fg),
                        )
                        .fill(play_fill)
                        .stroke(play_stroke)
                        .rounding(Rounding::same(18.0))
                        .min_size(Vec2::splat(36.0));
                        if ui.add(play_btn).clicked() {
                            if self.use_local_player {
                                if is_playing {
                                    if let Some(lp) = &self.local_player {
                                        lp.pause();
                                    }
                                } else if self.ensure_local_player_alive(true, ctx) {
                                    if let Some(lp) = &self.local_player {
                                        lp.resume();
                                    }
                                }
                            } else {
                                self.send_player_cmd(ctx, move |c| async move {
                                    if is_playing {
                                        c.pause().await
                                    } else {
                                        c.resume().await
                                    }
                                });
                            }
                        }

                        let next_btn = egui::Button::new(
                            RichText::new("⏭").size(15.0).color(pal.text_primary),
                        )
                        .fill(pal.bg_hover)
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::splat(30.0));
                        if ui.add(next_btn).on_hover_text("Siguiente").clicked() {
                            if self.use_local_player {
                                if let Some(lp) = &self.local_player {
                                    if let Err(e) = lp.next() {
                                        self.set_status(e, true);
                                    }
                                }
                            } else {
                                self.send_player_cmd(ctx, |c| async move { c.next_track().await });
                            }
                        }

                        let rpt_col = if repeat != "off" {
                            SPOTIFY_GREEN
                        } else {
                            pal.text_secondary
                        };
                        let rpt_label = if repeat == "track" { "🔂" } else { "🔁" };
                        let rpt_btn = egui::Button::new(
                            RichText::new(rpt_label).size(15.0).color(rpt_col),
                        )
                        .fill(pal.bg_hover)
                        .rounding(Rounding::same(6.0))
                        .min_size(Vec2::splat(30.0));
                        if ui
                            .add(rpt_btn)
                            .on_hover_text(format!("Repetir: {repeat}"))
                            .clicked()
                        {
                            let next_state = match repeat.as_str() {
                                "off" => "context",
                                "context" => "track",
                                _ => "off",
                            };
                            if self.use_local_player {
                                if let Some(lp) = &self.local_player {
                                    lp.set_repeat(next_state);
                                }
                            } else {
                                self.send_player_cmd(ctx, move |c| async move {
                                    c.set_repeat(next_state).await
                                });
                            }
                        }
                    },
                );

                ui.add_space(4.0);

                let dur_ms = current_track.as_ref().map(|t| t.duration_ms).unwrap_or(1).max(1);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format_duration(self.seek_slider as u64))
                            .size(11.0)
                            .color(pal.text_secondary),
                    );
                    ui.spacing_mut().slider_width = (center_w - 86.0).max(150.0);
                    let slider = egui::Slider::new(&mut self.seek_slider, 0.0..=(dur_ms as f32))
                        .show_value(false)
                        .trailing_fill(true);
                    let resp = ui.add(slider);
                    self.is_dragging_seek = resp.dragged();
                    if resp.drag_stopped() {
                        let target_ms = self.seek_slider as u64;
                        if self.use_local_player {
                            if let Some(lp) = &self.local_player {
                                lp.seek(target_ms);
                            }
                        } else {
                            self.send_player_cmd(ctx, move |c| async move { c.seek(target_ms).await });
                        }
                    }
                    ui.label(
                        RichText::new(format_duration(dur_ms))
                            .size(11.0)
                            .color(pal.text_secondary),
                    );
                });
            });
        });

        // Right: Lyrics button, Devices & Volume
        ui.allocate_ui_at_rect(right_rect, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let vol_slider = egui::Slider::new(&mut self.volume_slider, 0.0..=100.0)
                        .show_value(false)
                        .trailing_fill(true);
                    let resp = ui.add_sized([88.0, 16.0], vol_slider);
                    self.is_dragging_volume = resp.dragged();
                    if self.use_local_player && resp.dragged() {
                        if let Some(lp) = &self.local_player {
                            lp.set_volume(self.volume_slider as u32);
                        }
                    }
                    if resp.drag_stopped() {
                        let v = self.volume_slider as u32;
                        if self.use_local_player {
                            if let Some(lp) = &self.local_player {
                                lp.set_volume(v);
                            }
                        } else {
                            self.send_player_cmd(ctx, move |c| async move { c.set_volume(v).await });
                        }
                    }
                    ui.label(RichText::new("🔊").size(14.0).color(pal.text_secondary));

                    let refresh_btn = egui::Button::new(
                        RichText::new("↻").size(14.0).color(pal.text_primary),
                    )
                    .fill(pal.bg_hover)
                    .rounding(Rounding::same(6.0))
                    .min_size(Vec2::splat(26.0));
                    if ui
                        .add(refresh_btn)
                        .on_hover_text("Actualizar dispositivos")
                        .clicked()
                    {
                        self.refresh_devices(ctx);
                    }

                    let selected_name = if self.use_local_player {
                        if self.local_player.is_some() {
                            "SpotiRust (Este PC)".to_string()
                        } else if self.local_player_connecting {
                            "Conectando audio...".to_string()
                        } else {
                            "Este PC (Offline)".to_string()
                        }
                    } else {
                        self.devices
                            .iter()
                            .find(|d| d.id.as_deref() == self.selected_device_id.as_deref())
                            .map(|d| d.name.clone())
                            .unwrap_or_else(|| "Dispositivos".to_string())
                    };

                    egui::ComboBox::from_id_salt("device_selector")
                        .selected_text(selected_name)
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(self.use_local_player, "SpotiRust (Este PC)")
                                .clicked()
                            {
                                self.use_local_player = true;
                                if self.local_player.is_none() {
                                    self.connect_local_player(ctx);
                                }
                            }
                            ui.separator();
                            for dev in self.devices.clone() {
                                if let Some(id) = dev.id.clone() {
                                    let is_sel = !self.use_local_player
                                        && self.selected_device_id.as_deref() == Some(id.as_str());
                                    let mut label = dev.name.clone();
                                    if dev.is_restricted == Some(true) {
                                        label.push_str(" [Restringido]");
                                    } else if dev.is_active {
                                        label.push_str(" [Activo]");
                                    }
                                    if ui.selectable_label(is_sel, label).clicked() {
                                        self.use_local_player = false;
                                        self.selected_device_id = Some(id.clone());
                                        self.send_player_cmd(ctx, move |c| async move {
                                            c.transfer_playback(&id).await
                                        });
                                    }
                                }
                            }
                        });

                    let is_lyrics = self.current_view == View::Lyrics;
                    let lyr_col = if is_lyrics { SPOTIFY_GREEN } else { pal.text_secondary };
                    let lyr_btn = egui::Button::new(
                        RichText::new("♪").size(15.0).color(lyr_col),
                    )
                    .fill(pal.bg_hover)
                    .rounding(Rounding::same(6.0))
                    .min_size(Vec2::splat(26.0));
                    if ui.add(lyr_btn).on_hover_text("Letras y portada").clicked() {
                        if is_lyrics {
                            self.current_view = View::Home;
                        } else {
                            self.ensure_lyrics_for_current(ctx);
                            self.current_view = View::Lyrics;
                        }
                    }

                    if let Some(track) = &current_track {
                        ui.scope(|ui| {
                            let v = ui.visuals_mut();
                            v.widgets.inactive.weak_bg_fill = pal.bg_hover;
                            v.widgets.inactive.bg_fill = pal.bg_hover;
                            v.widgets.hovered.weak_bg_fill = pal.bg_hover;
                            v.widgets.open.weak_bg_fill = pal.bg_hover;
                            ui.menu_button(
                                RichText::new("⋯").size(15.0).color(pal.text_primary),
                                |ui| {
                                    ui.menu_button("Añadir a playlist", |ui| {
                                        let pls = self.playlists.clone();
                                        if pls.is_empty() {
                                            ui.label("Sin playlists");
                                        } else {
                                            for pl in pls {
                                                if ui.button(&pl.name).clicked() {
                                                    self.add_to_playlist_named(
                                                        pl.id,
                                                        pl.name,
                                                        track.clone(),
                                                        ctx,
                                                    );
                                                    ui.close_menu();
                                                }
                                            }
                                        }
                                    });
                                    if let Some(url) = track_share_url(track) {
                                        if ui.button("Compartir (copiar enlace)").clicked() {
                                            ctx.copy_text(url.clone());
                                            self.set_status(
                                                format!("Enlace copiado: {url}"),
                                                false,
                                            );
                                            ui.close_menu();
                                        }
                                    }
                                    ui.separator();
                                    if ui.button("Añadir a la cola").clicked() {
                                        self.add_track_to_queue_smart(track, ctx);
                                        ui.close_menu();
                                    }
                                    if ui.button("Ir a Radio de la canción").clicked() {
                                        let art_id =
                                            track.artists.first().and_then(|a| a.id.clone());
                                        let art_name = track
                                            .artists
                                            .first()
                                            .map(|a| a.name.clone())
                                            .unwrap_or_else(|| track.name.clone());
                                        self.start_radio_for_seed(
                                            art_id,
                                            art_name,
                                            Some(track.uri.clone()),
                                            true,
                                            ctx,
                                        );
                                        ui.close_menu();
                                    }
                                    if let Some(alb) = &track.album {
                                        if alb.id.is_some() && ui.button("Ir al álbum").clicked() {
                                            self.fetch_album_tracks(alb.clone(), false, true, ctx);
                                            ui.close_menu();
                                        }
                                    }
                                    if let Some(first_art) = track.artists.first() {
                                        if let Some(art_id) = &first_art.id {
                                            if ui.button("Ir al artista").clicked() {
                                                self.open_artist(art_id.clone(), ctx);
                                                ui.close_menu();
                                            }
                                        }
                                    }
                                },
                            );
                        });
                    }
            });
        });
    }

    fn send_player_cmd<F, Fut>(&self, ctx: &egui::Context, f: F)
    where
        F: FnOnce(SpotifyClient) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(), String>> + Send,
    {
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match f(client.clone()).await {
                Ok(()) => {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    if let Ok(pb) = client.get_playback_state().await {
                        let _ = tx.send(AppMessage::PlaybackUpdated(pb));
                    }
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
            ctx.request_repaint();
        });
    }

}

fn configure_theme(ctx: &egui::Context, settings: &AppSettings) {
    let mut fonts = egui::FontDefinitions::default();

    #[cfg(target_os = "windows")]
    let symbol_candidates = [r"C:\Windows\Fonts\seguisym.ttf"];
    #[cfg(target_os = "macos")]
    let symbol_candidates = [
        "/System/Library/Fonts/Apple Symbols.ttf",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    ];
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let symbol_candidates: [&str; 0] = [];

    for (idx, path) in symbol_candidates.iter().enumerate() {
        if let Ok(symbol_bytes) = std::fs::read(path) {
            let name = format!("sys_symbol_{idx}");
            fonts.font_data.insert(
                name.clone(),
                egui::FontData::from_owned(symbol_bytes),
            );
            if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                family.push(name);
            }
        }
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(match settings.theme {
        ThemeMode::Light => egui::ThemePreference::Light,
        ThemeMode::Dark | ThemeMode::LiquidGlass => egui::ThemePreference::Dark,
    });
    let pal = Palette::from_settings(settings);
    let mut visuals = match settings.theme {
        ThemeMode::Dark => egui::Visuals::dark(),
        ThemeMode::Light => {
            let mut v = egui::Visuals::light();
            v.extreme_bg_color = Color32::from_rgb(236, 238, 242);
            v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(200, 205, 214));
            v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(160, 168, 180));
            v
        }
        ThemeMode::LiquidGlass => {
            let mut v = egui::Visuals::dark();
            v.extreme_bg_color = Color32::from_rgba_unmultiplied(8, 10, 16, 175);
            v.widgets.inactive.weak_bg_fill = pal.bg_hover;
            v.widgets.hovered.weak_bg_fill = Color32::from_rgba_unmultiplied(44, 52, 70, 235);
            v.widgets.open.weak_bg_fill = pal.bg_hover;
            v.widgets.open.bg_fill = pal.bg_hover;
            v.widgets.inactive.bg_stroke = Stroke::NONE;
            v.widgets.hovered.bg_stroke =
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 65));
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
            v.widgets.inactive.fg_stroke =
                Stroke::new(1.0_f32, Color32::from_rgb(232, 237, 246));
            v.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
            v.widgets.active.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
            v.widgets.open.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
            v.window_rounding = Rounding::same(12.0);
            v
        }
    };
    visuals.window_fill = pal.bg_main;
    visuals.panel_fill = pal.bg_main;
    visuals.widgets.inactive.bg_fill = pal.bg_card;
    visuals.widgets.hovered.bg_fill = pal.bg_hover;
    visuals.widgets.active.bg_fill = SPOTIFY_GREEN;
    visuals.selection.bg_fill = SPOTIFY_GREEN;
    ctx.set_visuals(visuals);
}

fn extract_dominant_colors(bytes: &[u8]) -> Option<[Color32; 3]> {
    let img = image::load_from_memory(bytes).ok()?;
    let small = img.resize_exact(24, 24, image::imageops::FilterType::Triangle).to_rgb8();

    let mut sums = [(0u64, 0u64, 0u64, 0u64); 3];
    for (x, y, px) in small.enumerate_pixels() {
        let [r, g, b] = px.0;
        let max_c = r.max(g).max(b) as i32;
        let min_c = r.min(g).min(b) as i32;
        let sat = max_c - min_c;
        // Weight vibrant pixels more heavily
        let weight = (1 + sat / 10) as u64;
        let bucket = if y < 12 && x < 12 {
            0
        } else if y < 12 {
            1
        } else {
            2
        };
        sums[bucket].0 += r as u64 * weight;
        sums[bucket].1 += g as u64 * weight;
        sums[bucket].2 += b as u64 * weight;
        sums[bucket].3 += weight;
    }

    let mut out = [Color32::from_rgb(20, 45, 70); 3];
    for i in 0..3 {
        let (sr, sg, sb, sw) = sums[i];
        if sw > 0 {
            // Keep ambient colors rich and moody (never blinding white or pitch black)
            let r = ((sr / sw) as f32 * 0.58).clamp(16.0, 148.0) as u8;
            let g = ((sg / sw) as f32 * 0.58).clamp(16.0, 148.0) as u8;
            let b = ((sb / sw) as f32 * 0.58).clamp(22.0, 158.0) as u8;
            out[i] = Color32::from_rgb(r, g, b);
        }
    }
    Some(out)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let step = |x: u8, y: u8| -> u8 {
        let xf = x as f32;
        let yf = y as f32;
        let diff = yf - xf;
        if diff.abs() < 1.0 {
            y
        } else {
            (xf + diff * t).round().clamp(0.0, 255.0) as u8
        }
    };
    Color32::from_rgb(step(a.r(), b.r()), step(a.g(), b.g()), step(a.b(), b.b()))
}

fn paint_ambient_gradient(
    painter: &egui::Painter,
    rect: egui::Rect,
    colors: [Color32; 3],
    is_light: bool,
    tint: f32,
) {
    let tint = tint.clamp(0.0, 1.0);
    let dark_base = Color32::from_rgb(10, 13, 20);
    let tune = |c: Color32| -> Color32 {
        if is_light {
            // Soft pastel glass tint on white background
            Color32::from_rgb(
                (215 + (c.r() as u16 / 5)).min(250) as u8,
                (215 + (c.g() as u16 / 5)).min(250) as u8,
                (220 + (c.b() as u16 / 5)).min(252) as u8,
            )
        } else {
            lerp_color(dark_base, c, tint)
        }
    };

    let c_tl = tune(colors[0]);
    let c_tr = tune(colors[1]);
    let c_br = tune(colors[2]);
    let c_bl = if is_light {
        Color32::from_rgb(245, 247, 252)
    } else {
        let corner = Color32::from_rgb(
            (colors[0].r() / 2).max(12),
            (colors[2].g() / 2).max(14),
            (colors[1].b() / 2).max(20),
        );
        lerp_color(dark_base, corner, tint)
    };

    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), c_tl);
    mesh.colored_vertex(rect.right_top(), c_tr);
    mesh.colored_vertex(rect.right_bottom(), c_br);
    mesh.colored_vertex(rect.left_bottom(), c_bl);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

fn track_dedup_key(t: &Track) -> (String, String) {
    let title = t.name.trim().to_lowercase();
    let artist = t
        .artists
        .first()
        .map(|a| a.name.trim().to_lowercase())
        .unwrap_or_default();
    (title, artist)
}

fn track_share_url(track: &Track) -> Option<String> {
    if let Some(id) = &track.id {
        if !id.is_empty() {
            return Some(format!("https://open.spotify.com/track/{id}"));
        }
    }
    track
        .uri
        .strip_prefix("spotify:track:")
        .filter(|id| !id.is_empty())
        .map(|id| format!("https://open.spotify.com/track/{id}"))
}
