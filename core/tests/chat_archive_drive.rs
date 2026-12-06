//! Tes arsip chat lewat Google Drive tiruan (`scripts/mock-drive.py`).
//! Mencakup indeks per perangkat, tombstone, fork, cache metadata, Markdown,
//! unggah multipart, dan unggah resumable >4 MB.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::Duration;

use zterm_core::{ChatArchive, ChatConversation, ChatMessage, CoreError, Vault};

struct Mock(Child, String);
impl Drop for Mock {
    fn drop(&mut self) {
        self.0.kill().ok();
    }
}

fn start_mock() -> Mock {
    let port = 19890 + (std::process::id() % 500) as u16;
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts/mock-drive.py");
    let child = Command::new("python3")
        .args([script, "127.0.0.1", &port.to_string()])
        .spawn()
        .expect("python3");
    let base = format!("http://127.0.0.1:{port}");
    for _ in 0..50 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Mock(child, base)
}

fn temp_dir(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("zterm-chat-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().into_owned()
}

/// Suruh server tiruan membalas satu permintaan dengan status tertentu.
fn inject_fault(
    base: &str,
    method: &str,
    path: &str,
    status: u16,
    count: u32,
    retry_after: u32,
    message: &str,
) {
    let addr = base.trim_start_matches("http://");
    let mut stream = TcpStream::connect(addr).unwrap();
    let query = format!(
        "/fault?method={method}&path={path}&status={status}&count={count}&retry_after={retry_after}&message={message}"
    );
    write!(
        stream,
        "POST {query} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(
        response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200"),
        "{response}"
    );
}

fn vault(name: &str) -> (Arc<Vault>, String) {
    let p = std::env::temp_dir().join(format!("zterm-test-chat-{name}-{}.zterm", std::process::id()));
    std::fs::remove_file(&p).ok();
    let p = p.to_string_lossy().into_owned();
    (Vault::create(p.clone(), "rahasia123".into()).unwrap(), p)
}

fn conversation(archive: &ChatArchive, text: &str) -> ChatConversation {
    let mut c = archive.new_conversation("web-01".into());
    c.messages.push(ChatMessage { role: "user".into(), content: text.into() });
    c.messages.push(ChatMessage { role: "assistant".into(), content: "Cek upstream nginx.".into() });
    c
}

fn noisy(len: usize) -> String {
    let mut state = 0x1234_5678u64;
    let mut out = String::with_capacity(len);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let ch = char::from_u32(33 + (state % 90) as u32).unwrap_or('x');
        out.push(ch);
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_flow_over_drive() {
    let mock = start_mock();
    // SAFETY: tes ini satu-satunya di process yang mengubah variabel lingkungan.
    unsafe { std::env::set_var("ZTERM_DRIVE_BASE", &mock.1) };
    let token = "tok-chat@x.com".to_string();

    let (vault, vault_path) = vault("main");
    let dir_a = temp_dir("device-a");
    let dir_b = temp_dir("device-b");
    let a = ChatArchive::new(vault.clone(), dir_a.clone()).unwrap();
    let b = ChatArchive::new(vault.clone(), dir_b.clone()).unwrap();
    assert_ne!(a.device().id, b.device().id);
    assert!(a.cached().is_none());

    // Simpan dari perangkat A; judul otomatis dari pesan pertama.
    let mut first = conversation(&a, "Kenapa nginx 502?");
    let saved = a.save(token.clone(), first.clone(), None).await.unwrap();
    assert!(saved.index_error.is_none(), "{:?}", saved.index_error);
    assert_eq!(saved.entry.title, "Kenapa nginx 502?");
    assert_eq!(saved.entry.device_id, a.device().id);
    assert!(saved.entry.bytes > 0);
    first = a.load(token.clone(), saved.entry.clone()).await.unwrap();
    assert_eq!(first.messages[0].content, "Kenapa nginx 502?");
    assert_eq!(first.messages[1].content, "Cek upstream nginx.");

    let list_a = a.list(token.clone()).await.unwrap();
    assert_eq!(list_a.entries.len(), 1);
    assert!(!list_a.from_cache);
    assert!(a.cached().is_some_and(|c| c.from_cache && c.entries.len() == 1));

    // Perangkat B melihat indeks A, lalu membuka arsip dan membuat fork.
    let list_b = b.list(token.clone()).await.unwrap();
    assert_eq!(list_b.entries.len(), 1);
    let loaded = b.load(token.clone(), list_b.entries[0].clone()).await.unwrap();
    assert_eq!(loaded.title, "Kenapa nginx 502?");
    assert_eq!(loaded.messages.len(), 2);
    let mut fork = b.fork_conversation(loaded.clone());
    fork.messages.push(ChatMessage { role: "assistant".into(), content: "Lanjutan.".into() });
    let fork_saved = b.save(token.clone(), fork, None).await.unwrap();
    assert_eq!(fork_saved.entry.device_id, b.device().id);

    let list_a = a.list(token.clone()).await.unwrap();
    assert_eq!(list_a.entries.len(), 2);

    // Hapus percakapan A dari B: file hilang dan tombstone menang di semua perangkat.
    let keep = list_a.entries.iter().find(|e| e.id != first.id).unwrap().clone();
    let remove = list_a.entries.iter().find(|e| e.id == first.id).unwrap().clone();
    b.delete(token.clone(), remove).await.unwrap();
    let after_a = a.list(token.clone()).await.unwrap();
    assert_eq!(after_a.entries.len(), 1);
    assert_eq!(after_a.entries[0].id, keep.id);
    assert!(matches!(a.load(token.clone(), saved.entry.clone()).await, Err(CoreError::NotFound)));
    let after_b = b.list(token.clone()).await.unwrap();
    assert_eq!(after_b.entries.len(), 1);

    // Simpan yang telat (antrean/in-flight) tidak boleh menghidupkan lagi arsip
    // yang sudah dihapus di perangkat ini.
    let late = b.save(token.clone(), first.clone(), Some(saved.entry.file_id.clone())).await.unwrap();
    assert!(late.deleted);
    assert_eq!(b.list(token.clone()).await.unwrap().entries.len(), 1);
    assert!(matches!(b.load(token.clone(), saved.entry.clone()).await, Err(CoreError::NotFound)));

    // Dua simpan paralel tidak boleh saling menghapus entri indeks.
    let mut c1 = a.new_conversation("race-1".into());
    c1.messages.push(ChatMessage { role: "user".into(), content: "paralel satu".into() });
    let mut c2 = a.new_conversation("race-2".into());
    c2.messages.push(ChatMessage { role: "user".into(), content: "paralel dua".into() });
    let (r1, r2) = tokio::join!(
        a.save(token.clone(), c1.clone(), None),
        a.save(token.clone(), c2.clone(), None)
    );
    let r1 = r1.unwrap();
    let r2 = r2.unwrap();
    assert!(!r1.deleted && !r2.deleted);
    assert!(r1.index_error.is_none(), "{:?}", r1.index_error);
    assert!(r2.index_error.is_none(), "{:?}", r2.index_error);
    let after_race = a.list(token.clone()).await.unwrap();
    assert!(after_race.entries.iter().any(|e| e.id == c1.id));
    assert!(after_race.entries.iter().any(|e| e.id == c2.id));

    // Ekspor Markdown hanya menyentuh disk lokal.
    let md = std::env::temp_dir().join(format!("zterm-chat-{}.md", std::process::id()));
    let current = a.load(token.clone(), keep.clone()).await.unwrap();
    a.export_markdown(current.clone(), md.to_string_lossy().into_owned()).unwrap();
    let text = std::fs::read_to_string(&md).unwrap();
    assert!(text.starts_with("# Kenapa nginx 502?\n"));
    assert!(text.contains("## Kamu"));
    assert!(text.contains("## AI"));
    std::fs::remove_file(&md).ok();

    // Cache bisa dihapus saat logout.
    a.clear_cache().unwrap();
    assert!(a.cached().is_none());

    // Arsip besar >4 MB memakai resumable; update juga resumable.
    let mut large = b.new_conversation("db-01".into());
    large.messages.push(ChatMessage { role: "user".into(), content: noisy(8_500_000) });
    let large_saved = b.save(token.clone(), large, None).await.unwrap();
    assert!(large_saved.entry.bytes > 4 * 1024 * 1024);
    let loaded_large = b.load(token.clone(), large_saved.entry.clone()).await.unwrap();
    assert_eq!(loaded_large.messages[0].content.len(), 8_500_000);

    let mut updated = loaded_large.clone();
    updated.messages.push(ChatMessage { role: "assistant".into(), content: noisy(4_500_000) });
    let update_saved = b.save(token.clone(), updated.clone(), Some(large_saved.entry.file_id.clone())).await.unwrap();
    assert!(update_saved.index_error.is_none(), "{:?}", update_saved.index_error);
    let reloaded = b.load(token.clone(), update_saved.entry.clone()).await.unwrap();
    assert_eq!(reloaded.messages.len(), 2);
    assert_eq!(reloaded.messages[1].content.len(), 4_500_000);

    // 503/429 transien dicoba ulang tanpa kehilangan arsip.
    inject_fault(&mock.1, "POST", "/upload/drive/v3/files", 503, 1, 0, "backend_error");
    let retried = conversation(&a, "Retry 503");
    let retried_saved = a.save(token.clone(), retried, None).await.unwrap();
    assert!(!retried_saved.deleted);
    assert_eq!(
        a.load(token.clone(), retried_saved.entry.clone()).await.unwrap().messages[0].content,
        "Retry 503"
    );

    inject_fault(&mock.1, "POST", "/upload/drive/v3/files", 429, 1, 0, "rate_limit_exceeded");
    let limited = conversation(&a, "Retry 429");
    let limited_saved = a.save(token.clone(), limited, None).await.unwrap();
    assert!(!limited_saved.deleted);
    assert!(a.load(token.clone(), limited_saved.entry).await.is_ok());

    // Kuota Drive penuh tidak diulang dan memberi pesan khusus.
    inject_fault(
        &mock.1,
        "POST",
        "/upload/drive/v3/files",
        403,
        1,
        0,
        "storage_quota_exceeded",
    );
    let quota_error = a.save(token.clone(), conversation(&a, "Kuota"), None).await.unwrap_err();
    assert!(quota_error.to_string().contains("penuh"), "{quota_error}");

    // Perangkat A yang offline sempat mengunggah lagi arsip yang sudah
    // dihapus dari B. Tombstone tetap menang, dan list B membersihkan file yatim.
    let mut revived = first.clone();
    revived.messages.push(ChatMessage {
        role: "assistant".into(),
        content: "Pesan dari perangkat yang terlambat.".into(),
    });
    let revived_saved = a
        .save(token.clone(), revived, Some(saved.entry.file_id.clone()))
        .await
        .unwrap();
    assert!(!revived_saved.deleted, "tombstone perangkat lain tidak boleh menghalangi save A");
    let after_cleanup = b.list(token.clone()).await.unwrap();
    assert!(after_cleanup.entries.iter().all(|e| e.id != saved.entry.id));
    assert!(
        matches!(a.load(token.clone(), revived_saved.entry).await, Err(CoreError::NotFound)),
        "arsip yatim harus dihapus saat list"
    );
    assert!(a.load(token.clone(), keep).await.is_ok(), "arsip aktif tidak boleh ikut terhapus");

    for p in [vault_path] {
        std::fs::remove_file(p).ok();
    }
    std::fs::remove_dir_all(dir_a).ok();
    std::fs::remove_dir_all(dir_b).ok();
}
