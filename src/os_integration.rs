use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::net::TcpListener;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsAction {
    ShowWindow,
    Play,
    Pause,
    TogglePlay,
    Next,
    Prev,
    Quit,
}

pub struct OsIntegration {
    _tray: Option<TrayIcon>,
    controls: Option<MediaControls>,
    rx: Receiver<OsAction>,
    last_track_uri: String,
    last_is_playing: Option<bool>,
}

impl OsIntegration {
    pub fn init(
        cc: &eframe::CreationContext<'_>,
        enable_media_keys: bool,
        instance_listener: Option<TcpListener>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<OsAction>();

        if let Some(listener) = instance_listener {
            let tx_inst = tx.clone();
            let ctx_inst = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    drop(stream);
                    let _ = tx_inst.send(OsAction::ShowWindow);
                    ctx_inst.request_repaint();
                }
            });
        }

        // 1. System Tray
        let tray = init_tray(tx.clone(), cc.egui_ctx.clone());

        // 2. Windows SMTC / Hardware Media Keys
        let controls = if enable_media_keys {
            init_media_controls(cc, tx)
        } else {
            None
        };

        Self {
            _tray: tray,
            controls,
            rx,
            last_track_uri: String::new(),
            last_is_playing: None,
        }
    }

    pub fn poll_actions(&self) -> Vec<OsAction> {
        let mut out = Vec::new();
        while let Ok(act) = self.rx.try_recv() {
            out.push(act);
        }
        out
    }

    pub fn update_playback(
        &mut self,
        track_uri: Option<&str>,
        title: Option<&str>,
        artist: Option<&str>,
        album: Option<&str>,
        cover_url: Option<&str>,
        duration_ms: u64,
        progress_ms: u64,
        is_playing: bool,
    ) {
        let Some(controls) = self.controls.as_mut() else {
            return;
        };

        if let Some(uri) = track_uri {
            if self.last_track_uri != uri {
                self.last_track_uri = uri.to_string();
                let _ = controls.set_metadata(MediaMetadata {
                    title,
                    artist,
                    album,
                    cover_url,
                    duration: Some(Duration::from_millis(duration_ms)),
                });
            }
        }

        if self.last_is_playing != Some(is_playing) || track_uri.is_some() {
            self.last_is_playing = Some(is_playing);
            let pos = Some(MediaPosition(Duration::from_millis(progress_ms)));
            let pb = if track_uri.is_none() {
                MediaPlayback::Stopped
            } else if is_playing {
                MediaPlayback::Playing { progress: pos }
            } else {
                MediaPlayback::Paused { progress: pos }
            };
            let _ = controls.set_playback(pb);
        }
    }
}

fn init_tray(tx: mpsc::Sender<OsAction>, ctx: egui::Context) -> Option<TrayIcon> {
    let bytes = include_bytes!("../assets/icon_64.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    let icon = Icon::from_rgba(img.into_raw(), w, h).ok()?;

    let menu = Menu::new();
    let item_show = MenuItem::new("Mostrar SpotiRust", true, None);
    let item_toggle = MenuItem::new("Play / Pausa", true, None);
    let item_next = MenuItem::new("Siguiente", true, None);
    let item_prev = MenuItem::new("Anterior", true, None);
    let item_quit = MenuItem::new("Salir", true, None);

    let id_show = item_show.id().clone();
    let id_toggle = item_toggle.id().clone();
    let id_next = item_next.id().clone();
    let id_prev = item_prev.id().clone();
    let id_quit = item_quit.id().clone();

    let _ = menu.append(&item_show);
    let _ = menu.append(&item_toggle);
    let _ = menu.append(&item_next);
    let _ = menu.append(&item_prev);
    let _ = menu.append(&item_quit);

    let tx_menu = tx.clone();
    let ctx_menu = ctx.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if event.id == id_show {
            let _ = tx_menu.send(OsAction::ShowWindow);
        } else if event.id == id_toggle {
            let _ = tx_menu.send(OsAction::TogglePlay);
        } else if event.id == id_next {
            let _ = tx_menu.send(OsAction::Next);
        } else if event.id == id_prev {
            let _ = tx_menu.send(OsAction::Prev);
        } else if event.id == id_quit {
            let _ = tx_menu.send(OsAction::Quit);
        }
        ctx_menu.request_repaint();
    }));

    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            ..
        } = event
        {
            let _ = tx.send(OsAction::ShowWindow);
            ctx.request_repaint();
        }
    }));

    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("SpotiRust")
        .with_icon(icon)
        .build()
        .ok()
}

fn init_media_controls(
    cc: &eframe::CreationContext<'_>,
    tx: mpsc::Sender<OsAction>,
) -> Option<MediaControls> {
    let hwnd = extract_hwnd(cc);
    let config = PlatformConfig {
        dbus_name: "spotirust",
        display_name: "SpotiRust",
        hwnd,
    };

    let mut controls = MediaControls::new(config).ok()?;
    let _ = controls.attach(move |event: MediaControlEvent| match event {
        MediaControlEvent::Play => {
            let _ = tx.send(OsAction::Play);
        }
        MediaControlEvent::Pause => {
            let _ = tx.send(OsAction::Pause);
        }
        MediaControlEvent::Toggle => {
            let _ = tx.send(OsAction::TogglePlay);
        }
        MediaControlEvent::Next => {
            let _ = tx.send(OsAction::Next);
        }
        MediaControlEvent::Previous => {
            let _ = tx.send(OsAction::Prev);
        }
        _ => {}
    });
    Some(controls)
}

#[cfg(target_os = "windows")]
fn extract_hwnd(cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

#[cfg(not(target_os = "windows"))]
fn extract_hwnd(_cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    None
}
