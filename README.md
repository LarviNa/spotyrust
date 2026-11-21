# SpotiRust

Cliente de escritorio nativo en **Rust** para Spotify, con motor de audio integrado (`librespot` + `rodio`), interfaz en `egui`/`eframe`, letras sincronizadas en tiempo real (LRCLIB), modo oscuro/claro, bandeja del sistema y soporte para teclas multimedia.

## Características
- **Audio nativo integrado (`librespot`)**: reproduce música directamente sin abrir el cliente oficial de Spotify (requiere cuenta Spotify Premium).
- **Spotify Web API (OAuth 2.0 PKCE)**: Inicio (Top Tracks y Recientes), Buscar (Artistas, Canciones, Álbumes, Playlists), Tus Me Gusta (carga completa en segundo plano + filtro), Álbumes guardados, Perfil de artista, Vista de álbum, Cola de reproducción y gestión de Playlists (crear, añadir y quitar canciones).
- **Letras sincronizadas (LRCLIB)**: portada en grande, seguimiento automático de la línea actual y clic en cualquier verso para saltar a ese segundo.
- **Auto-play y Radio**: sigue reproduciendo música similar al terminar la cola o desde el menú `⋯` / perfil de artista.
- **Ajustes**: Modo Oscuro / Modo Claro, calidad de audio (96 / 160 / 320 kbps), normalización de volumen, atajos de teclado (`Espacio`, `←`/`→`, `Ctrl+←`/`→`), teclas multimedia (SMTC / Now Playing), minimizar a la bandeja y limpieza de caché.

---

## Configuración de Spotify Developer Dashboard
1. Crea o abre tu app en [Spotify Developer Dashboard](https://developer.spotify.com/dashboard).
2. En **Settings → Redirect URIs**, agrega:
   ```
   http://127.0.0.1:8888/callback
   ```
3. Ingresa tu **Client ID** en la pantalla de inicio de sesión de SpotiRust y haz clic en **Conectar con Spotify**.

---

## Compilar desde el código fuente

### Windows
```powershell
cargo build --release
```
El ejecutable queda en `target/release/spotirust.exe` (sin consola CMD y con icono integrado).

### macOS (Apple Silicon / Intel)
1. Instala Xcode Command Line Tools y Rust:
   ```bash
   xcode-select --install
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```
2. Compila en release:
   ```bash
   cargo build --release
   ```
   O descarga el paquete `SpotiRust.app` ya compilado desde la pestaña **Actions / Releases** de GitHub.
   *(Si macOS bloquea la app por no estar firmada, ábrela la primera vez con clic derecho → **Abrir**, o ejecuta `xattr -cr SpotiRust.app`)*.
