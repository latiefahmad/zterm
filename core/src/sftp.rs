//! Klien SFTP: jelajah file server, upload/download (file & folder) dengan progress.

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use russh_sftp::client::{Config, SftpSession};
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::ssh::{self, Client, SshTarget};
use crate::CoreError;

const CHUNK: usize = 256 * 1024;

/// Link lambat tidak boleh memicu timeout palsu. Dengan 8 read paralel
/// (2 MB in-flight) dan timeout 60 detik, unduhan tetap jalan sampai
/// sekitar 34 KB/s — jauh di bawah link yang sebelumnya gagal di 3,4 MB.
/// Pada link 340 KB/s satu batch selesai sekitar 6 detik, masih jauh di
/// bawah batas waktu.
const MAX_CONCURRENT_READS: usize = 8;
const REQUEST_TIMEOUT_SECS: u64 = 60;

/// Jumlah percobaan ulang setelah kegagalan jaringan. Setiap percobaan
/// melanjutkan dari byte terakhir yang sudah tersimpan di `.part`.
const RETRY_ATTEMPTS: u32 = 3;
#[cfg(not(test))]
const RETRY_BASE: Duration = Duration::from_secs(1);
#[cfg(test)]
const RETRY_BASE: Duration = Duration::from_millis(5);
#[cfg(not(test))]
const BACKOFF_MAX: Duration = Duration::from_secs(8);
#[cfg(test)]
const BACKOFF_MAX: Duration = Duration::from_millis(50);

const DIR_MARKER: &str = ".zterm-download.json";

#[derive(Debug, Clone, uniffi::Record)]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    /// Detik sejak epoch (0 jika tidak diketahui).
    pub modified: i64,
    /// Bit izin Unix, mis. 0o755.
    pub permissions: u32,
}

/// Laporan progress transfer — diimplementasikan di Swift / C#.
#[uniffi::export(with_foreign)]
pub trait TransferProgress: Send + Sync {
    /// `done` dan `total` dalam byte (total seluruh file dalam folder).
    fn on_progress(&self, done: u64, total: u64, current_file: String);
    /// Kembalikan `true` untuk membatalkan transfer.
    fn is_cancelled(&self) -> bool;
}

#[derive(uniffi::Object)]
pub struct SftpClient {
    sftp: SftpSession,
    handle: Mutex<Option<russh::client::Handle<Client>>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PartMeta {
    remote: String,
    size: u64,
    mtime: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct DirMarker {
    remote: String,
}

fn err(e: impl std::fmt::Display) -> CoreError {
    CoreError::Ssh { msg: e.to_string() }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

fn mtime_of(mtime: Option<u32>) -> i64 {
    mtime.map(i64::from).unwrap_or(0)
}

/// Folder yang volume-nya perlu diperiksa: folder itu sendiri, atau folder
/// induk kalau `path` adalah file yang belum dibuat.
fn volume_dir(path: &Path) -> &Path {
    if path.is_dir() {
        return path;
    }
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Ruang bebas di volume tujuan. `None` berarti tidak bisa dibaca (mis.
/// filesystem jaringan); unduhan tetap dicoba dan kegagalan tulis yang
/// sebenarnya akan dilaporkan.
#[cfg(unix)]
fn available_space(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;

    let dir = volume_dir(path);
    let c_path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c_path` adalah path NUL-terminated dan `stat` bisa ditulis.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } == 0 {
        let block = if stat.f_frsize != 0 { stat.f_frsize } else { stat.f_bsize };
        Some((stat.f_bavail as u64).saturating_mul(block as u64))
    } else {
        None
    }
}

#[cfg(windows)]
fn available_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let mut wide: Vec<u16> = volume_dir(path).as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free = 0u64;
    // SAFETY: `wide` NUL-terminated dan pointer output valid.
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}

#[cfg(not(any(unix, windows)))]
fn available_space(_path: &Path) -> Option<u64> {
    None
}

fn space_error(needed: u64, free: u64) -> Option<CoreError> {
    (needed > free).then(|| CoreError::Io {
        msg: format!("Ruang disk tidak cukup: butuh {needed} byte, tersedia {free} byte"),
    })
}

/// Cegah unduhan mengisi disk sampai penuh. Kalau ruang tidak diketahui,
/// biarkan percobaan tulis yang menentukan.
fn ensure_space(path: &Path, needed: u64) -> Result<(), CoreError> {
    if needed == 0 {
        return Ok(());
    }
    let Some(free) = available_space(path) else {
        return Ok(());
    };
    match space_error(needed, free) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Cocokkan metadata remote dengan yang dipakai saat unduhan dimulai.
/// Sebagian server tidak melaporkan size/mtime pada fstat; field yang
/// tidak tersedia dilewati, bukan dianggap berubah.
fn same_remote(size: Option<u64>, mtime: Option<u32>, expected_size: u64, expected_mtime: i64) -> bool {
    size.is_none_or(|s| s == expected_size)
        && (expected_mtime == 0 || mtime.is_none_or(|m| i64::from(m) == expected_mtime))
}

/// File kerja sementara di samping file tujuan: `.nama.ext.part`.
fn part_path(final_path: &Path) -> PathBuf {
    let name = final_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".into());
    final_path.with_file_name(format!(".{name}.part"))
}

fn part_meta_path(part: &Path) -> PathBuf {
    let name = part
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "part".into());
    part.with_file_name(format!("{name}.json"))
}

fn dir_marker_path(dir: &Path) -> PathBuf {
    dir.join(DIR_MARKER)
}

async fn read_part_meta(path: &Path) -> Option<PartMeta> {
    let bytes = tokio::fs::read(path).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn read_dir_marker(path: &Path) -> Option<DirMarker> {
    let bytes = tokio::fs::read(path).await.ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn write_dir_marker(path: &Path, remote: &str) -> Result<(), CoreError> {
    let marker = DirMarker { remote: remote.to_string() };
    let bytes = serde_json::to_vec(&marker).map_err(|e| CoreError::Io {
        msg: format!("Gagal menyimpan penanda folder: {e}"),
    })?;
    tokio::fs::write(path, bytes).await?;
    Ok(())
}

async fn discard_part(part: &Path, meta_path: &Path) {
    let _ = tokio::fs::remove_file(part).await;
    let _ = tokio::fs::remove_file(meta_path).await;
}

/// Error yang berarti `.part` sudah tidak valid dan harus dibuang.
fn is_remote_changed(e: &CoreError) -> bool {
    matches!(e, CoreError::Io { msg }
        if msg.contains("File di server berubah") || msg.contains("File parsial lebih besar"))
}

/// Tidur sambil tetap mengecek pembatalan, supaya tombol Batal responsif
/// bahkan saat menunggu backoff.
async fn sleep_cancellable(delay: Duration, progress: &dyn TransferProgress) -> bool {
    let mut left = delay.as_millis() as u64;
    while left > 0 {
        if progress.is_cancelled() { return true; }
        let step = left.min(100);
        tokio::time::sleep(Duration::from_millis(step)).await;
        left -= step;
    }
    progress.is_cancelled()
}

#[uniffi::export(async_runtime = "tokio")]
impl SftpClient {
    /// Buka koneksi SSH lalu subsistem SFTP.
    #[uniffi::constructor]
    pub async fn connect(target: SshTarget) -> Result<Arc<Self>, CoreError> {
        let handle = ssh::connect(&target).await?;
        let channel = handle.channel_open_session().await.map_err(err)?;
        channel.request_subsystem(true, "sftp").await.map_err(err)?;
        let sftp = SftpSession::new_with_config(
            channel.into_stream(),
            Config {
                max_concurrent_reads: MAX_CONCURRENT_READS,
                request_timeout_secs: REQUEST_TIMEOUT_SECS,
                ..Default::default()
            },
        )
        .await
        .map_err(err)?;
        Ok(Arc::new(Self { sftp, handle: Mutex::new(Some(handle)) }))
    }

    /// Folder awal (home user di server).
    pub async fn home(&self) -> Result<String, CoreError> {
        self.sftp.canonicalize(".").await.map_err(err)
    }

    pub async fn canonicalize(&self, path: String) -> Result<String, CoreError> {
        self.sftp.canonicalize(path).await.map_err(err)
    }

    /// Isi folder: folder dulu, lalu file, urut nama.
    pub async fn list(&self, path: String) -> Result<Vec<RemoteEntry>, CoreError> {
        let dir = self.sftp.read_dir(path.clone()).await.map_err(err)?;
        let mut out: Vec<RemoteEntry> = dir
            .filter(|e| e.file_name() != "." && e.file_name() != "..")
            .map(|e| {
                let m = e.metadata();
                let name = e.file_name();
                RemoteEntry {
                    path: join(&path, &name),
                    is_dir: m.is_dir(),
                    is_symlink: m.is_symlink(),
                    size: m.size.unwrap_or(0),
                    modified: m.mtime.map(i64::from).unwrap_or(0),
                    permissions: m.permissions.unwrap_or(0) & 0o7777,
                    name,
                }
            })
            .collect();
        out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(out)
    }

    pub async fn mkdir(&self, path: String) -> Result<(), CoreError> {
        self.sftp.create_dir(path).await.map_err(err)
    }

    pub async fn rename(&self, from: String, to: String) -> Result<(), CoreError> {
        self.sftp.rename(from, to).await.map_err(err)
    }

    pub async fn chmod(&self, path: String, mode: u32) -> Result<(), CoreError> {
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(mode & 0o7777);
        self.sftp.set_metadata(path, attrs).await.map_err(err)
    }

    /// Hapus file atau folder (beserta isinya).
    pub async fn remove(&self, path: String) -> Result<(), CoreError> {
        let meta = self.sftp.metadata(path.clone()).await.map_err(err)?;
        if meta.is_dir() {
            for e in self.list(path.clone()).await? {
                Box::pin(self.remove(e.path)).await?;
            }
            self.sftp.remove_dir(path).await.map_err(err)
        } else {
            self.sftp.remove_file(path).await.map_err(err)
        }
    }

    /// Download file atau folder `remote` ke folder lokal `local_dir`.
    ///
    /// File ditulis ke `.nama.part` dan baru di-rename ke nama final setelah
    /// ukurannya cocok dengan file di server. Kalau koneksi putus atau
    /// dibatalkan, `.part` disimpan sehingga unduhan berikutnya melanjutkan
    /// dari byte terakhir.
    pub async fn download(&self, remote: String, local_dir: String, progress: Arc<dyn TransferProgress>) -> Result<(), CoreError> {
        if progress.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let meta = self.sftp.metadata(remote.clone()).await.map_err(err)?;
        let name = Path::new(&remote).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or("download".into());

        if meta.is_dir() {
            return self.download_dir(&remote, &local_dir, &name, &progress).await;
        }

        let size = meta.size.ok_or_else(|| CoreError::Io {
            msg: format!("Server tidak melaporkan ukuran {name}; unduhan tidak bisa diverifikasi"),
        })?;
        // Jangan pilih nama unik di awal: `.part` harus tetap `.nama.part`
        // supaya UI bisa menemukan dan menghapus file parsial. Kalau nama
        // final sudah dipakai, `finalize_part` yang memilih nama unik.
        let target = PathBuf::from(&local_dir).join(&name);
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        progress.on_progress(0, size, name.clone());
        self.download_file(&remote, &target, size, mtime_of(meta.mtime), 0, size, &progress, &name).await?;
        progress.on_progress(size, size, name);
        Ok(())
    }

    /// Upload file atau folder lokal ke folder server `remote_dir`.
    pub async fn upload(&self, local: String, remote_dir: String, progress: Arc<dyn TransferProgress>) -> Result<(), CoreError> {
        let lpath = PathBuf::from(&local);
        let name = lpath.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or("upload".into());
        let target = join(&remote_dir, &name);
        let is_dir = tokio::fs::metadata(&lpath).await?.is_dir();

        let mut files: Vec<(PathBuf, String, u64)> = vec![];
        let mut dirs: Vec<String> = vec![];
        if is_dir {
            dirs.push(target.clone());
            walk_local(&lpath, &target, &mut files, &mut dirs)?;
        } else {
            files.push((lpath.clone(), target.clone(), std::fs::metadata(&lpath)?.len()));
        }
        for d in &dirs {
            // abaikan error "sudah ada"
            let _ = self.sftp.create_dir(d.clone()).await;
        }
        let total: u64 = files.iter().map(|f| f.2).sum();
        let mut done = 0u64;
        progress.on_progress(0, total, name.clone());

        for (lp, rp, _) in files {
            let mut src = tokio::fs::File::open(&lp).await?;
            let mut dst = self
                .sftp
                .open_with_flags(rp.clone(), OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE)
                .await
                .map_err(err)?;
            let mut buf = vec![0u8; CHUNK];
            let fname = lp.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            loop {
                if progress.is_cancelled() {
                    drop(dst);
                    let _ = self.sftp.remove_file(rp.clone()).await;
                    return Err(CoreError::Cancelled);
                }
                let n = src.read(&mut buf).await?;
                if n == 0 { break; }
                dst.write_all(&buf[..n]).await?;
                done += n as u64;
                progress.on_progress(done, total, fname.clone());
            }
            dst.flush().await?;
            dst.shutdown().await?;
            // Pertahankan izin eksekusi file lokal
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(m) = std::fs::metadata(&lp) {
                    let _ = self.chmod(rp.clone(), m.permissions().mode()).await;
                }
            }
        }
        progress.on_progress(total, total, name);
        Ok(())
    }

    /// Info satu file/folder (untuk mendeteksi file berubah di server sebelum menyimpan).
    pub async fn stat(&self, path: String) -> Result<RemoteEntry, CoreError> {
        let m = self.sftp.metadata(path.clone()).await.map_err(err)?;
        let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
        Ok(RemoteEntry {
            name,
            is_dir: m.is_dir(),
            is_symlink: m.is_symlink(),
            size: m.size.unwrap_or(0),
            modified: m.mtime.map(i64::from).unwrap_or(0),
            permissions: m.permissions.unwrap_or(0) & 0o7777,
            path,
        })
    }

    /// Baca isi file (editor teks bawaan). Gagal jika lebih besar dari `max_bytes`.
    pub async fn read_file(&self, path: String, max_bytes: u64) -> Result<Vec<u8>, CoreError> {
        let meta = self.sftp.metadata(path.clone()).await.map_err(err)?;
        let size = meta.size.unwrap_or(0);
        if size > max_bytes {
            return Err(CoreError::Io { msg: format!("file terlalu besar untuk editor ({size} byte, maks {max_bytes})") });
        }
        let f = self.sftp.open(path).await.map_err(err)?;
        let mut out = Vec::with_capacity(size as usize);
        // Jangan percaya ukuran dari server: baca maksimal max_bytes + 1
        // supaya file raksasa tidak menghabiskan memori editor.
        let mut limited = f.take(max_bytes.saturating_add(1));
        limited.read_to_end(&mut out).await?;
        if out.len() as u64 > max_bytes {
            return Err(CoreError::Io { msg: format!("file terlalu besar untuk editor (maks {max_bytes} byte)") });
        }
        if meta.size.is_some() && out.len() as u64 != size {
            return Err(CoreError::Io { msg: format!("Gagal membaca file: {} dari {size} byte", out.len()) });
        }
        Ok(out)
    }

    /// Tulis ulang isi file di server (izin file tetap). File baru dibuat jika belum ada.
    pub async fn write_file(&self, path: String, data: Vec<u8>) -> Result<(), CoreError> {
        let mut f = self
            .sftp
            .open_with_flags(path, OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE)
            .await
            .map_err(err)?;
        for chunk in data.chunks(CHUNK) {
            f.write_all(chunk).await?;
        }
        f.flush().await?;
        f.shutdown().await?;
        Ok(())
    }

    /// Salin satu file server ke path lokal persis (untuk "Buka dengan" aplikasi lain).
    pub async fn download_file_to(&self, remote: String, local_path: String) -> Result<(), CoreError> {
        let meta = self.sftp.metadata(remote.clone()).await.map_err(err)?;
        let expected = meta.size;
        let target = PathBuf::from(&local_path);
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let part = part_path(&target);

        let result: Result<(), CoreError> = async {
            if let Some(size) = expected {
                ensure_space(&target, size)?;
            }
            let mut src = self.sftp.open(remote).await.map_err(err)?;
            let mut dst = tokio::fs::File::create(&part).await?;
            let mut buf = vec![0u8; CHUNK];
            let mut written = 0u64;
            loop {
                let n = src.read(&mut buf).await.map_err(err)?;
                if n == 0 { break; }
                dst.write_all(&buf[..n]).await?;
                written += n as u64;
            }
            dst.flush().await?;
            drop(dst);

            if let Some(size) = expected {
                if written != size {
                    return Err(CoreError::Ssh {
                        msg: format!("Unduhan terputus: {written} dari {size} byte"),
                    });
                }
            }

            // Path tujuan persis: ganti file lama hanya setelah unduhan utuh.
            if tokio::fs::metadata(&target).await.is_ok() {
                tokio::fs::remove_file(&target).await?;
            }
            tokio::fs::rename(&part, &target).await?;
            Ok(())
        }
        .await;

        if result.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        result
    }

    /// Unggah satu file lokal ke path server persis, menimpa isinya (izin file di server tetap).
    pub async fn upload_file_to(&self, local_path: String, remote: String) -> Result<(), CoreError> {
        let mut src = tokio::fs::File::open(&local_path).await?;
        let mut dst = self
            .sftp
            .open_with_flags(remote, OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE)
            .await
            .map_err(err)?;
        tokio::io::copy(&mut src, &mut dst).await?;
        dst.flush().await?;
        dst.shutdown().await?;
        Ok(())
    }

    /// Tutup sesi SFTP dan koneksi SSH.
    pub async fn close(&self) {
        let _ = self.sftp.close().await;
        if let Some(h) = self.handle.lock().await.take() {
            let _ = h.disconnect(russh::Disconnect::ByApplication, "", "en").await;
        }
    }
}

impl SftpClient {
    /// Download satu folder. Folder tujuan dipakai ulang kalau punya penanda
    /// milik Zterm, sehingga file yang sudah selesai tidak diunduh lagi.
    async fn download_dir(
        &self,
        remote: &str,
        local_dir: &str,
        name: &str,
        progress: &Arc<dyn TransferProgress>,
    ) -> Result<(), CoreError> {
        let candidate = PathBuf::from(local_dir).join(name);
        let marker = dir_marker_path(&candidate);
        let is_dir = tokio::fs::metadata(&candidate).await.map(|m| m.is_dir()).unwrap_or(false);
        let owned = is_dir && read_dir_marker(&marker).await.is_some_and(|m| m.remote == remote);
        let target = if owned { candidate } else { unique_local(&candidate, true) };

        tokio::fs::create_dir_all(&target).await?;
        if !owned {
            write_dir_marker(&marker, remote).await?;
        }

        let mut files = Vec::new();
        self.walk_remote(remote, &target, &mut files).await?;
        let total: u64 = files.iter().map(|f| f.2).sum();
        let mut done = 0u64;
        progress.on_progress(0, total, name.to_string());

        for (rpath, lpath, size, mtime) in files {
            if let Some(parent) = lpath.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let fname = Path::new(&rpath).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let existing = tokio::fs::metadata(&lpath).await.ok().filter(|m| m.is_file()).map(|m| m.len());

            if owned {
                if existing == Some(size) {
                    done += size;
                    progress.on_progress(done, total, fname);
                    continue;
                }
                if existing.is_some() {
                    // File sisa percobaan lama dengan ukuran salah; folder ini milik kita.
                    let _ = tokio::fs::remove_file(&lpath).await;
                }
            }

            self.download_file(&rpath, &lpath, size, mtime, done, total, progress, &fname).await?;
            done += size;
        }

        let _ = tokio::fs::remove_file(&marker).await;
        progress.on_progress(total, total, name.to_string());
        Ok(())
    }

    /// Download satu file dengan resume, verifikasi ukuran, retry, dan rename atomik.
    async fn download_file(
        &self,
        remote: &str,
        final_path: &Path,
        size: u64,
        mtime: i64,
        done_base: u64,
        total: u64,
        progress: &Arc<dyn TransferProgress>,
        name: &str,
    ) -> Result<(), CoreError> {
        if progress.is_cancelled() {
            return Err(CoreError::Cancelled);
        }

        let part = part_path(final_path);
        let meta_path = part_meta_path(&part);
        if let Some(parent) = part.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let mut offset = self.prepare_part(&part, &meta_path, remote, size, mtime).await?;
        if let Err(e) = ensure_space(final_path, size.saturating_sub(offset)) {
            // Jangan tinggalkan `.part` kosong saat disk sudah penuh;
            // parsial yang sudah berisi tetap disimpan untuk resume.
            if offset == 0 {
                discard_part(&part, &meta_path).await;
            }
            return Err(e);
        }
        let mut attempt = 0u32;

        if offset < size {
            loop {
                progress.on_progress(done_base + offset, total, name.to_string());
                let result = self
                    .download_range(remote, &part, size, mtime, done_base, total, progress, name)
                    .await;

                let retry_error = match result {
                    Ok(()) => {
                        let local_size = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
                        if local_size == size {
                            break;
                        }
                        if local_size > size {
                            discard_part(&part, &meta_path).await;
                            return Err(CoreError::Io {
                                msg: format!("File di server berubah: ukuran lokal {local_size} > {size} byte"),
                            });
                        }
                        CoreError::Ssh { msg: format!("Unduhan terputus: {local_size} dari {size} byte") }
                    }
                    Err(e) => {
                        if matches!(&e, CoreError::Cancelled) {
                            return Err(e);
                        }
                        if !matches!(&e, CoreError::Ssh { .. }) {
                            if is_remote_changed(&e) {
                                discard_part(&part, &meta_path).await;
                            } else {
                                self.cleanup_failed_part(remote, size, mtime, &part, &meta_path).await;
                            }
                            return Err(e);
                        }
                        e
                    }
                };

                if attempt >= RETRY_ATTEMPTS {
                    self.cleanup_failed_part(remote, size, mtime, &part, &meta_path).await;
                    return Err(retry_error);
                }
                attempt += 1;
                let delay = (RETRY_BASE * (1u32 << attempt)).min(BACKOFF_MAX);
                eprintln!("sftp: mulai ulang {attempt}/{RETRY_ATTEMPTS} untuk {remote} setelah {delay:?}: {retry_error}");
                if sleep_cancellable(delay, progress.as_ref()).await {
                    return Err(CoreError::Cancelled);
                }
                offset = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
                if offset > size {
                    discard_part(&part, &meta_path).await;
                    offset = 0;
                    self.write_part_meta(&meta_path, remote, size, mtime).await?;
                }
            }
        } else {
            progress.on_progress(done_base + offset, total, name.to_string());
        }

        let local_size = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);
        if local_size != size {
            return Err(CoreError::Io { msg: format!("Unduhan terputus: {local_size} dari {size} byte") });
        }

        let after = self.sftp.metadata(remote.to_string()).await.map_err(err)?;
        if !same_remote(after.size, after.mtime, size, mtime) {
            discard_part(&part, &meta_path).await;
            return Err(CoreError::Io {
                msg: "File di server berubah selama unduhan; file parsial dihapus".into(),
            });
        }

        finalize_part(&part, final_path).await?;
        let _ = tokio::fs::remove_file(&meta_path).await;
        progress.on_progress(done_base + size, total, name.to_string());
        Ok(())
    }

    /// Baca dari offset yang sudah ada di `.part`, lalu tulis sebagai append.
    async fn download_range(
        &self,
        remote: &str,
        part: &Path,
        size: u64,
        mtime: i64,
        done_base: u64,
        total: u64,
        progress: &Arc<dyn TransferProgress>,
        name: &str,
    ) -> Result<(), CoreError> {
        let mut src = self.sftp.open(remote.to_string()).await.map_err(err)?;
        let meta = src.metadata().await.map_err(err)?;
        if !same_remote(meta.size, meta.mtime, size, mtime) {
            return Err(CoreError::Io { msg: "File di server berubah selama unduhan".into() });
        }

        let mut dst = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(part)
            .await?;
        let actual = dst.metadata().await?.len();
        if actual > size {
            return Err(CoreError::Io {
                msg: format!("File parsial lebih besar dari file server ({actual} > {size} byte)"),
            });
        }
        src.seek(SeekFrom::Start(actual)).await.map_err(err)?;

        let mut done = done_base + actual;
        progress.on_progress(done, total, name.to_string());
        let mut buf = vec![0u8; CHUNK];
        loop {
            if progress.is_cancelled() {
                dst.flush().await?;
                return Err(CoreError::Cancelled);
            }
            let n = src.read(&mut buf).await.map_err(err)?;
            if n == 0 { break; }
            dst.write_all(&buf[..n]).await?;
            done += n as u64;
            progress.on_progress(done, total, name.to_string());
        }
        dst.flush().await?;
        Ok(())
    }

    /// Tentukan offset resume. `.part` hanya dipakai kalau sidecar-nya cocok
    /// dengan file remote (path, ukuran, mtime).
    async fn prepare_part(
        &self,
        part: &Path,
        meta_path: &Path,
        remote: &str,
        size: u64,
        mtime: i64,
    ) -> Result<u64, CoreError> {
        let part_len = match tokio::fs::metadata(part).await {
            Ok(m) if m.is_file() => m.len(),
            Ok(_) => {
                let _ = tokio::fs::remove_dir_all(part).await;
                0
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        };

        let sidecar = read_part_meta(meta_path).await;
        let resumable = part_len > 0
            && part_len <= size
            && sidecar.as_ref().is_some_and(|m| {
                m.remote == remote && m.size == size && (mtime == 0 || m.mtime == mtime)
            });
        if resumable {
            return Ok(part_len);
        }

        if part_len > 0 {
            let _ = tokio::fs::remove_file(part).await;
        }
        let _ = tokio::fs::remove_file(meta_path).await;
        tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(part)
            .await?;
        self.write_part_meta(meta_path, remote, size, mtime).await?;
        Ok(0)
    }

    async fn write_part_meta(&self, path: &Path, remote: &str, size: u64, mtime: i64) -> Result<(), CoreError> {
        let meta = PartMeta { remote: remote.to_string(), size, mtime };
        let bytes = serde_json::to_vec(&meta).map_err(|e| CoreError::Io {
            msg: format!("Gagal menyimpan metadata unduhan: {e}"),
        })?;
        tokio::fs::write(path, bytes).await?;
        Ok(())
    }

    /// Kalau file remote berubah, `.part` sudah tidak berguna. Kalau hanya
    /// jaringan yang putus, `.part` sengaja disimpan untuk resume.
    async fn cleanup_failed_part(&self, remote: &str, size: u64, mtime: i64, part: &Path, meta_path: &Path) {
        let changed = match self.sftp.metadata(remote.to_string()).await {
            Ok(m) => !same_remote(m.size, m.mtime, size, mtime),
            Err(_) => false,
        };
        let too_big = tokio::fs::metadata(part).await.map(|m| m.len() > size).unwrap_or(false);
        if changed || too_big {
            discard_part(part, meta_path).await;
        }
    }

    async fn walk_remote(&self, dir: &str, local: &Path, out: &mut Vec<(String, PathBuf, u64, i64)>) -> Result<(), CoreError> {
        for e in self.list(dir.to_string()).await? {
            let lp = local.join(&e.name);
            if e.is_dir {
                Box::pin(self.walk_remote(&e.path, &lp, out)).await?;
            } else {
                // Sebagian server tidak mengirim size/mtime di readdir.
                // Ambil dari stat supaya file tidak dianggap kosong.
                let (size, mtime) = if e.size == 0 || e.modified == 0 {
                    let m = self.stat(e.path.clone()).await?;
                    (m.size, m.modified)
                } else {
                    (e.size, e.modified)
                };
                out.push((e.path, lp, size, mtime));
            }
        }
        Ok(())
    }
}

/// Rename `.part` ke nama final. Kalau nama final sudah muncul, pakai nama unik.
async fn finalize_part(part: &Path, final_path: &Path) -> Result<(), CoreError> {
    let mut dest = final_path.to_path_buf();
    if tokio::fs::metadata(&dest).await.is_ok() {
        dest = unique_local(&dest, false);
    }
    match tokio::fs::rename(part, &dest).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let next = unique_local(&dest, false);
            tokio::fs::rename(part, &next).await?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn walk_local(dir: &Path, remote: &str, files: &mut Vec<(PathBuf, String, u64)>, dirs: &mut Vec<String>) -> Result<(), CoreError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".DS_Store" || name == DIR_MARKER { continue; }
        // Jangan unggah file kerja unduhan kita sendiri.
        if name.starts_with('.') && (name.ends_with(".part") || name.ends_with(".part.json")) { continue; }
        let rp = join(remote, &name);
        let ft = entry.file_type()?;
        if ft.is_dir() {
            dirs.push(rp.clone());
            walk_local(&entry.path(), &rp, files, dirs)?;
        } else if ft.is_file() {
            files.push((entry.path(), rp, entry.metadata()?.len()));
        }
    }
    Ok(())
}

/// Hindari menimpa file lokal: "nama (1).ext".
fn unique_local(path: &Path, _is_dir: bool) -> PathBuf {
    if !path.exists() { return path.to_path_buf(); }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for i in 1.. {
        let p = path.with_file_name(format!("{stem} ({i}){ext}"));
        if !p.exists() { return p; }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Mutex as StdMutex;

    use russh_sftp::protocol::{Attrs, Data, Handle, Status, StatusCode};
    use russh_sftp::server::Handler as ServerHandler;

    #[test]
    fn part_names_are_next_to_final_file() {
        let final_path = Path::new("file.zip");
        let part = part_path(final_path);
        assert_eq!(part, PathBuf::from(".file.zip.part"));
        assert_eq!(part_meta_path(&part), PathBuf::from(".file.zip.part.json"));
    }

    #[test]
    fn space_check_only_rejects_short_space() {
        assert!(space_error(101, 100).is_some());
        assert!(space_error(100, 100).is_none());
        assert!(space_error(0, 0).is_none());
    }

    #[test]
    fn ensure_space_reads_the_volume() {
        let dir = std::env::temp_dir();
        if available_space(&dir).is_none() {
            return; // filesystem tanpa info ruang bebas
        }
        assert!(ensure_space(&dir, 1).is_ok());
        assert!(ensure_space(&dir, u64::MAX).is_err());
    }

    #[test]
    fn part_meta_roundtrip() {
        let meta = PartMeta { remote: "/tmp/file.zip".into(), size: 24, mtime: 100 };
        let bytes = serde_json::to_vec(&meta).unwrap();
        let back: PartMeta = serde_json::from_slice(&bytes).unwrap();
        assert_eq!((back.remote.as_str(), back.size, back.mtime), ("/tmp/file.zip", 24, 100));
    }

    #[test]
    fn mtime_zero_does_not_block_resume() {
        assert!(same_remote(Some(10), None, 10, 0));
        assert!(same_remote(Some(10), Some(5), 10, 5));
        assert!(!same_remote(Some(10), Some(6), 10, 5));
        assert!(!same_remote(Some(11), None, 10, 0));
        assert!(same_remote(None, None, 10, 0));
    }

    #[test]
    fn timeout_has_headroom_for_slow_links() {
        // Kasus laporan: 340 KB/s. Semua read dalam satu batch dikirim
        // hampir bersamaan, jadi request terakhir menunggu seluruh batch.
        // Nilai lama (16 read × 256 KiB, timeout 10 dtk) butuh ~12 dtk.
        const SLOW_LINK_BYTES_PER_SEC: f64 = 340.0 * 1024.0;
        let worst_wait = (MAX_CONCURRENT_READS * CHUNK) as f64 / SLOW_LINK_BYTES_PER_SEC;
        assert!(
            worst_wait < REQUEST_TIMEOUT_SECS as f64 / 2.0,
            "batch butuh {worst_wait:.1} dtk, timeout {REQUEST_TIMEOUT_SECS} dtk"
        );
    }

    // ---- Server SFTP in-process untuk menguji timeout, EOF, dan resume ----

    struct P {
        last: AtomicU64,
        cancel: AtomicBool,
        cancel_at: Option<u64>,
    }

    impl P {
        fn new() -> Self {
            Self { last: AtomicU64::new(0), cancel: AtomicBool::new(false), cancel_at: None }
        }

        fn cancel_at(n: u64) -> Self {
            Self { cancel_at: Some(n), ..Self::new() }
        }
    }

    impl TransferProgress for P {
        fn on_progress(&self, done: u64, _total: u64, _f: String) {
            self.last.store(done, Ordering::SeqCst);
        }

        fn is_cancelled(&self) -> bool {
            self.cancel.load(Ordering::SeqCst)
                || self.cancel_at.is_some_and(|n| self.last.load(Ordering::SeqCst) >= n)
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("zterm-sftp-{tag}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    struct MockConfig {
        path: String,
        data: Arc<Vec<u8>>,
        mtime: u32,
        read_delay: Duration,
        slow_reads: usize,
        slow_delay: Option<Duration>,
        truncate_at: Option<usize>,
        truncate_first_open_only: bool,
        change_after_reads: Option<usize>,
        size_bump: u64,
    }

    impl MockConfig {
        fn new(path: &str, data: Vec<u8>, mtime: u32) -> Self {
            Self {
                path: path.into(),
                data: Arc::new(data),
                mtime,
                read_delay: Duration::ZERO,
                slow_reads: 0,
                slow_delay: None,
                truncate_at: None,
                truncate_first_open_only: true,
                change_after_reads: None,
                size_bump: 0,
            }
        }
    }

    struct MockSftp {
        cfg: MockConfig,
        opens: usize,
        reads_done: usize,
        reported_size: u64,
        reads: Arc<StdMutex<Vec<(u64, u32)>>>,
    }

    impl MockSftp {
        fn new(cfg: MockConfig, reads: Arc<StdMutex<Vec<(u64, u32)>>>) -> Self {
            let reported_size = cfg.data.len() as u64;
            Self { cfg, opens: 0, reads_done: 0, reported_size, reads }
        }

        fn attrs(&self) -> FileAttributes {
            FileAttributes {
                size: Some(self.reported_size),
                permissions: Some(0o100644),
                mtime: Some(self.cfg.mtime),
                ..Default::default()
            }
        }
    }

    impl ServerHandler for MockSftp {
        type Error = StatusCode;

        fn unimplemented(&self) -> Self::Error {
            StatusCode::OpUnsupported
        }

        async fn open(
            &mut self,
            id: u32,
            filename: String,
            _pflags: OpenFlags,
            _attrs: FileAttributes,
        ) -> Result<Handle, Self::Error> {
            if filename != self.cfg.path {
                return Err(StatusCode::NoSuchFile);
            }
            self.opens += 1;
            Ok(Handle { id, handle: filename })
        }

        async fn close(&mut self, id: u32, _handle: String) -> Result<Status, Self::Error> {
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: "Ok".into(),
                language_tag: "en".into(),
            })
        }

        async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
            if path != self.cfg.path {
                return Err(StatusCode::NoSuchFile);
            }
            Ok(Attrs { id, attrs: self.attrs() })
        }

        async fn fstat(&mut self, id: u32, handle: String) -> Result<Attrs, Self::Error> {
            if handle != self.cfg.path {
                return Err(StatusCode::NoSuchFile);
            }
            Ok(Attrs { id, attrs: self.attrs() })
        }

        async fn read(
            &mut self,
            id: u32,
            _handle: String,
            offset: u64,
            len: u32,
        ) -> Result<Data, Self::Error> {
            let delay = if self.reads_done < self.cfg.slow_reads {
                self.cfg.slow_delay.unwrap_or(self.cfg.read_delay)
            } else {
                self.cfg.read_delay
            };
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }

            let total = self.cfg.data.len();
            let limit = match self.cfg.truncate_at {
                Some(n) if !self.cfg.truncate_first_open_only || self.opens == 1 => n.min(total),
                _ => total,
            };
            let start = (offset as usize).min(limit);
            let end = start.saturating_add(len as usize).min(limit);
            let data = self.cfg.data[start..end].to_vec();

            self.reads.lock().unwrap().push((offset, len));
            self.reads_done += 1;
            if self.cfg.change_after_reads == Some(self.reads_done) {
                self.reported_size = total as u64 + self.cfg.size_bump;
            }
            Ok(Data { id, data })
        }
    }

    async fn mock_client(
        cfg: MockConfig,
        session: Config,
    ) -> (SftpClient, Arc<StdMutex<Vec<(u64, u32)>>>) {
        let reads = Arc::new(StdMutex::new(Vec::new()));
        let handler = MockSftp::new(cfg, reads.clone());
        let (client_io, server_io) = tokio::io::duplex(1024 * 1024);
        tokio::spawn(async move {
            russh_sftp::server::run(server_io, handler).await;
        });
        let sftp = SftpSession::new_with_config(client_io, session).await.expect("sesi mock");
        (SftpClient { sftp, handle: Mutex::new(None) }, reads)
    }

    fn production_config() -> Config {
        Config {
            max_concurrent_reads: MAX_CONCURRENT_READS,
            request_timeout_secs: REQUEST_TIMEOUT_SECS,
            ..Default::default()
        }
    }

    fn local_dir(dir: &TempDir) -> String {
        dir.path().to_string_lossy().into_owned()
    }

    #[tokio::test]
    async fn downloads_24mb_and_removes_part() {
        let data = pattern(24 * 1024 * 1024);
        let (client, reads) = mock_client(
            MockConfig::new("/big.bin", data.clone(), 1_700_000_000),
            production_config(),
        )
        .await;
        let dir = TempDir::new("24mb");
        client.download("/big.bin".into(), local_dir(&dir), Arc::new(P::new())).await.unwrap();

        assert_eq!(std::fs::read(dir.path().join("big.bin")).unwrap(), data);
        assert!(!dir.path().join(".big.bin.part").exists(), ".part harus hilang");
        assert!(reads.lock().unwrap().len() >= 90, "24 MB harus dibaca per chunk");
    }

    #[tokio::test]
    async fn download_file_to_verifies_and_finalizes() {
        let data = pattern(300_000);
        let (client, _) = mock_client(
            MockConfig::new("/big.bin", data.clone(), 21),
            production_config(),
        )
        .await;
        let dir = TempDir::new("file-to");
        let target = dir.path().join("copy.bin");

        client
            .download_file_to("/big.bin".into(), target.to_string_lossy().into_owned())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), data);
        assert!(!dir.path().join(".copy.bin.part").exists());
    }

    #[tokio::test]
    async fn download_file_to_and_read_file_reject_short_data() {
        let data = pattern(300_000);
        let cut = 100_000usize;
        let mut cfg = MockConfig::new("/big.bin", data, 23);
        cfg.truncate_at = Some(cut);
        cfg.truncate_first_open_only = false;
        let (client, _) = mock_client(cfg, production_config()).await;
        let dir = TempDir::new("short-data");

        let err = client.read_file("/big.bin".into(), 1024 * 1024).await.unwrap_err();
        assert!(matches!(err, CoreError::Io { .. }), "{err:?}");

        let target = dir.path().join("copy.bin");
        let err = client
            .download_file_to("/big.bin".into(), target.to_string_lossy().into_owned())
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Ssh { .. }), "{err:?}");
        assert!(!target.exists());
        assert!(!dir.path().join(".copy.bin.part").exists());
    }

    #[tokio::test]
    async fn resumes_from_part_sidecar() {
        let data = pattern(1024 * 1024);
        let cut = 300_000usize;
        let dir = TempDir::new("resume");
        let final_path = dir.path().join("big.bin");
        let part = part_path(&final_path);
        std::fs::write(&part, &data[..cut]).unwrap();
        let meta = PartMeta {
            remote: "/big.bin".into(),
            size: data.len() as u64,
            mtime: 1_700_000_000,
        };
        std::fs::write(part_meta_path(&part), serde_json::to_vec(&meta).unwrap()).unwrap();

        let (client, reads) = mock_client(
            MockConfig::new("/big.bin", data.clone(), 1_700_000_000),
            production_config(),
        )
        .await;
        client.download("/big.bin".into(), local_dir(&dir), Arc::new(P::new())).await.unwrap();

        assert_eq!(std::fs::read(&final_path).unwrap(), data);
        assert!(!part.exists());
        assert_eq!(reads.lock().unwrap().first().copied().unwrap().0, cut as u64);
    }

    #[tokio::test]
    async fn stale_part_from_other_file_is_discarded() {
        let data = pattern(300_000);
        let dir = TempDir::new("stale-part");
        let final_path = dir.path().join("big.bin");
        let part = part_path(&final_path);
        std::fs::write(&part, vec![0xEE; 100_000]).unwrap();
        let meta = PartMeta {
            remote: "/file-lain.bin".into(),
            size: data.len() as u64,
            mtime: 1,
        };
        std::fs::write(part_meta_path(&part), serde_json::to_vec(&meta).unwrap()).unwrap();

        let (client, reads) = mock_client(
            MockConfig::new("/big.bin", data.clone(), 99),
            production_config(),
        )
        .await;
        client.download("/big.bin".into(), local_dir(&dir), Arc::new(P::new())).await.unwrap();

        assert_eq!(std::fs::read(&final_path).unwrap(), data);
        assert_eq!(reads.lock().unwrap().first().copied().unwrap().0, 0);
        assert!(!part.exists());
    }

    #[tokio::test]
    async fn retries_short_read_from_new_offset() {
        let data = pattern(1024 * 1024);
        let cut = 100_000usize;
        let mut cfg = MockConfig::new("/big.bin", data.clone(), 7);
        cfg.truncate_at = Some(cut);
        let (client, reads) =
            mock_client(cfg, production_config()).await;
        let dir = TempDir::new("retry-short");
        client.download("/big.bin".into(), local_dir(&dir), Arc::new(P::new())).await.unwrap();

        assert_eq!(std::fs::read(dir.path().join("big.bin")).unwrap(), data);
        let at_cut = reads.lock().unwrap().iter().filter(|r| r.0 == cut as u64).count();
        assert!(at_cut >= 2, "percobaan kedua harus melanjutkan dari {cut}");
    }

    #[tokio::test]
    async fn failed_retries_keep_part_for_resume() {
        let data = pattern(512 * 1024);
        let cut = 100_000usize;
        let mut cfg = MockConfig::new("/big.bin", data, 7);
        cfg.truncate_at = Some(cut);
        cfg.truncate_first_open_only = false;
        let (client, _) = mock_client(cfg, production_config()).await;
        let dir = TempDir::new("fail-keep");

        let err = client
            .download("/big.bin".into(), local_dir(&dir), Arc::new(P::new()))
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Ssh { .. }), "{err:?}");
        assert!(!dir.path().join("big.bin").exists());
        assert_eq!(std::fs::metadata(dir.path().join(".big.bin.part")).unwrap().len(), cut as u64);
        assert!(dir.path().join(".big.bin.part.json").exists());
    }

    #[tokio::test]
    async fn existing_final_name_keeps_part_path_used_by_ui() {
        let data = pattern(512 * 1024);
        let cut = 100_000usize;
        let mut cfg = MockConfig::new("/big.bin", data.clone(), 7);
        cfg.truncate_at = Some(cut);
        cfg.truncate_first_open_only = false;
        let (client, _) = mock_client(cfg, production_config()).await;
        let dir = TempDir::new("existing-final");

        // File dengan nama sama sudah ada; unduhan tidak boleh menimpanya,
        // tetapi file kerja tetap `.big.bin.part` (bukan `.big.bin (1).part`).
        std::fs::write(dir.path().join("big.bin"), b"lama").unwrap();
        let err = client
            .download("/big.bin".into(), local_dir(&dir), Arc::new(P::new()))
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Ssh { .. }), "{err:?}");
        assert_eq!(std::fs::metadata(dir.path().join(".big.bin.part")).unwrap().len(), cut as u64);
        assert!(!dir.path().join(".big.bin (1).part").exists());
        assert_eq!(std::fs::read(dir.path().join("big.bin")).unwrap(), b"lama");

        // Sesi baru (mis. setelah koneksi putus) melanjutkan `.part` yang sama.
        let (client, _) = mock_client(MockConfig::new("/big.bin", data.clone(), 7), production_config()).await;
        client
            .download("/big.bin".into(), local_dir(&dir), Arc::new(P::new()))
            .await
            .unwrap();
        assert_eq!(std::fs::read(dir.path().join("big.bin")).unwrap(), b"lama");
        assert_eq!(std::fs::read(dir.path().join("big (1).bin")).unwrap(), data);
        assert!(!dir.path().join(".big.bin.part").exists());
    }

    #[tokio::test]
    async fn cancel_keeps_part_then_resume_finishes() {
        let data = pattern(2 * 1024 * 1024);
        let mut cfg = MockConfig::new("/big.bin", data.clone(), 9);
        cfg.read_delay = Duration::from_millis(2);
        let (client, _) = mock_client(cfg, production_config()).await;
        let dir = TempDir::new("cancel");

        let err = client
            .download("/big.bin".into(), local_dir(&dir), Arc::new(P::cancel_at(300_000)))
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Cancelled), "{err:?}");
        let part = dir.path().join(".big.bin.part");
        let part_len = std::fs::metadata(&part).unwrap().len();
        assert!(part_len >= 300_000 && part_len < data.len() as u64, "ukuran .part {part_len}");
        assert!(!dir.path().join("big.bin").exists());

        client
            .download("/big.bin".into(), local_dir(&dir), Arc::new(P::new()))
            .await
            .unwrap();
        assert_eq!(std::fs::read(dir.path().join("big.bin")).unwrap(), data);
        assert!(!part.exists());
    }

    #[tokio::test]
    async fn remote_size_change_discards_part() {
        let data = pattern(1024 * 1024);
        let mut cfg = MockConfig::new("/big.bin", data, 11);
        cfg.change_after_reads = Some(1);
        cfg.size_bump = 1;
        let (client, _) = mock_client(cfg, production_config()).await;
        let dir = TempDir::new("changed");

        let err = client
            .download("/big.bin".into(), local_dir(&dir), Arc::new(P::new()))
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Io { .. }), "{err:?}");
        assert!(!dir.path().join("big.bin").exists());
        assert!(!dir.path().join(".big.bin.part").exists());
        assert!(!dir.path().join(".big.bin.part.json").exists());
    }

    #[tokio::test]
    async fn request_timeout_retries_and_resumes() {
        let data = pattern(512 * 1024);
        let mut cfg = MockConfig::new("/big.bin", data.clone(), 13);
        cfg.slow_reads = 1;
        cfg.slow_delay = Some(Duration::from_millis(2000));
        let session = Config {
            max_concurrent_reads: MAX_CONCURRENT_READS,
            request_timeout_secs: 1,
            ..Default::default()
        };
        let (client, reads) = mock_client(cfg, session).await;
        let dir = TempDir::new("timeout");

        client
            .download("/big.bin".into(), local_dir(&dir), Arc::new(P::new()))
            .await
            .unwrap();
        assert_eq!(std::fs::read(dir.path().join("big.bin")).unwrap(), data);
        assert!(
            reads.lock().unwrap().iter().filter(|r| r.0 == 0).count() >= 2,
            "setelah timeout, unduhan harus dimulai ulang dari awal"
        );
    }
}
