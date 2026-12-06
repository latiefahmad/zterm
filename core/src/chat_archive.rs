//! Arsip chat AI terenkripsi di Google Drive.
//!
//! Satu percakapan = satu file `zchat-<vaultTag>-<id>.zjson`. Isinya JSON + gzip
//! lalu XChaCha20-Poly1305 dengan subkey turunan kunci vault. Nama file, judul,
//! dan isi pesan tidak pernah dikirim sebagai metadata Drive yang terbaca.
//!
//! Setiap perangkat punya indeks sendiri (`zchat-<vaultTag>-index-<deviceId>.zjson`)
//! sehingga tidak ada dua penulis untuk satu file indeks. Penghapusan dicatat
//! sebagai tombstone di indeks perangkat yang menghapus; tombstone menang saat
//! semua indeks digabungkan.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::ai_chat::ChatMessage;
use crate::crypto::{self, Key};
use crate::model::now_ms;
use crate::team::drive_base;
use crate::vault::Vault;
use crate::CoreError;

const ARCHIVE_MAGIC: &[u8; 4] = b"ZCH1";
const INDEX_MAGIC: &[u8; 4] = b"ZCI1";
const CACHE_MAGIC: &[u8; 4] = b"ZCC1";
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
const SIMPLE_UPLOAD_LIMIT: u64 = 4 * 1024 * 1024;
const UPLOAD_CHUNK: usize = 8 * 1024 * 1024;
const FOLDER_NAME: &str = "Zterm Chat";
/// Percobaan maksimal untuk satu permintaan Drive yang kena 429/5xx.
const DRIVE_MAX_ATTEMPTS: u32 = 4;
const DRIVE_RETRY_BASE_MS: u64 = 300;
const DRIVE_RETRY_MAX_MS: u64 = 4_000;
/// Jangan menahan UI terlalu lama menunggu `Retry-After`; di atas batas ini
/// pengguna diberi pesan untuk mencoba lagi nanti.
const DRIVE_RETRY_WAIT_CAP: Duration = Duration::from_secs(10);
/// Batas arsip yatim yang dibersihkan per satu panggilan `list`.
const CLEANUP_LIMIT: usize = 50;

fn chat_err(msg: impl Into<String>) -> CoreError {
    CoreError::ChatArchive { msg: msg.into() }
}

/// Identitas perangkat ini untuk arsip chat. Disimpan lokal, tidak ikut sync.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ChatDevice {
    pub id: String,
    pub name: String,
}

/// Satu percakapan lengkap. `device_id`/`device_name` diisi core saat dibuat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ChatConversation {
    pub id: String,
    pub title: String,
    /// Nama tab/host saat percakapan dibuat.
    pub source: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub device_id: String,
    pub device_name: String,
    pub forked_from: Option<String>,
    pub messages: Vec<ChatMessage>,
}

/// Metadata satu arsip untuk daftar riwayat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ChatEntry {
    pub id: String,
    pub title: String,
    pub source: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub device_id: String,
    pub device_name: String,
    pub bytes: u64,
    pub file_id: String,
}

/// Hasil daftar riwayat. `from_cache` true = Drive belum berhasil dihubungi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ChatList {
    pub device_id: String,
    pub entries: Vec<ChatEntry>,
    pub synced_at: i64,
    /// Jumlah indeks perangkat lain yang tidak bisa dibuka.
    pub unreadable: u32,
    pub from_cache: bool,
}

/// Hasil simpan. `index_error` berarti arsip sudah terunggah tetapi indeks
/// perangkat gagal diperbarui; UI tetap menyimpan `entry.file_id` dan mencoba lagi.
/// `deleted` berarti percakapan sudah dihapus di perangkat ini; UI harus
/// membuang antrean simpan untuk ID tersebut dan tidak mencoba lagi.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatSaveResult {
    pub entry: ChatEntry,
    pub index_error: Option<String>,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredConversation {
    schema: u32,
    #[serde(flatten)]
    conversation: ChatConversation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChatIndexEntry {
    id: String,
    title: String,
    source: String,
    created_at: i64,
    updated_at: i64,
    bytes: u64,
    file_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChatTombstone {
    id: String,
    deleted_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChatIndex {
    schema: u32,
    device_id: String,
    device_name: String,
    updated_at: i64,
    entries: Vec<ChatIndexEntry>,
    tombstones: Vec<ChatTombstone>,
}

impl ChatIndex {
    fn new(device: &ChatDevice) -> Self {
        Self {
            schema: 1,
            device_id: device.id.clone(),
            device_name: device.name.clone(),
            updated_at: 0,
            entries: Vec::new(),
            tombstones: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ChatCacheFile {
    schema: u32,
    device_id: String,
    synced_at: i64,
    entries: Vec<ChatEntry>,
    unreadable: u32,
}

#[derive(Clone)]
struct OwnIndex {
    file_id: Option<String>,
    index: ChatIndex,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveFile {
    id: String,
    #[serde(default)]
    modified_time: String,
    #[serde(default)]
    app_properties: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DrivePage {
    #[serde(default)]
    files: Vec<DriveFile>,
    #[serde(default)]
    next_page_token: Option<String>,
}

/// Arsip chat untuk satu vault + satu perangkat.
#[derive(uniffi::Object)]
pub struct ChatArchive {
    _vault: Arc<Vault>,
    key: Key,
    tag: String,
    device: ChatDevice,
    cache_path: PathBuf,
    folder_id: Mutex<Option<String>>,
    own_index: Mutex<Option<OwnIndex>>,
    /// Serialisasi save/delete supaya baca-ubah-tulis indeks tidak saling menimpa.
    write_gate: tokio::sync::Mutex<()>,
}

#[uniffi::export]
impl ChatArchive {
    /// `local_dir` adalah folder lokal aplikasi (bukan folder vault).
    #[uniffi::constructor]
    pub fn new(vault: Arc<Vault>, local_dir: String) -> Result<Arc<Self>, CoreError> {
        let dir = PathBuf::from(local_dir.trim());
        if dir.as_os_str().is_empty() {
            return Err(chat_err("folder lokal tidak valid"));
        }
        std::fs::create_dir_all(&dir)?;
        let device = load_device(&dir)?;
        let key = derive_chat_key(&vault);
        let tag = vault_tag(&vault);
        Ok(Arc::new(Self {
            _vault: vault,
            key,
            tag,
            device,
            cache_path: dir.join("chat-cache.zjson"),
            folder_id: Mutex::new(None),
            own_index: Mutex::new(None),
            write_gate: tokio::sync::Mutex::new(()),
        }))
    }

    pub fn device(&self) -> ChatDevice {
        self.device.clone()
    }

    /// Percakapan baru dengan ID dan waktu dari core. Judul diisi UI lewat `chat_title`.
    pub fn new_conversation(&self, source: String) -> ChatConversation {
        let source = if source.trim().is_empty() { "Zterm".into() } else { source.trim().to_string() };
        ChatConversation {
            id: uuid::Uuid::new_v4().to_string(),
            title: String::new(),
            source,
            created_at: now_ms(),
            updated_at: 0,
            device_id: self.device.id.clone(),
            device_name: self.device.name.clone(),
            forked_from: None,
            messages: Vec::new(),
        }
    }

    /// Salin percakapan lama menjadi percakapan baru milik perangkat ini.
    pub fn fork_conversation(&self, original: ChatConversation) -> ChatConversation {
        ChatConversation {
            id: uuid::Uuid::new_v4().to_string(),
            title: original.title,
            source: original.source,
            created_at: now_ms(),
            updated_at: 0,
            device_id: self.device.id.clone(),
            device_name: self.device.name.clone(),
            forked_from: Some(original.id),
            messages: original.messages,
        }
    }

    /// Cache metadata terenkripsi; tidak berisi isi pesan.
    pub fn cached(&self) -> Option<ChatList> {
        self.read_cache().ok().flatten()
    }

    pub fn clear_cache(&self) -> Result<(), CoreError> {
        match std::fs::remove_file(&self.cache_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Ekspor Markdown polos ke komputer. Tidak pernah diunggah ke Drive.
    pub fn export_markdown(&self, conversation: ChatConversation, path: String) -> Result<(), CoreError> {
        std::fs::write(path, markdown(&conversation))?;
        Ok(())
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl ChatArchive {
    /// Baca semua indeks perangkat untuk vault ini lalu gabungkan.
    pub async fn list(&self, token: String) -> Result<ChatList, CoreError> {
        let drive = Drive::new(token)?;
        let metas = self.list_files(&drive, "ztermChatIndex").await?;
        let mut indexes = Vec::new();
        let mut unreadable = 0u32;

        for meta in &metas {
            if meta.app_properties.get("ztermVault") != Some(&self.tag) {
                continue;
            }
            if meta.app_properties.get("ztermDevice") == Some(&self.device.id) {
                // Indeks perangkat ini ditangani load_own_index (termasuk rebuild).
                continue;
            }
            let Some(device_id) = meta.app_properties.get("ztermDevice") else {
                unreadable += 1;
                continue;
            };
            match self.download(&drive, &meta.id).await {
                Ok(blob) => match decode_index(&self.key, device_id, &blob) {
                    Ok(index) => indexes.push(index),
                    Err(_) => unreadable += 1,
                },
                Err(CoreError::NotFound) => {}
                Err(e @ (CoreError::GoogleAuth | CoreError::GoogleScope)) => return Err(e),
                Err(_) => unreadable += 1,
            }
        }

        let own = {
            let _gate = self.write_gate.lock().await;
            self.load_own_index(&drive).await
        };
        match own {
            Ok(own) => indexes.push(own.index),
            Err(e @ (CoreError::GoogleAuth | CoreError::GoogleScope)) => return Err(e),
            Err(_) => unreadable += 1,
        }

        let tombstones = tombstone_ids(&indexes);
        let list = ChatList {
            device_id: self.device.id.clone(),
            entries: merge_indexes(indexes),
            synced_at: now_ms(),
            unreadable,
            from_cache: false,
        };
        // Perangkat yang offline saat penghapusan bisa mengunggah lagi arsip
        // lama. Tombstone tetap menyembunyikannya, tetapi file terenkripsinya
        // sebaiknya tidak menumpuk di Drive.
        self.cleanup_tombstoned(&drive, &tombstones).await;
        let _ = self.write_cache(&list);
        Ok(list)
    }

    /// Simpan/ perbarui satu arsip. `file_id` diisi dari hasil save sebelumnya.
    pub async fn save(
        &self,
        token: String,
        mut conversation: ChatConversation,
        file_id: Option<String>,
    ) -> Result<ChatSaveResult, CoreError> {
        let drive = Drive::new(token)?;
        normalize_conversation(&self.device, &mut conversation)?;

        // Satu penulis indeks pada satu waktu: tanpa ini dua simpan paralel bisa
        // saling menimpa dan simpan yang sedang berjalan bisa menghidupkan lagi
        // arsip yang baru dihapus.
        let _gate = self.write_gate.lock().await;
        let mut own = self.load_own_index(&drive).await?;
        if own.index.tombstones.iter().any(|t| t.id == conversation.id) {
            return Ok(ChatSaveResult {
                entry: ChatEntry {
                    id: conversation.id,
                    title: conversation.title,
                    source: conversation.source,
                    created_at: conversation.created_at,
                    updated_at: conversation.updated_at,
                    device_id: conversation.device_id,
                    device_name: conversation.device_name,
                    bytes: 0,
                    file_id: file_id.unwrap_or_default(),
                },
                index_error: None,
                deleted: true,
            });
        }

        let blob = encode_conversation(&self.key, &conversation)?;
        let file_id = match file_id.filter(|id| !id.trim().is_empty()) {
            Some(id) => match upload_update(&drive, &id, &blob).await {
                Ok(id) => id,
                Err(CoreError::NotFound) => self.create_archive(&drive, &conversation, &blob).await?,
                Err(e) => return Err(e),
            },
            None => self.create_archive(&drive, &conversation, &blob).await?,
        };

        let entry = ChatEntry {
            id: conversation.id.clone(),
            title: conversation.title.clone(),
            source: conversation.source.clone(),
            created_at: conversation.created_at,
            updated_at: conversation.updated_at,
            device_id: self.device.id.clone(),
            device_name: self.device.name.clone(),
            bytes: blob.len() as u64,
            file_id: file_id.clone(),
        };

        own.index.entries.retain(|e| e.id != entry.id);
        own.index.entries.push(ChatIndexEntry {
            id: entry.id.clone(),
            title: entry.title.clone(),
            source: entry.source.clone(),
            created_at: entry.created_at,
            updated_at: entry.updated_at,
            bytes: entry.bytes,
            file_id: entry.file_id.clone(),
        });
        let index_error = self.write_own_index(&drive, &mut own).await.err().map(|e| e.to_string());
        *self.own_index.lock().unwrap() = Some(own);

        Ok(ChatSaveResult { entry, index_error, deleted: false })
    }

    /// Unduh dan buka satu arsip. Tidak mengubah arsip (read-only untuk UI).
    pub async fn load(&self, token: String, entry: ChatEntry) -> Result<ChatConversation, CoreError> {
        if entry.file_id.trim().is_empty() {
            return Err(chat_err("file arsip tidak diketahui"));
        }
        let drive = Drive::new(token)?;
        let blob = self.download(&drive, &entry.file_id).await?;
        let conversation = decode_conversation(&self.key, &entry.id, &blob)?;
        if conversation.id != entry.id {
            return Err(chat_err("arsip tidak cocok dengan indeks riwayat"));
        }
        Ok(conversation)
    }

    /// Hapus arsip dari Drive lalu catat tombstone di indeks perangkat ini.
    pub async fn delete(&self, token: String, entry: ChatEntry) -> Result<(), CoreError> {
        let drive = Drive::new(token)?;
        let _gate = self.write_gate.lock().await;
        if !entry.file_id.trim().is_empty() {
            match drive.delete(&entry.file_id).await {
                Ok(()) => {}
                Err(CoreError::NotFound) => {}
                Err(e) => return Err(e),
            }
        }

        let mut own = self.load_own_index(&drive).await?;
        own.index.entries.retain(|e| e.id != entry.id);
        if !own.index.tombstones.iter().any(|t| t.id == entry.id) {
            own.index.tombstones.push(ChatTombstone { id: entry.id, deleted_at: now_ms() });
        }
        self.write_own_index(&drive, &mut own).await?;
        *self.own_index.lock().unwrap() = Some(own);
        Ok(())
    }
}

/// Judul ringkas dari pesan pertama: spasi dirapikan, maksimal 60 karakter.
#[uniffi::export]
pub fn chat_title(text: String) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = normalized.chars().take(60).collect();
    if normalized.chars().count() > 60 {
        out.push('…');
    }
    out.trim().to_string()
}

/// Nama file ekspor Markdown: `zterm-chat-YYYYMMDD-HHMM-<slug>.md`.
///
/// Waktu memakai UTC supaya sama di semua platform. Nama tidak pernah memuat
/// kunci API, model, atau isi percakapan selain judul yang sudah terlihat di UI.
#[uniffi::export]
pub fn chat_export_name(conversation: ChatConversation) -> String {
    let seconds = conversation.created_at.max(0).div_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "zterm-chat-{:04}{:02}{:02}-{:02}{:02}-{}.md",
        year,
        month,
        day,
        day_seconds / 3600,
        (day_seconds % 3600) / 60,
        slug(&conversation.title)
    )
}

fn slug(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in title.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "percakapan".into() } else { out }
}

// MARK: - Format arsip

fn derive_chat_key(vault: &Vault) -> Key {
    let mut h = Sha256::new();
    h.update(b"zterm-chat-key-v1");
    h.update(vault.encryption_key());
    h.finalize().into()
}

fn vault_tag(vault: &Vault) -> String {
    let mut h = Sha256::new();
    h.update(b"zterm-vault-tag-v1");
    h.update(vault.encryption_key());
    let digest = h.finalize();
    digest[..TAG_LEN / 2].iter().map(|b| format!("{b:02x}")).collect()
}

fn aad(magic: &[u8; 4], id: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + id.len());
    out.extend_from_slice(magic);
    out.push(b'|');
    out.extend_from_slice(id.as_bytes());
    out
}

fn seal_blob(key: &Key, magic: &[u8; 4], id: &str, plain: &[u8]) -> Vec<u8> {
    let raw = crypto::seal_raw(key, &aad(magic, id), plain);
    let mut out = Vec::with_capacity(4 + raw.len());
    out.extend_from_slice(magic);
    out.extend_from_slice(&raw);
    out
}

fn open_blob(key: &Key, magic: &[u8; 4], id: &str, blob: &[u8]) -> Option<Vec<u8>> {
    if blob.len() < 4 + NONCE_LEN + 16 || &blob[..4] != magic {
        return None;
    }
    crypto::open_raw(key, &aad(magic, id), &blob[4..])
}

fn gzip(data: &[u8]) -> Result<Vec<u8>, CoreError> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data)?;
    encoder.finish().map_err(|e| chat_err(format!("gagal mengompres arsip: {e}")))
}

fn gunzip_limited(data: &[u8], limit: u64) -> Result<Vec<u8>, CoreError> {
    let mut decoder = GzDecoder::new(data).take(limit + 1);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out)?;
    if out.len() as u64 > limit {
        return Err(chat_err("arsip chat terlalu besar"));
    }
    Ok(out)
}

fn encode_conversation(key: &Key, conversation: &ChatConversation) -> Result<Vec<u8>, CoreError> {
    let stored = StoredConversation { schema: 1, conversation: conversation.clone() };
    let json = serde_json::to_vec(&stored)?;
    let compressed = gzip(&json)?;
    Ok(seal_blob(key, ARCHIVE_MAGIC, &conversation.id, &compressed))
}

fn decode_conversation(key: &Key, id: &str, blob: &[u8]) -> Result<ChatConversation, CoreError> {
    let compressed = open_blob(key, ARCHIVE_MAGIC, id, blob)
        .ok_or_else(|| chat_err("arsip chat rusak atau memakai kunci vault lain"))?;
    let json = gunzip_limited(&compressed, MAX_ARCHIVE_BYTES)?;
    let stored: StoredConversation =
        serde_json::from_slice(&json).map_err(|e| chat_err(format!("arsip chat tidak valid: {e}")))?;
    if stored.schema != 1 {
        return Err(chat_err(format!(
            "arsip chat versi {} belum didukung - perbarui Zterm",
            stored.schema
        )));
    }
    Ok(stored.conversation)
}

fn encode_index(key: &Key, device_id: &str, index: &ChatIndex) -> Result<Vec<u8>, CoreError> {
    let json = serde_json::to_vec(index)?;
    Ok(seal_blob(key, INDEX_MAGIC, device_id, &json))
}

fn decode_index(key: &Key, device_id: &str, blob: &[u8]) -> Result<ChatIndex, CoreError> {
    let json = open_blob(key, INDEX_MAGIC, device_id, blob)
        .ok_or_else(|| chat_err("indeks riwayat rusak atau memakai kunci vault lain"))?;
    let index: ChatIndex =
        serde_json::from_slice(&json).map_err(|e| chat_err(format!("indeks riwayat tidak valid: {e}")))?;
    if index.schema != 1 {
        return Err(chat_err(format!("indeks riwayat versi {} belum didukung", index.schema)));
    }
    if index.device_id != device_id {
        return Err(chat_err("indeks riwayat tidak cocok dengan perangkat"));
    }
    Ok(index)
}

fn normalize_conversation(device: &ChatDevice, conversation: &mut ChatConversation) -> Result<(), CoreError> {
    if conversation.id.trim().is_empty() {
        conversation.id = uuid::Uuid::new_v4().to_string();
    }
    if conversation.messages.is_empty() {
        return Err(chat_err("percakapan masih kosong"));
    }
    if conversation.title.trim().is_empty() {
        conversation.title = conversation
            .messages
            .iter()
            .find(|m| m.role == "user")
            .map(|m| chat_title(m.content.clone()))
            .unwrap_or_default();
    }
    if conversation.title.trim().is_empty() {
        conversation.title = "Percakapan baru".into();
    }
    if conversation.source.trim().is_empty() {
        conversation.source = "Zterm".into();
    }
    if conversation.created_at <= 0 {
        conversation.created_at = now_ms();
    }
    conversation.updated_at = now_ms();
    conversation.device_id = device.id.clone();
    conversation.device_name = device.name.clone();
    Ok(())
}

fn tombstone_ids(indexes: &[ChatIndex]) -> HashSet<String> {
    indexes
        .iter()
        .flat_map(|index| index.tombstones.iter())
        .map(|tombstone| tombstone.id.clone())
        .filter(|id| !id.trim().is_empty())
        .collect()
}

/// Tombstone disimpan permanen supaya perangkat yang lama offline tidak
/// menghidupkan lagi percakapan yang sudah dihapus. Yang aman dilakukan hanya
/// membuang duplikat dan ID kosong, bukan memangkas berdasarkan umur.
fn compact_tombstones(tombstones: &mut Vec<ChatTombstone>) {
    let mut seen = HashSet::new();
    tombstones.retain(|tombstone| {
        !tombstone.id.trim().is_empty() && seen.insert(tombstone.id.clone())
    });
    tombstones.sort_by(|a, b| a.id.cmp(&b.id));
}

fn merge_indexes(indexes: Vec<ChatIndex>) -> Vec<ChatEntry> {
    let tombstones = tombstone_ids(&indexes);

    let mut entries: HashMap<String, ChatEntry> = HashMap::new();
    for index in indexes {
        for e in index.entries {
            if tombstones.contains(&e.id) {
                continue;
            }
            let entry = ChatEntry {
                id: e.id.clone(),
                title: e.title,
                source: e.source,
                created_at: e.created_at,
                updated_at: e.updated_at,
                device_id: index.device_id.clone(),
                device_name: index.device_name.clone(),
                bytes: e.bytes,
                file_id: e.file_id,
            };
            match entries.get(&entry.id) {
                Some(old) if old.updated_at >= entry.updated_at => {}
                _ => {
                    entries.insert(entry.id.clone(), entry);
                }
            }
        }
    }

    let mut out: Vec<ChatEntry> = entries.into_values().collect();
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| b.created_at.cmp(&a.created_at)));
    out
}

fn fmt_time(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        year,
        month,
        day,
        day_seconds / 3600,
        (day_seconds % 3600) / 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + if month <= 2 { 1 } else { 0 }, month as u32, day as u32)
}

fn markdown(conversation: &ChatConversation) -> String {
    let title = if conversation.title.trim().is_empty() {
        "Percakapan"
    } else {
        conversation.title.trim()
    };
    let source = if conversation.source.trim().is_empty() {
        "-"
    } else {
        conversation.source.trim()
    };

    let mut out = String::new();
    out.push_str(&format!("# {title}\n\n"));
    out.push_str(&format!("- Sumber: {source}\n"));
    out.push_str(&format!("- Dibuat: {}\n", fmt_time(conversation.created_at)));
    out.push_str(&format!("- Diperbarui: {}\n", fmt_time(conversation.updated_at)));
    out.push_str(&format!("- Perangkat: {}\n", conversation.device_name));
    out.push_str(&format!("- Pesan: {}\n\n---\n\n", conversation.messages.len()));
    for message in &conversation.messages {
        let who = if message.role == "user" { "Kamu" } else { "AI" };
        out.push_str(&format!("## {who}\n\n{}\n\n---\n\n", message.content.trim_end()));
    }
    out.push_str(&format!("Diekspor dari Zterm pada {}.\n", fmt_time(now_ms())));
    out
}

// MARK: - Perangkat & cache

fn load_device(dir: &Path) -> Result<ChatDevice, CoreError> {
    let path = dir.join("chat-device.json");
    if let Ok(bytes) = std::fs::read(&path) {
        if let Ok(mut device) = serde_json::from_slice::<ChatDevice>(&bytes) {
            if !device.id.trim().is_empty() {
                if device.name.trim().is_empty() {
                    device.name = default_device_name();
                    write_private(&path, &serde_json::to_vec(&device)?)?;
                }
                return Ok(device);
            }
        }
    }
    let device = ChatDevice { id: uuid::Uuid::new_v4().to_string(), name: default_device_name() };
    write_private(&path, &serde_json::to_vec(&device)?)?;
    Ok(device)
}

fn default_device_name() -> String {
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok();
    #[cfg(unix)]
    let name = unix_hostname();
    #[cfg(not(any(windows, unix)))]
    let name: Option<String> = None;

    name.map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Zterm".into())
}

#[cfg(unix)]
fn unix_hostname() -> Option<String> {
    let mut buffer = [0u8; 256];
    let result = unsafe { libc::gethostname(buffer.as_mut_ptr() as *mut libc::c_char, buffer.len()) };
    if result != 0 {
        return std::env::var("HOSTNAME").ok();
    }
    let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    let name = String::from_utf8_lossy(&buffer[..end]).into_owned();
    if name.trim().is_empty() {
        std::env::var("HOSTNAME").ok()
    } else {
        Some(name)
    }
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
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

impl ChatArchive {
    fn read_cache(&self) -> Result<Option<ChatList>, CoreError> {
        let blob = match std::fs::read(&self.cache_path) {
            Ok(blob) => blob,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let Some(json) = open_blob(&self.key, CACHE_MAGIC, &self.device.id, &blob) else {
            let _ = std::fs::remove_file(&self.cache_path);
            return Ok(None);
        };
        let cache: ChatCacheFile = match serde_json::from_slice(&json) {
            Ok(cache) => cache,
            Err(_) => {
                let _ = std::fs::remove_file(&self.cache_path);
                return Ok(None);
            }
        };
        if cache.schema != 1 || cache.device_id != self.device.id {
            return Ok(None);
        }
        Ok(Some(ChatList {
            device_id: self.device.id.clone(),
            entries: cache.entries,
            synced_at: cache.synced_at,
            unreadable: cache.unreadable,
            from_cache: true,
        }))
    }

    fn write_cache(&self, list: &ChatList) -> Result<(), CoreError> {
        let cache = ChatCacheFile {
            schema: 1,
            device_id: self.device.id.clone(),
            synced_at: list.synced_at,
            entries: list.entries.clone(),
            unreadable: list.unreadable,
        };
        let json = serde_json::to_vec(&cache)?;
        let blob = seal_blob(&self.key, CACHE_MAGIC, &self.device.id, &json);
        write_private(&self.cache_path, &blob)?;
        Ok(())
    }

    async fn download(&self, drive: &Drive, file_id: &str) -> Result<Vec<u8>, CoreError> {
        drive.download(file_id).await
    }

    async fn create_archive(
        &self,
        drive: &Drive,
        conversation: &ChatConversation,
        blob: &[u8],
    ) -> Result<String, CoreError> {
        let app = json!({
            "ztermChatArchive": "1",
            "ztermVault": self.tag,
            "ztermDevice": self.device.id,
            "ztermConversation": conversation.id,
        });
        let name = format!("zchat-{}-{}.zjson", self.tag, conversation.id);
        match upload_create(drive, &self.ensure_folder(drive).await?, &name, &app, blob).await {
            Ok(id) => Ok(id),
            Err(CoreError::NotFound) => {
                self.invalidate_folder();
                let folder = self.ensure_folder(drive).await?;
                upload_create(drive, &folder, &name, &app, blob).await
            }
            Err(e) => Err(e),
        }
    }

    async fn load_own_index(&self, drive: &Drive) -> Result<OwnIndex, CoreError> {
        if let Some(own) = self.own_index.lock().unwrap().clone() {
            return Ok(own);
        }

        let metas = self.list_files(drive, "ztermChatIndex").await?;
        let mut candidates: Vec<&DriveFile> = metas
            .iter()
            .filter(|m| {
                m.app_properties.get("ztermVault") == Some(&self.tag)
                    && m.app_properties.get("ztermDevice") == Some(&self.device.id)
            })
            .collect();
        candidates.sort_by(|a, b| b.modified_time.cmp(&a.modified_time));

        for meta in &candidates {
            match self.download(drive, &meta.id).await {
                Ok(blob) => {
                    if let Ok(index) = decode_index(&self.key, &self.device.id, &blob) {
                        let own = OwnIndex { file_id: Some(meta.id.clone()), index };
                        *self.own_index.lock().unwrap() = Some(own.clone());
                        return Ok(own);
                    }
                }
                Err(e @ (CoreError::GoogleAuth | CoreError::GoogleScope)) => return Err(e),
                Err(_) => {}
            }
        }

        let index = self.rebuild_own_index(drive).await?;
        let own = OwnIndex { file_id: None, index };
        *self.own_index.lock().unwrap() = Some(own.clone());
        Ok(own)
    }

    async fn rebuild_own_index(&self, drive: &Drive) -> Result<ChatIndex, CoreError> {
        let mut index = ChatIndex::new(&self.device);
        let metas = self.list_files(drive, "ztermChatArchive").await?;
        for meta in metas {
            if meta.app_properties.get("ztermVault") != Some(&self.tag) {
                continue;
            }
            if meta.app_properties.get("ztermDevice") != Some(&self.device.id) {
                continue;
            }
            let Some(id) = meta.app_properties.get("ztermConversation").cloned() else {
                continue;
            };
            let blob = match self.download(drive, &meta.id).await {
                Ok(blob) => blob,
                Err(e @ (CoreError::GoogleAuth | CoreError::GoogleScope)) => return Err(e),
                Err(_) => continue,
            };
            let conversation = match decode_conversation(&self.key, &id, &blob) {
                Ok(conversation) => conversation,
                Err(_) => continue,
            };
            if conversation.id != id {
                continue;
            }
            index.entries.push(ChatIndexEntry {
                id: id.clone(),
                title: conversation.title,
                source: conversation.source,
                created_at: conversation.created_at,
                updated_at: conversation.updated_at,
                bytes: blob.len() as u64,
                file_id: meta.id,
            });
        }
        index.updated_at = now_ms();
        Ok(index)
    }

    async fn write_own_index(&self, drive: &Drive, own: &mut OwnIndex) -> Result<(), CoreError> {
        own.index.schema = 1;
        own.index.device_id = self.device.id.clone();
        own.index.device_name = self.device.name.clone();
        own.index.updated_at = now_ms();
        compact_tombstones(&mut own.index.tombstones);

        let blob = encode_index(&self.key, &self.device.id, &own.index)?;
        let app = json!({
            "ztermChatIndex": "1",
            "ztermVault": self.tag,
            "ztermDevice": self.device.id,
        });
        let name = format!("zchat-{}-index-{}.zjson", self.tag, self.device.id);
        let result = match own.file_id.clone() {
            Some(file_id) => match upload_update(drive, &file_id, &blob).await {
                Ok(id) => Ok(id),
                Err(CoreError::NotFound) => {
                    let folder = self.ensure_folder(drive).await?;
                    upload_create(drive, &folder, &name, &app, &blob).await
                }
                Err(e) => Err(e),
            },
            None => {
                let folder = self.ensure_folder(drive).await?;
                upload_create(drive, &folder, &name, &app, &blob).await
            }
        };
        own.file_id = Some(result?);
        Ok(())
    }

    async fn ensure_folder(&self, drive: &Drive) -> Result<String, CoreError> {
        if let Some(id) = self.folder_id.lock().unwrap().clone() {
            return Ok(id);
        }
        let q = "mimeType = 'application/vnd.google-apps.folder' and trashed = false \
                 and appProperties has { key='ztermChatFolder' and value='1' }";
        let body = drive
            .send(
                drive
                    .http
                    .get(format!("{}/drive/v3/files", drive.base))
                    .query(&[("q", q), ("fields", "files(id,createdTime)"), ("orderBy", "createdTime")]),
            )
            .await?;
        let value: Value = serde_json::from_slice(&body)?;
        let id = match value["files"].as_array().and_then(|files| files.first()).and_then(|f| f["id"].as_str()) {
            Some(id) => id.to_string(),
            None => {
                let meta = json!({
                    "name": FOLDER_NAME,
                    "mimeType": "application/vnd.google-apps.folder",
                    "appProperties": { "ztermChatFolder": "1" },
                });
                let body = drive
                    .send(
                        drive
                            .http
                            .post(format!("{}/drive/v3/files?fields=id", drive.base))
                            .header("Content-Type", "application/json")
                            .body(meta.to_string()),
                    )
                    .await?;
                parse_id(&body)?
            }
        };
        *self.folder_id.lock().unwrap() = Some(id.clone());
        Ok(id)
    }

    fn invalidate_folder(&self) {
        *self.folder_id.lock().unwrap() = None;
    }

    /// Hapus arsip yang ID percakapannya sudah di-tombstone. Kegagalan di sini
    /// tidak boleh menggagalkan daftar riwayat; arsip akan dicoba lagi nanti.
    async fn cleanup_tombstoned(&self, drive: &Drive, tombstones: &HashSet<String>) {
        if tombstones.is_empty() {
            return;
        }
        let Ok(metas) = self.list_files(drive, "ztermChatArchive").await else {
            return;
        };
        let mut removed = 0usize;
        for meta in metas {
            if meta.app_properties.get("ztermVault") != Some(&self.tag) {
                continue;
            }
            let Some(id) = meta.app_properties.get("ztermConversation") else {
                continue;
            };
            if !tombstones.contains(id) {
                continue;
            }
            if drive.delete(&meta.id).await.is_ok() {
                removed += 1;
            }
            if removed >= CLEANUP_LIMIT {
                break;
            }
        }
    }

    async fn list_files(&self, drive: &Drive, app_key: &str) -> Result<Vec<DriveFile>, CoreError> {
        let q = format!("trashed = false and appProperties has {{ key='{app_key}' and value='1' }}");
        let mut out = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut params = vec![
                ("q", q.as_str()),
                ("fields", "nextPageToken,files(id,name,size,modifiedTime,appProperties)"),
                ("pageSize", "1000"),
            ];
            if let Some(token) = &page_token {
                params.push(("pageToken", token.as_str()));
            }
            let body = drive
                .send(drive.http.get(format!("{}/drive/v3/files", drive.base)).query(&params))
                .await?;
            let page: DrivePage = serde_json::from_slice(&body)?;
            out.extend(page.files);
            match page.next_page_token {
                Some(token) if !token.is_empty() => page_token = Some(token),
                _ => break,
            }
        }
        Ok(out)
    }
}

// MARK: - Google Drive

struct Drive {
    http: reqwest::Client,
    token: String,
    base: String,
}

impl Drive {
    fn new(token: String) -> Result<Self, CoreError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| chat_err(format!("tidak bisa menyiapkan Google Drive: {e}")))?;
        Ok(Self { http, token, base: drive_base() })
    }

    async fn send_raw(&self, request: reqwest::RequestBuilder) -> Result<(u16, HeaderMap, Vec<u8>), CoreError> {
        let mut request = request;
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            // Simpan salinan request sebelum dikirim supaya 429/5xx bisa diulang.
            let next = if attempt < DRIVE_MAX_ATTEMPTS { request.try_clone() } else { None };
            let response = request
                .bearer_auth(&self.token)
                .send()
                .await
                .map_err(|e| chat_err(format!("tidak bisa terhubung ke Google Drive: {e}")))?;
            let status = response.status().as_u16();
            let headers = response.headers().clone();
            let body = response.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
            if (200..300).contains(&status) || status == 308 {
                return Ok((status, headers, body));
            }

            let lower = String::from_utf8_lossy(&body).to_ascii_lowercase();
            let retryable = status == 429
                || (500..600).contains(&status)
                || (status == 403 && is_rate_limited(&lower));
            if retryable {
                if let (Some(next), Some(wait)) = (next, retry_delay(attempt, retry_after(&headers))) {
                    tokio::time::sleep(wait).await;
                    request = next;
                    continue;
                }
            }
            return Err(drive_error(status, &body));
        }
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Vec<u8>, CoreError> {
        Ok(self.send_raw(request).await?.2)
    }

    async fn download(&self, file_id: &str) -> Result<Vec<u8>, CoreError> {
        self.send(self.http.get(format!("{}/drive/v3/files/{}?alt=media", self.base, file_id))).await
    }

    async fn delete(&self, file_id: &str) -> Result<(), CoreError> {
        self.send(self.http.delete(format!("{}/drive/v3/files/{}", self.base, file_id)))
            .await
            .map(|_| ())
    }
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
}

/// `None` berarti jangan ulangi: `Retry-After` terlalu lama atau percobaan habis.
fn retry_delay(attempt: u32, retry_after: Option<Duration>) -> Option<Duration> {
    if let Some(wait) = retry_after {
        return (wait <= DRIVE_RETRY_WAIT_CAP).then_some(wait);
    }
    if attempt >= DRIVE_MAX_ATTEMPTS {
        return None;
    }
    let shift = attempt.saturating_sub(1).min(4);
    let base = DRIVE_RETRY_BASE_MS.saturating_mul(1u64 << shift).min(DRIVE_RETRY_MAX_MS);
    let jitter = (now_ms().max(0) as u64) % 200;
    Some(Duration::from_millis(base + jitter))
}

fn is_rate_limited(lower: &str) -> bool {
    lower.contains("ratelimit")
        || lower.contains("rate limit")
        || lower.contains("too many requests")
}

fn is_storage_full(lower: &str) -> bool {
    lower.contains("storagequota")
        || (lower.contains("storage") && (lower.contains("quota") || lower.contains("exceeded")))
}

fn drive_error(status: u16, body: &[u8]) -> CoreError {
    let text = String::from_utf8_lossy(body);
    let lower = text.to_ascii_lowercase();
    let message = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|value| value["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| text.chars().take(200).collect());
    match status {
        401 => CoreError::GoogleAuth,
        403 if lower.contains("insufficient") || lower.contains("scope") => CoreError::GoogleScope,
        403 if is_storage_full(&lower) => chat_err(
            "Penyimpanan Google Drive penuh. Kosongkan ruang di Google Drive lalu coba lagi.",
        ),
        429 => chat_err(format!("Google Drive sedang sibuk, coba lagi sebentar ({message})")),
        403 if is_rate_limited(&lower) => {
            chat_err(format!("Google Drive sedang sibuk, coba lagi sebentar ({message})"))
        }
        404 => CoreError::NotFound,
        500..=599 => chat_err(format!(
            "Google Drive sedang bermasalah ({status}). Coba lagi beberapa saat."
        )),
        _ => chat_err(format!("Google Drive {status}: {message}")),
    }
}

fn parse_id(body: &[u8]) -> Result<String, CoreError> {
    let value: Value = serde_json::from_slice(body)?;
    value["id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| chat_err("Google Drive tidak mengembalikan id file"))
}

fn multipart(meta: &Value, data: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("zterm-{}", uuid::Uuid::new_v4().simple());
    let mut body = format!(
        "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/related; boundary={boundary}"), body)
}

async fn upload_create(
    drive: &Drive,
    folder: &str,
    name: &str,
    app: &Value,
    blob: &[u8],
) -> Result<String, CoreError> {
    let meta = json!({
        "name": name,
        "parents": [folder],
        "mimeType": "application/octet-stream",
        "description": "Zterm chat - encrypted",
        "appProperties": app,
        "writersCanShare": false,
    });
    if blob.len() as u64 <= SIMPLE_UPLOAD_LIMIT {
        let (content_type, body) = multipart(&meta, blob);
        let out = drive
            .send(
                drive
                    .http
                    .post(format!("{}/upload/drive/v3/files?uploadType=multipart&fields=id", drive.base))
                    .header("Content-Type", content_type)
                    .body(body),
            )
            .await?;
        parse_id(&out)
    } else {
        let out = drive
            .send_raw(
                drive
                    .http
                    .post(format!("{}/upload/drive/v3/files?uploadType=resumable&fields=id", drive.base))
                    .header("Content-Type", "application/json; charset=UTF-8")
                    .header("X-Upload-Content-Type", "application/octet-stream")
                    .header("X-Upload-Content-Length", blob.len().to_string())
                    .body(meta.to_string()),
            )
            .await?;
        let session = out
            .1
            .get("location")
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| chat_err("Google Drive tidak memberi alamat unggah"))?
            .to_string();
        upload_chunks(drive, &session, blob).await
    }
}

async fn upload_update(drive: &Drive, file_id: &str, blob: &[u8]) -> Result<String, CoreError> {
    if blob.len() as u64 <= SIMPLE_UPLOAD_LIMIT {
        let out = drive
            .send(
                drive
                    .http
                    .patch(format!("{}/upload/drive/v3/files/{}?uploadType=media", drive.base, file_id))
                    .header("Content-Type", "application/octet-stream")
                    .body(blob.to_vec()),
            )
            .await?;
        parse_id(&out)
    } else {
        let out = drive
            .send_raw(
                drive
                    .http
                    .patch(format!("{}/upload/drive/v3/files/{}?uploadType=resumable&fields=id", drive.base, file_id))
                    .header("Content-Type", "application/json; charset=UTF-8")
                    .header("X-Upload-Content-Type", "application/octet-stream")
                    .header("X-Upload-Content-Length", blob.len().to_string())
                    .body("{}"),
            )
            .await?;
        let session = out
            .1
            .get("location")
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| chat_err("Google Drive tidak memberi alamat unggah"))?
            .to_string();
        upload_chunks(drive, &session, blob).await
    }
}

async fn upload_chunks(drive: &Drive, session: &str, blob: &[u8]) -> Result<String, CoreError> {
    let total = blob.len() as u64;
    if total == 0 {
        let out = drive
            .send_raw(
                drive
                    .http
                    .put(session)
                    .header("Content-Range", "bytes */0")
                    .body(Vec::new()),
            )
            .await?;
        return parse_id(&out.2);
    }

    let mut sent = 0usize;
    loop {
        let end = (sent + UPLOAD_CHUNK).min(blob.len());
        let chunk = blob[sent..end].to_vec();
        let range = format!("bytes {}-{}/{}", sent, end as u64 - 1, total);
        let out = drive
            .send_raw(
                drive
                    .http
                    .put(session)
                    .header("Content-Range", range)
                    .header("Content-Length", chunk.len().to_string())
                    .body(chunk),
            )
            .await?;
        if out.0 != 308 {
            return parse_id(&out.2);
        }
        sent = end;
        if sent >= blob.len() {
            return Err(chat_err("unggahan Google Drive tidak selesai"));
        }
    }
}

// MARK: - Tes

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str) -> ChatConversation {
        ChatConversation {
            id: id.into(),
            title: "Deploy web".into(),
            source: "web-01".into(),
            created_at: 1_733_000_000_000,
            updated_at: 1_733_000_100_000,
            device_id: "dev-a".into(),
            device_name: "Laptop".into(),
            forked_from: None,
            messages: vec![
                ChatMessage { role: "user".into(), content: "Kenapa nginx 502?".into() },
                ChatMessage { role: "assistant".into(), content: "Cek upstream:\n```\ncurl localhost:3000\n```".into() },
            ],
        }
    }

    #[test]
    fn title_is_short_and_single_line() {
        assert_eq!(chat_title("  halo   dunia \n ini   panjang  ".into()), "halo dunia ini panjang");
        let long = "a".repeat(80);
        assert_eq!(chat_title(long).chars().count(), 61);
        assert!(chat_title("a".repeat(80)).ends_with('…'));
        assert_eq!(chat_title("   ".into()), "");
    }

    #[test]
    fn export_name_is_readable_and_safe() {
        let mut conversation = sample("conv-1");
        conversation.title = "Deploy Web / API (2026)".into();
        let name = chat_export_name(conversation.clone());
        assert_eq!(name, "zterm-chat-20241130-2053-deploy-web-api-2026.md");
        assert!(!name.contains('/') && !name.contains('\\'));
        conversation.title = "???".into();
        assert!(chat_export_name(conversation).ends_with("-percakapan.md"));
    }

    #[test]
    fn archive_round_trip_and_aad_binding() {
        let key: Key = [7u8; 32];
        let conversation = sample("conv-1");
        let blob = encode_conversation(&key, &conversation).unwrap();
        let opened = decode_conversation(&key, "conv-1", &blob).unwrap();
        assert_eq!(opened, conversation);
        assert!(decode_conversation(&key, "conv-2", &blob).is_err());
        assert!(decode_conversation(&[8u8; 32], "conv-1", &blob).is_err());
    }

    #[test]
    fn index_round_trip_and_tombstone_wins() {
        let key: Key = [9u8; 32];
        let device = ChatDevice { id: "dev-a".into(), name: "Laptop".into() };
        let mut a = ChatIndex::new(&device);
        a.entries.push(ChatIndexEntry {
            id: "conv-1".into(),
            title: "Satu".into(),
            source: "web".into(),
            created_at: 1,
            updated_at: 2,
            bytes: 10,
            file_id: "file-1".into(),
        });
        let blob = encode_index(&key, &device.id, &a).unwrap();
        assert_eq!(decode_index(&key, &device.id, &blob).unwrap().entries.len(), 1);
        assert!(decode_index(&key, "dev-b", &blob).is_err());

        let mut b = ChatIndex::new(&ChatDevice { id: "dev-b".into(), name: "PC".into() });
        b.tombstones.push(ChatTombstone { id: "conv-1".into(), deleted_at: 3 });
        assert!(merge_indexes(vec![a, b]).is_empty());
    }

    #[test]
    fn markdown_is_readable() {
        let text = markdown(&sample("conv-1"));
        assert!(text.starts_with("# Deploy web\n"));
        assert!(text.contains("- Sumber: web-01"));
        assert!(text.contains("## Kamu\n\nKenapa nginx 502?"));
        assert!(text.contains("## AI\n\nCek upstream:"));
        assert!(text.contains("Diekspor dari Zterm pada "));
        assert!(!text.contains("api_key"));
    }

    #[test]
    fn time_format_utc() {
        assert_eq!(fmt_time(0), "1970-01-01 00:00 UTC");
        assert_eq!(fmt_time(1_733_000_000_000), "2024-11-30 20:53 UTC");
    }

    #[test]
    fn tombstones_are_deduplicated_and_sorted() {
        let mut tombstones = vec![
            ChatTombstone { id: "b".into(), deleted_at: 2 },
            ChatTombstone { id: "a".into(), deleted_at: 1 },
            ChatTombstone { id: "b".into(), deleted_at: 3 },
            ChatTombstone { id: "  ".into(), deleted_at: 4 },
        ];
        compact_tombstones(&mut tombstones);
        assert_eq!(tombstones.len(), 2);
        assert_eq!(tombstones[0].id, "a");
        assert_eq!(tombstones[1].id, "b");
        assert_eq!(tombstones[1].deleted_at, 2);
    }

    #[test]
    fn retry_delay_honors_retry_after_and_caps() {
        assert_eq!(retry_delay(1, Some(Duration::ZERO)), Some(Duration::ZERO));
        assert!(retry_delay(1, Some(DRIVE_RETRY_WAIT_CAP + Duration::from_secs(1))).is_none());
        assert!(retry_delay(DRIVE_MAX_ATTEMPTS, None).is_none());
        let delay = retry_delay(3, None).unwrap();
        assert!(delay >= Duration::from_millis(1200));
        assert!(delay < Duration::from_millis(1400));
    }

    #[test]
    fn drive_errors_are_actionable() {
        let quota = br#"{"error":{"message":"The user's Drive storage quota has been exceeded."}}"#;
        assert!(drive_error(403, quota).to_string().contains("penuh"));

        let rate = br#"{"error":{"message":"Rate Limit Exceeded"}}"#;
        assert!(drive_error(429, rate).to_string().contains("sibuk"));
        assert!(drive_error(403, rate).to_string().contains("sibuk"));

        let down = br#"{"error":{"message":"Backend Error"}}"#;
        assert!(drive_error(503, down).to_string().contains("bermasalah"));
        assert!(matches!(drive_error(401, b""), CoreError::GoogleAuth));
        assert!(matches!(drive_error(404, b""), CoreError::NotFound));
    }
}
