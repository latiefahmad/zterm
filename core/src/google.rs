//! Login Google untuk Linux (OAuth 2.0 + PKCE) dan penyimpanan refresh token.
//!
//! Windows/macOS memakai Keychain/Credential Manager dan kode UI masing-masing.
//! Linux memakai implementasi ini supaya AppImage/Flatpak tidak bergantung pada
//! Secret Service. Refresh token disimpan di file lokal terenkripsi dengan subkey
//! turunan kunci vault; access token hanya ada di memori.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::crypto::{self, Key};
use crate::model::now_ms;
use crate::vault::Vault;
use crate::CoreError;

/// Client OAuth tipe iOS dengan redirect skema kustom.
///
/// Migrasi ke OAuth client Desktop memerlukan client ID dan redirect URI baru
/// yang didaftarkan di Google Cloud Console, lalu skema `.desktop` AppImage
/// ikut diperbarui. Jangan mengganti konstanta ini tanpa keduanya.
pub const CLIENT_ID: &str = "903065765040-0e2gd7b3in557ndevksb2jjmkbaf24ga.apps.googleusercontent.com";
const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const SCOPE: &str = "openid email profile https://www.googleapis.com/auth/drive.appdata https://www.googleapis.com/auth/drive.file";
const TOKEN_MAGIC: &[u8; 4] = b"ZGT1";
const TOKEN_FILE: &str = "google-token.zjson";
const MAX_TOKEN_BYTES: usize = 64 * 1024;

fn google_err(msg: impl Into<String>) -> CoreError {
    CoreError::Google { msg: msg.into() }
}

/// URI redirect yang didaftarkan ke browser dan `.desktop`.
pub fn redirect_uri() -> String {
    format!("{}:/oauth2redirect", scheme())
}

/// Skema URL kustom dari client ID (dibalik, seperti Windows/macOS).
pub fn scheme() -> String {
    CLIENT_ID.split('.').rev().collect::<Vec<_>>().join(".")
}

#[uniffi::export]
pub fn google_client_id() -> String {
    CLIENT_ID.to_string()
}

#[uniffi::export]
pub fn google_scheme() -> String {
    scheme()
}

#[uniffi::export]
pub fn google_redirect_uri() -> String {
    redirect_uri()
}

/// Akun Google yang sedang masuk. Tidak berisi token apa pun.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GoogleAccount {
    pub email: String,
    pub name: Option<String>,
    pub picture: Option<String>,
    pub has_drive_file_scope: bool,
}

/// Hasil awal login: buka `url` di browser.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GoogleSignIn {
    pub url: String,
    pub redirect_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredToken {
    schema: u32,
    email: String,
    name: Option<String>,
    picture: Option<String>,
    refresh_token: String,
    scope: String,
    updated_at: i64,
}

#[derive(Debug, Clone)]
struct Pending {
    verifier: String,
    state: String,
    created_at: Instant,
}

struct Access {
    token: String,
    valid_until: Instant,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    #[serde(default)]
    expires_in: Option<f64>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

/// Sesi Google untuk satu vault. Dibuat setelah vault dibuka.
#[derive(uniffi::Object)]
pub struct GoogleSession {
    _vault: Arc<Vault>,
    key: Key,
    path: PathBuf,
    http: reqwest::Client,
    pending: Mutex<Option<Pending>>,
    access: Mutex<Option<Access>>,
}

#[uniffi::export(async_runtime = "tokio")]
impl GoogleSession {
    /// `local_dir` adalah folder data lokal aplikasi (bukan folder vault).
    #[uniffi::constructor]
    pub fn new(vault: Arc<Vault>, local_dir: String) -> Result<Arc<Self>, CoreError> {
        let dir = PathBuf::from(local_dir.trim());
        if dir.as_os_str().is_empty() {
            return Err(google_err("folder lokal tidak valid"));
        }
        std::fs::create_dir_all(&dir)?;
        let mut h = Sha256::new();
        h.update(b"zterm-google-token-key-v1");
        h.update(vault.encryption_key());
        let key: Key = h.finalize().into();
        Ok(Arc::new(Self {
            _vault: vault,
            key,
            path: dir.join(TOKEN_FILE),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(|e| google_err(format!("tidak bisa menyiapkan koneksi Google: {e}")))?,
            pending: Mutex::new(None),
            access: Mutex::new(None),
        }))
    }

    /// Akun yang tersimpan di file token, tanpa menghubungi Google.
    pub fn account(&self) -> Option<GoogleAccount> {
        self.read_token().ok().flatten().map(|t| GoogleAccount {
            email: t.email,
            name: t.name,
            picture: t.picture,
            has_drive_file_scope: has_drive_scope(&t.scope),
        })
    }

    /// Buat URL login baru. Panggilan sebelumnya dibatalkan.
    pub fn begin(&self) -> Result<GoogleSignIn, CoreError> {
        let verifier = URL_SAFE_NO_PAD.encode(crypto::random::<32>());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = URL_SAFE_NO_PAD.encode(crypto::random::<16>());
        let redirect = redirect_uri();

        let mut url = Url::parse(AUTH_URL).map_err(|e| google_err(format!("URL login Google tidak valid: {e}")))?;
        url.query_pairs_mut()
            .append_pair("client_id", CLIENT_ID)
            .append_pair("redirect_uri", &redirect)
            .append_pair("response_type", "code")
            .append_pair("scope", SCOPE)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent")
            .append_pair("include_granted_scopes", "true")
            .append_pair("state", &state);

        *self.pending.lock().unwrap() = Some(Pending { verifier, state, created_at: Instant::now() });
        Ok(GoogleSignIn { url: url.to_string(), redirect_uri: redirect })
    }

    /// Proses URL callback dari browser. `state` dan `code` diverifikasi di core.
    pub async fn complete(&self, callback: String) -> Result<GoogleAccount, CoreError> {
        let pending = self
            .pending
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| google_err("mulai login Google dulu"))?;
        if pending.created_at.elapsed() > Duration::from_secs(300) {
            return Err(google_err("waktu login Google habis - coba lagi"));
        }

        let url = Url::parse(callback.trim()).map_err(|e| google_err(format!("URL callback tidak valid: {e}")))?;
        let mut code = None;
        let mut state = None;
        let mut error = None;
        let mut error_description = None;
        for (k, v) in url.query_pairs() {
            match k.as_ref() {
                "code" => code = Some(v.into_owned()),
                "state" => state = Some(v.into_owned()),
                "error" => error = Some(v.into_owned()),
                "error_description" => error_description = Some(v.into_owned()),
                _ => {}
            }
        }
        if state.as_deref() != Some(pending.state.as_str()) {
            return Err(google_err("respons login Google tidak cocok - coba lagi"));
        }
        if let Some(e) = error {
            if e == "access_denied" {
                return Err(CoreError::Cancelled);
            }
            return Err(google_err(match error_description {
                Some(d) if !d.trim().is_empty() => format!("login Google gagal: {d}"),
                _ => format!("login Google gagal: {e}"),
            }));
        }
        let code = code.filter(|c| !c.trim().is_empty()).ok_or_else(|| google_err("kode otorisasi Google tidak diterima"))?;

        let response = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("code", code.as_str()),
                ("client_id", CLIENT_ID),
                ("redirect_uri", redirect_uri().as_str()),
                ("grant_type", "authorization_code"),
                ("code_verifier", pending.verifier.as_str()),
            ])
            .send()
            .await
            .map_err(|e| google_err(format!("tidak bisa terhubung ke Google: {e}")))?;
        let status = response.status();
        let body = response.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
        let token: TokenResponse = serde_json::from_slice(&body)
            .map_err(|e| google_err(format!("respons login Google tidak valid: {e}")))?;
        if !status.is_success() || token.error.is_some() {
            let msg = token
                .error_description
                .or(token.error)
                .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
            return Err(google_err(format!("login Google gagal: {msg}")));
        }
        let Some(access) = token.access_token else {
            return Err(google_err("Google tidak mengembalikan access token"));
        };
        let Some(refresh) = token.refresh_token.filter(|r| !r.trim().is_empty()) else {
            return Err(google_err("Google tidak mengembalikan refresh token - ulangi login dan setujui akses"));
        };
        let claims = token
            .id_token
            .as_deref()
            .and_then(parse_id_token)
            .ok_or_else(|| google_err("tidak bisa membaca email akun Google"))?;
        let email = claims
            .get("email")
            .and_then(Value::as_str)
            .filter(|e| !e.trim().is_empty())
            .ok_or_else(|| google_err("tidak bisa membaca email akun Google"))?
            .to_string();
        let name = claims.get("name").and_then(Value::as_str).map(str::to_string);
        let picture = claims.get("picture").and_then(Value::as_str).map(str::to_string);
        let scope = token.scope.unwrap_or_else(|| SCOPE.to_string());
        let stored = StoredToken {
            schema: 1,
            email: email.clone(),
            name: name.clone(),
            picture: picture.clone(),
            refresh_token: refresh,
            scope: scope.clone(),
            updated_at: now_ms(),
        };
        self.write_token(&stored)?;
        self.set_access(access, token.expires_in);
        Ok(GoogleAccount { email, name, picture, has_drive_file_scope: has_drive_scope(&scope) })
    }

    /// Access token yang masih berlaku. Refresh token dibaca dari file terenkripsi.
    pub async fn access_token(&self) -> Result<String, CoreError> {
        if let Some(access) = self.access.lock().unwrap().as_ref() {
            if Instant::now() < access.valid_until {
                return Ok(access.token.clone());
            }
        }
        let mut stored = self
            .read_token()?
            .ok_or(CoreError::GoogleAuth)?;
        let response = self
            .http
            .post(TOKEN_URL)
            .form(&[
                ("client_id", CLIENT_ID),
                ("grant_type", "refresh_token"),
                ("refresh_token", stored.refresh_token.as_str()),
            ])
            .send()
            .await
            .map_err(|e| google_err(format!("tidak bisa terhubung ke Google: {e}")))?;
        let status = response.status();
        let body = response.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
        let token: TokenResponse = serde_json::from_slice(&body).unwrap_or(TokenResponse {
            access_token: None,
            expires_in: None,
            refresh_token: None,
            scope: None,
            id_token: None,
            error: None,
            error_description: None,
        });
        let Some(access) = token.access_token else {
            if status.as_u16() == 400 || token.error.as_deref() == Some("invalid_grant") {
                let _ = self.clear_token();
                return Err(CoreError::GoogleAuth);
            }
            let msg = token
                .error_description
                .or(token.error)
                .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
            return Err(google_err(format!("gagal memperbarui sesi Google: {msg}")));
        };
        if let Some(refresh) = token.refresh_token.filter(|r| !r.trim().is_empty()) {
            stored.refresh_token = refresh;
            stored.updated_at = now_ms();
            self.write_token(&stored)?;
        }
        self.set_access(access.clone(), token.expires_in);
        Ok(access)
    }

    /// Lupakan akun di perangkat ini. Arsip di Google Drive tidak dihapus.
    pub fn sign_out(&self) -> Result<(), CoreError> {
        *self.pending.lock().unwrap() = None;
        *self.access.lock().unwrap() = None;
        self.clear_token()
    }
}

impl GoogleSession {
    fn set_access(&self, token: String, expires_in: Option<f64>) {
        let seconds = expires_in.unwrap_or(3600.0).max(60.0) - 60.0;
        *self.access.lock().unwrap() = Some(Access {
            token,
            valid_until: Instant::now() + Duration::from_secs_f64(seconds),
        });
    }

    fn read_token(&self) -> Result<Option<StoredToken>, CoreError> {
        let blob = match std::fs::read(&self.path) {
            Ok(blob) => blob,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if blob.len() < 4 || &blob[..4] != TOKEN_MAGIC {
            return Ok(None);
        }
        let Some(json) = crypto::open_raw(&self.key, TOKEN_MAGIC, &blob[4..]) else {
            return Ok(None);
        };
        if json.len() > MAX_TOKEN_BYTES {
            return Ok(None);
        }
        let token: StoredToken = match serde_json::from_slice(&json) {
            Ok(token) => token,
            Err(_) => return Ok(None),
        };
        if token.schema != 1 || token.refresh_token.trim().is_empty() {
            return Ok(None);
        }
        Ok(Some(token))
    }

    fn write_token(&self, token: &StoredToken) -> Result<(), CoreError> {
        let json = serde_json::to_vec(token)?;
        let raw = crypto::seal_raw(&self.key, TOKEN_MAGIC, &json);
        let mut blob = Vec::with_capacity(4 + raw.len());
        blob.extend_from_slice(TOKEN_MAGIC);
        blob.extend_from_slice(&raw);
        write_private(&self.path, &blob)?;
        Ok(())
    }

    fn clear_token(&self) -> Result<(), CoreError> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

fn has_drive_scope(scope: &str) -> bool {
    scope.split_whitespace().any(|s| s == "https://www.googleapis.com/auth/drive.file")
}

fn parse_id_token(jwt: &str) -> Option<Value> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    if value.get("aud").and_then(Value::as_str) != Some(CLIENT_ID) {
        return None;
    }
    Some(value)
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(data)
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, data)
    }
}

// MARK: - Tes

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_matches_ios_client_scheme() {
        assert_eq!(scheme(), "com.googleusercontent.apps.903065765040-0e2gd7b3in557ndevksb2jjmkbaf24ga");
        assert_eq!(redirect_uri(), "com.googleusercontent.apps.903065765040-0e2gd7b3in557ndevksb2jjmkbaf24ga:/oauth2redirect");
        assert!(has_drive_scope(SCOPE));
        assert!(!has_drive_scope("openid email profile"));
    }

    #[test]
    fn token_file_is_bound_to_key_and_aad() {
        let path = std::env::temp_dir().join(format!("zterm-google-test-{}.zjson", std::process::id()));
        let key: Key = [4u8; 32];
        let token = StoredToken {
            schema: 1,
            email: "a@b.c".into(),
            name: Some("A".into()),
            picture: None,
            refresh_token: "refresh".into(),
            scope: SCOPE.into(),
            updated_at: 1,
        };
        let json = serde_json::to_vec(&token).unwrap();
        let raw = crypto::seal_raw(&key, TOKEN_MAGIC, &json);
        let mut blob = TOKEN_MAGIC.to_vec();
        blob.extend_from_slice(&raw);
        write_private(&path, &blob).unwrap();
        let opened = crypto::open_raw(&key, TOKEN_MAGIC, &blob[4..]).unwrap();
        let got: StoredToken = serde_json::from_slice(&opened).unwrap();
        assert_eq!(got.email, "a@b.c");
        assert!(crypto::open_raw(&[5u8; 32], TOKEN_MAGIC, &blob[4..]).is_none());
        assert!(crypto::open_raw(&key, b"ZGT2", &blob[4..]).is_none());
        std::fs::remove_file(path).ok();
    }
}
