use crate::api::SpotifyClient;
use crate::auth::{self, DEFAULT_CLIENT_ID, REDIRECT_URI};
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
}

impl Palette {
    fn from_theme(mode: ThemeMode) -> Self {
        match mode {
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
            },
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
    nav_back: Vec<View>,
    nav_forward: Vec<View>,
    liked_filter: String,
    playlist_filter: String,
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
    autoplay_tx: mpsc::UnboundedSender<Track>,
    autoplay_rx: mpsc::UnboundedReceiver<Track>,
}

impl SpotiRustApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: Arc<Runtime>,
        instance_listener: Option<std::net::TcpListener>,
    ) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let loaded_settings = settings::load_settings();
        configure_theme(&cc.egui_ctx, loaded_settings.theme);
        let os = OsIntegration::init(cc, loaded_settings.media_keys, instance_listener);

        let (tx, rx) = mpsc::unbounded_channel();
        let (autoplay_tx, autoplay_rx) = mpsc::unbounded_channel();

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
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            liked_filter: String::new(),
            playlist_filter: String::new(),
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
            autoplay_tx,
            autoplay_rx,
        };

        if let Some(tokens) = auth::load_tokens() {
            app.client_id_input = tokens.client_id.clone();
            if !tokens.has_streaming {
                app.set_status(
                    "Autoriza el permiso de streaming una vez para reproducir audio directamente sin abrir Spotify.".to_string(),
                    false,
                );
            } else {
                let client = SpotifyClient::new(tokens);
                app.client = Some(client);
                app.fetch_initial_data(&cc.egui_ctx);
                app.connect_local_player(&cc.egui_ctx);
            }
        }

        app
    }

    fn palette(&self) -> Palette {
        Palette::from_theme(self.settings.theme)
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
        let autoplay_tx = self.autoplay_tx.clone();

        self.rt.spawn(async move {
            let res = LocalPlayer::connect(handle, quality, norm, autoplay, autoplay_tx).await;
            let _ = tx.send(AppMessage::LocalPlayerReady(res));
            ctx.request_repaint();
        });
    }


    fn restart_local_player(&mut self, ctx: &egui::Context) {
        self.local_player = None;
        self.local_player_connecting = false;
        self.connect_local_player(ctx);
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

    fn fetch_initial_data(&self, ctx: &egui::Context) {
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
            for page_idx in 0..4 {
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
            if !all_saved.is_empty() {
                let _ = tx.send(AppMessage::SavedTracksLoaded {
                    tracks: all_saved,
                    total: total_saved,
                    append: false,
                });
                ctx.request_repaint();
            }

            // Continue loading all remaining liked songs in the background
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
                        for _ in 0..4 {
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


    fn add_to_playlist(&self, playlist_id: String, track_uri: String, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            match client.add_tracks_to_playlist(&playlist_id, vec![track_uri]).await {
                Ok(()) => {
                    let _ = tx.send(AppMessage::ActionOk(Some(
                        "Canción añadida a la playlist".to_string(),
                    )));
                }
                Err(e) => {
                    let _ = tx.send(AppMessage::Error(e));
                }
            }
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
            if let Some(lp) = &self.local_player {
                self.playing_from_liked = self.current_view == View::LikedSongs;
                if let Err(e) = lp.play_tracks(tracks.to_vec(), start_idx) {
                    self.set_status(e, true);
                }
                return;
            } else if self.local_player_connecting {
                self.set_status("Conectando motor de audio local, intenta en un segundo...".to_string(), false);
                return;
            }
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
                            self.local_player = Some(lp);
                            self.use_local_player = true;
                            self.set_status(
                                "Audio nativo activado: reproduce directo en este PC sin abrir Spotify.".to_string(),
                                false,
                            );
                        }
                        Err(e) => {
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
                }
                AppMessage::PlaylistsLoaded(pls) => {
                    self.playlists = pls;
                }
                AppMessage::SavedAlbumsLoaded(albs) => {
                    self.saved_album_ids = albs.iter().filter_map(|a| a.id.clone()).collect();
                    self.saved_albums = albs;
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
                    self.top_tracks = top;
                    self.recent_tracks = recent;
                }
                AppMessage::PlaylistTracksLoaded {
                    playlist_id,
                    tracks,
                } => {
                    if self.loading_playlist_id.as_deref() == Some(&playlist_id) {
                        self.loading_playlist_id = None;
                        self.current_playlist_tracks = tracks;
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
            if let Some(lp) = &self.local_player {
                if is_playing {
                    lp.pause();
                } else {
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

        let pal = self.palette();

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
                    .inner_margin(Margin::symmetric(12.0, 14.0)),
            )
            .show(ctx, |ui| {
                self.render_sidebar(ui, ctx);
            });

        // Main Content Area
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_main)
                    .inner_margin(Margin::symmetric(24.0, 14.0)),
            )
            .show(ctx, |ui| {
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
        let user_summary = self.user.as_ref().map(|u| {
            let name = u.display_name.as_deref().unwrap_or(&u.id);
            let plan = u.product.as_deref().unwrap_or("free");
            format!("{name} ({plan})")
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
                if ui.add(btn).clicked() {
                    self.open_playlist(pl.id.clone(), ctx);
                }
            }
        });
    }

    fn render_home(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.palette();
        egui::ScrollArea::vertical().show(ui, |ui| {
            let greeting = if let Some(u) = &self.user {
                format!("Hola, {}", u.display_name.as_deref().unwrap_or(&u.id))
            } else {
                "Inicio".to_string()
            };
            ui.label(RichText::new(greeting).size(26.0).strong().color(pal.text_primary));
            ui.add_space(16.0);

            if !self.top_tracks.is_empty() {
                ui.label(
                    RichText::new("Tus canciones más escuchadas")
                        .size(18.0)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.add_space(8.0);
                let tracks = self.top_tracks.clone();
                self.render_track_list(ui, &tracks, None, ctx);
                ui.add_space(22.0);
            }

            ui.label(
                RichText::new("Escuchado recientemente")
                    .size(18.0)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(8.0);
            if self.recent_tracks.is_empty() {
                ui.label(
                    RichText::new("No hay historial reciente o está cargando...")
                        .color(pal.text_secondary),
                );
            } else {
                let tracks = self.recent_tracks.clone();
                self.render_track_list(ui, &tracks, None, ctx);
            }
        });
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
                    .desired_width(300.0),
            );
            if !self.liked_filter.is_empty() && ui.small_button("✕").clicked() {
                self.liked_filter.clear();
            }
        });
        ui.add_space(10.0);

        let has_more = self
            .saved_tracks_total
            .map(|tot| self.saved_tracks.len() < tot as usize)
            .unwrap_or(false);

        let filter_q = self.liked_filter.trim().to_lowercase();
        let tracks: Vec<Track> = if filter_q.is_empty() {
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
                    .desired_width(280.0),
            );
            if !self.playlist_filter.is_empty() && ui.small_button("✕").clicked() {
                self.playlist_filter.clear();
            }
        });
        ui.add_space(10.0);

        let context_uri = playlist.map(|p| p.uri);
        let filter_q = self.playlist_filter.trim().to_lowercase();
        let tracks: Vec<Track> = if filter_q.is_empty() {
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
        egui::ScrollArea::vertical().show(ui, |ui| {
            self.render_track_list(ui, &tracks, context_uri.as_deref(), ctx);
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
                            configure_theme(ctx, ThemeMode::Dark);
                            changed = true;
                        }
                        if ui
                            .selectable_label(self.settings.theme == ThemeMode::Light, "☀ Modo Claro")
                            .clicked()
                        {
                            self.settings.theme = ThemeMode::Light;
                            configure_theme(ctx, ThemeMode::Light);
                            changed = true;
                        }
                    });
                });

            ui.add_space(12.0);

            // 2. Calidad de Audio (librespot)
            egui::Frame::none()
                .fill(pal.bg_card)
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
                        .color(Color32::from_rgb(130, 130, 130)),
                );
            });

            // Right: Synced / Plain Lyrics
            cols[1].vertical(|ui| {
                ui.label(
                    RichText::new("Letra")
                        .size(22.0)
                        .strong()
                        .color(pal.text_primary),
                );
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

                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(12.0);
                    for (idx, line) in lyrics_data.lines.iter().enumerate() {
                        let is_active = active_idx == Some(idx);
                        let is_past = active_idx.map(|a| idx < a).unwrap_or(false);

                        let active_green = match self.settings.theme {
                            ThemeMode::Dark => SPOTIFY_GREEN,
                            ThemeMode::Light => Color32::from_rgb(20, 148, 66),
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

        for (idx, track) in tracks.iter().enumerate() {
            let is_current = track.uri == current_uri;
            let row_bg = if is_current { pal.bg_hover } else { pal.bg_card };

            egui::Frame::none()
                .fill(row_bg)
                .rounding(Rounding::same(6.0))
                .inner_margin(Margin::symmetric(10.0, 6.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{:>2}", idx + 1))
                                .size(12.0)
                                .color(if is_current { SPOTIFY_GREEN } else { pal.text_secondary }),
                        );
                        ui.add_space(6.0);

                        if let Some(cover) = track.cover_url_small() {
                            let img_resp = ui.add(
                                egui::Image::new(cover)
                                    .fit_to_exact_size(Vec2::splat(38.0))
                                    .rounding(Rounding::same(4.0))
                                    .sense(egui::Sense::click()),
                            );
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
                        }
                        ui.add_space(6.0);

                        ui.vertical(|ui| {
                            let title_col = if is_current { SPOTIFY_GREEN } else { pal.text_primary };
                            ui.label(RichText::new(&track.name).size(14.0).strong().color(title_col));
                            ui.horizontal(|ui| {
                                self.render_clickable_artists(ui, &track.artists, pal.text_secondary, 12.0, ctx);
                                ui.label(RichText::new("•").size(12.0).color(pal.text_secondary));
                                self.render_clickable_album(
                                    ui,
                                    track.album.as_ref(),
                                    pal.text_secondary,
                                    12.0,
                                    ctx,
                                );
                            });
                        });

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("▶").on_hover_text("Reproducir").clicked() {
                                self.play_tracks_smart(tracks, idx, context_uri, ctx);
                            }

                            ui.menu_button("⋯", |ui| {
                                if ui.button("Añadir a la cola").clicked() {
                                    self.add_track_to_queue_smart(track, ctx);
                                    ui.close_menu();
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
                                            self.add_to_playlist(pl.id, track.uri.clone(), ctx);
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
                if let Some(track) = &current_track {
                    if let Some(cover) = track.cover_url_small() {
                        let img_resp = ui.add(
                            egui::Image::new(cover)
                                .fit_to_exact_size(Vec2::splat(54.0))
                                .rounding(Rounding::same(4.0))
                                .sense(egui::Sense::click()),
                        );
                        if img_resp
                            .on_hover_text("Ver portada y letra")
                            .clicked()
                        {
                            self.ensure_lyrics_for_current(ctx);
                            self.current_view = View::Lyrics;
                        }
                        ui.add_space(8.0);
                    }
                    let text_w = (side_w - 102.0).max(80.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(text_w, 44.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            let title_resp = ui.add(
                                egui::Label::new(
                                    RichText::new(&track.name).strong().color(pal.text_primary),
                                )
                                .truncate()
                                .sense(egui::Sense::click()),
                            );
                            if let Some(alb) = &track.album {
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
                    .min_size(Vec2::splat(26.0));
                    if ui.add(heart_btn).clicked() {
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
                        let play_btn = egui::Button::new(
                            RichText::new(play_label)
                                .size(17.0)
                                .strong()
                                .color(pal.bg_main),
                        )
                        .fill(pal.text_primary)
                        .rounding(Rounding::same(18.0))
                        .min_size(Vec2::splat(36.0));
                        if ui.add(play_btn).clicked() {
                            if self.use_local_player {
                                if let Some(lp) = &self.local_player {
                                    if is_playing {
                                        lp.pause();
                                    } else {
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

fn configure_theme(ctx: &egui::Context, mode: ThemeMode) {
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

    let pal = Palette::from_theme(mode);
    let mut visuals = match mode {
        ThemeMode::Dark => egui::Visuals::dark(),
        ThemeMode::Light => {
            let mut v = egui::Visuals::light();
            v.extreme_bg_color = Color32::from_rgb(236, 238, 242);
            v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(200, 205, 214));
            v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(160, 168, 180));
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
