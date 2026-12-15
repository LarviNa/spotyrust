use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

pub const DEFAULT_CLIENT_ID: &str = "c8c20040f9f44388817d65ec46439427";
pub const REDIRECT_URI: &str = "http://127.0.0.1:8888/callback";

const SCOPES: &[&str] = &[
    "streaming",
    "user-read-private",
    "user-read-email",
    "user-library-read",
    "user-library-modify",
    "playlist-read-private",
    "playlist-read-collaborative",
    "playlist-modify-public",
    "playlist-modify-private",
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-read-currently-playing",
    "user-read-recently-played",
    "user-top-read",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredTokens {
    pub client_id: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: u64,
    #[serde(default)]
    pub has_streaming: bool,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn tokens_file_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("spotirust").join("tokens.json"))
}

pub fn load_tokens() -> Option<StoredTokens> {
    let path = tokens_file_path()?;
    let data = fs::read_to_string(path).ok()?;
    serde_json::from_str(&data).ok()
}

pub fn save_tokens(tokens: &StoredTokens) -> Result<(), String> {
    let path = tokens_file_path().ok_or("No se pudo determinar el directorio de configuración")?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Error creando carpeta: {e}"))?;
    }
    let json = serde_json::to_string_pretty(tokens).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| format!("Error guardando tokens: {e}"))
}

pub fn clear_tokens() {
    if let Some(path) = tokens_file_path() {
        let _ = fs::remove_file(path);
    }
}

fn generate_random_string(len: usize) -> String {
    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut rng = rand::thread_rng();
    (0..len)
        .map(|_| {
            let idx = rng.gen_range(0..CHARSET.len());
            CHARSET[idx] as char
        })
        .collect()
}

fn pkce_challenge(verifier: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let digest = hasher.finalize();
    URL_SAFE_NO_PAD.encode(digest)
}

pub async fn authenticate_pkce(client_id: String) -> Result<StoredTokens, String> {
    let verifier = generate_random_string(64);
    let challenge = pkce_challenge(&verifier);
    let state = generate_random_string(16);

    let mut auth_url = Url::parse("https://accounts.spotify.com/authorize")
        .map_err(|e| e.to_string())?;
    auth_url
        .query_pairs_mut()
        .append_pair("client_id", &client_id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("code_challenge_method", "S256")
        .append_pair("code_challenge", &challenge)
        .append_pair("state", &state)
        .append_pair("scope", &SCOPES.join(" "));

    // Start local HTTP server before opening browser
    let server = tiny_http::Server::http("127.0.0.1:8888")
        .map_err(|e| format!("No se pudo abrir el puerto 8888 para el callback OAuth: {e}"))?;

    if let Err(e) = open::that(auth_url.as_str()) {
        return Err(format!("No se pudo abrir el navegador: {e}"));
    }

    // Wait for the OAuth callback on a blocking thread
    let expected_state = state.clone();
    let code = tokio::task::spawn_blocking(move || -> Result<String, String> {
        loop {
            let request = server
                .recv()
                .map_err(|e| format!("Error esperando callback OAuth: {e}"))?;

            let req_url = format!("http://127.0.0.1:8888{}", request.url());
            let parsed = match Url::parse(&req_url) {
                Ok(u) => u,
                Err(_) => {
                    let _ = request.respond(tiny_http::Response::from_string("Bad request").with_status_code(400));
                    continue;
                }
            };

            if parsed.path() != "/callback" {
                let _ = request.respond(tiny_http::Response::from_string("Not found").with_status_code(404));
                continue;
            }

            let mut code_opt = None;
            let mut state_opt = None;
            let mut err_opt = None;

            for (k, v) in parsed.query_pairs() {
                match k.as_ref() {
                    "code" => code_opt = Some(v.into_owned()),
                    "state" => state_opt = Some(v.into_owned()),
                    "error" => err_opt = Some(v.into_owned()),
                    _ => {}
                }
            }

            if let Some(err) = err_opt {
                let html = format!(
                    "<html><body style='background:#121212;color:#fff;font-family:sans-serif;text-align:center;padding-top:60px'>
                    <h2>Error de autenticación: {err}</h2><p>Puedes cerrar esta pestaña.</p></body></html>"
                );
                let _ = request.respond(
                    tiny_http::Response::from_string(html)
                        .with_header(tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap()),
                );
                return Err(format!("Spotify rechazó el acceso: {err}"));
            }

            if state_opt.as_deref() != Some(&expected_state) {
                let _ = request.respond(tiny_http::Response::from_string("Invalid state").with_status_code(400));
                return Err("Estado OAuth inválido (CSRF check fallido)".to_string());
            }

            if let Some(code) = code_opt {
                let html = "<html><body style='background:#121212;color:#1DB954;font-family:sans-serif;text-align:center;padding-top:60px'>
                    <h1>¡Conectado a SpotiRust!</h1>
                    <p style='color:#fff'>Autenticación exitosa. Ya puedes cerrar esta pestaña y volver a la aplicación.</p>
                    </body></html>";
                let _ = request.respond(
                    tiny_http::Response::from_string(html)
                        .with_header(tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap()),
                );
                return Ok(code);
            }
        }
    })
    .await
    .map_err(|e| format!("Error interno en tarea de login: {e}"))??;

    // Exchange code for access token
    let http = reqwest::Client::new();
    let params = [
        ("client_id", client_id.as_str()),
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", REDIRECT_URI),
        ("code_verifier", verifier.as_str()),
    ];

    let resp = http
        .post("https://accounts.spotify.com/api/token")
        .form(&params)
        .send()
        .await
        .map_err(|e| format!("Error de red al obtener token: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("Error obteniendo token ({status}): {body}"));
    }

    let token_resp: TokenResponse = resp
        .json()
        .await
        .map_err(|e| format!("Error parseando respuesta de token: {e}"))?;

    let tokens = StoredTokens {
        client_id,
        access_token: token_resp.access_token,
        refresh_token: token_resp.refresh_token,
        expires_at: now_secs() + token_resp.expires_in.saturating_sub(30),
        has_streaming: true,
    };
    save_tokens(&tokens)?;
    Ok(tokens)
}

pub async fn refresh_tokens(tokens: &StoredTokens) -> Result<StoredTokens, String> {
    let refresh = tokens
        .refresh_token
        .as_deref()
        .ok_or("No hay refresh_token disponible. Inicia sesión de nuevo.")?;

    let http = reqwest::Client::new();
    let params = [
        ("client_id", tokens.client_id.as_str()),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh),
    ];

    let resp = http
        .post("https://accounts.spotify.com/api/token")
        .form(&params)
        .send()
        .await
        .map_err(|e| format!("Error de red al refrescar token: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("Error refrescando token ({status}): {body}"));
    }

    let token_resp: TokenResponse = resp
        .json()
        .await
        .map_err(|e| format!("Error parseando refresh token: {e}"))?;

    let updated = StoredTokens {
        client_id: tokens.client_id.clone(),
        access_token: token_resp.access_token,
        refresh_token: token_resp.refresh_token.or_else(|| tokens.refresh_token.clone()),
        expires_at: now_secs() + token_resp.expires_in.saturating_sub(30),
        has_streaming: tokens.has_streaming,
    };
    save_tokens(&updated)?;
    Ok(updated)
}

pub fn is_expired(tokens: &StoredTokens) -> bool {
    now_secs() >= tokens.expires_at
}
