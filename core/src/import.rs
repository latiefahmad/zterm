//! Import host dari aplikasi SSH lain: PuTTY, WinSCP, MobaXterm, OpenSSH (`~/.ssh/config`), CSV.
//!
//! Dua jalan masuk:
//! - [`import_detect`] mencari sumber yang ada di komputer ini (registry Windows, file ini, `~/.ssh/config`);
//! - [`import_parse`] membaca file yang dipilih pengguna (ekspor `.reg`, `WinSCP.ini`, `MobaXterm.ini`,
//!   `.mxtsessions`, `ssh_config`, `.csv`).
//!
//! Hasilnya [`ImportScan`] berisi daftar [`ImportedHost`] untuk dipratinjau; penyimpanan ke vault
//! lewat `Vault::import_hosts`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::CoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ImportFormat {
    OpenSsh,
    Putty,
    WinScp,
    MobaXterm,
    Csv,
}

/// Satu host hasil baca sumber impor, sebelum disimpan.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ImportedHost {
    pub label: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub group: Option<String>,
    /// Hanya WinSCP (password tersimpan tanpa master password).
    pub password: Option<String>,
    /// Path private key di disk (OpenSSH atau `.ppk`).
    pub key_path: Option<String>,
    /// Nama host lain untuk jump host (ProxyJump), dicocokkan dengan label/alamat.
    pub jump: Option<String>,
    /// Tanpa key/password: pakai SSH agent (umum di `~/.ssh/config`).
    pub use_agent: bool,
    /// Tag host (CSV, mis. ekspor/template Termius).
    pub tags: Vec<String>,
    /// Diisi `Vault::import_check`: host dengan alamat, port, dan user sama sudah ada.
    pub exists: bool,
}

/// Hasil baca satu sumber impor.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ImportScan {
    pub format: ImportFormat,
    /// Nama sumber untuk ditampilkan, mis. "PuTTY" atau "WinSCP (WinSCP.ini)".
    pub title: String,
    /// Path file atau `registry`.
    pub location: String,
    pub hosts: Vec<ImportedHost>,
    /// Sesi yang dilewati (bukan SSH: FTP, RDP, VNC, …).
    pub skipped: u32,
}

/// Hasil `Vault::import_hosts`.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ImportReport {
    pub added: u32,
    pub skipped: u32,
    pub keys_added: u32,
    /// Catatan per host, mis. key ber-passphrase yang tidak bisa diimpor.
    pub warnings: Vec<String>,
}

/// Baca file ekspor dari aplikasi lain. Format dikenali dari isinya.
#[uniffi::export]
pub fn import_parse(bytes: Vec<u8>, file_name: String) -> Result<ImportScan, CoreError> {
    let text = decode_text(&bytes);
    let name = Path::new(&file_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&file_name)
        .to_string();
    let lower = text.to_lowercase();
    let scan = if lower.contains("\\simontatham\\putty\\sessions\\")
        || lower.contains("\\martin prikryl\\winscp 2\\sessions\\")
    {
        let sections = parse_reg(&text);
        if lower.contains("\\simontatham\\putty\\sessions\\") {
            putty_scan(&sections, &name)
        } else {
            winscp_scan(&sections, false, &name)
        }
    } else if lower.contains("[bookmarks") {
        moba_scan(&parse_ini(&text), &name)
    } else if lower.contains("[sessions\\") {
        winscp_scan(&parse_ini(&text), true, &name)
    } else if looks_like_ssh_config(&text) {
        ssh_config_scan(&text, None, &name)
    } else if let Some(s) = csv_scan(&text, &name) {
        s
    } else {
        return Err(CoreError::Io {
            msg: "format file tidak dikenali. Pakai ekspor PuTTY/WinSCP (.reg), WinSCP.ini, MobaXterm.ini/.mxtsessions, ~/.ssh/config, atau CSV".into(),
        });
    };
    Ok(scan)
}

/// Cari sumber impor yang ada di komputer ini. Hanya sumber berisi minimal satu host yang dikembalikan.
#[uniffi::export]
pub fn import_detect() -> Vec<ImportScan> {
    let mut out = Vec::new();
    if let Some(home) = home_dir() {
        let cfg = home.join(".ssh").join("config");
        if let Ok(text) = std::fs::read(&cfg).map(|b| decode_text(&b)) {
            out.push(ssh_config_scan(
                &text,
                Some(&home.join(".ssh")),
                &cfg.to_string_lossy(),
            ));
            if let Some(s) = out.last_mut() {
                s.title = "OpenSSH (~/.ssh/config)".into();
            }
        }
    }
    #[cfg(windows)]
    {
        let putty = windows::registry_sections(r"Software\SimonTatham\PuTTY\Sessions");
        if !putty.is_empty() {
            let mut s = putty_scan(&putty, "registry");
            s.title = "PuTTY".into();
            out.push(s);
        }
        let winscp = windows::registry_sections(r"Software\Martin Prikryl\WinSCP 2\Sessions");
        if !winscp.is_empty() {
            let mut s = winscp_scan(&winscp, false, "registry");
            s.title = "WinSCP".into();
            out.push(s);
        }
        for path in windows::ini_candidates() {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let text = decode_text(&bytes);
            let p = path.to_string_lossy().to_string();
            let file = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();
            let mut s = if file.starts_with("mobaxterm") {
                moba_scan(&parse_ini(&text), &p)
            } else {
                winscp_scan(&parse_ini(&text), true, &p)
            };
            s.title = if file.starts_with("mobaxterm") {
                "MobaXterm".into()
            } else {
                "WinSCP (WinSCP.ini)".into()
            };
            out.push(s);
        }
    }
    out.retain(|s| !s.hosts.is_empty());
    out
}

// ---------------------------------------------------------------------------
// Teks & format umum

/// File `.reg` dari regedit biasanya UTF-16LE dengan BOM.
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        // ini lama (ANSI/Windows-1252): petakan byte langsung agar tetap terbaca
        Err(_) => b.iter().map(|&c| c as char).collect(),
    }
}

type Section = (String, Vec<(String, String)>);

fn get<'a>(values: &'a [(String, String)], key: &str) -> Option<&'a str> {
    values
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}

/// `.reg`: `[HKEY_...\path]`, `"Nama"="nilai"`, `"Nama"=dword:0000001a` (dijadikan desimal).
fn parse_reg(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            out.push((line[1..line.len() - 1].to_string(), Vec::new()));
            continue;
        }
        let Some(cur) = out.last_mut() else { continue };
        let Some(rest) = line.strip_prefix('"') else {
            continue;
        };
        let Some((name, after)) = split_reg_string(rest) else {
            continue;
        };
        let Some(value) = after.strip_prefix('=') else {
            continue;
        };
        let value = if let Some(s) = value.strip_prefix('"') {
            match split_reg_string(s) {
                Some((v, _)) => v,
                None => continue,
            }
        } else if let Some(hex) = value.strip_prefix("dword:") {
            match u32::from_str_radix(hex.trim(), 16) {
                Ok(n) => n.to_string(),
                Err(_) => continue,
            }
        } else {
            continue;
        };
        cur.1.push((name, value));
    }
    out
}

/// Baca string ber-escape `\\` / `\"` sampai kutip penutup; kembalikan sisa setelahnya.
fn split_reg_string(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                if let Some((_, n)) = chars.next() {
                    out.push(n);
                }
            }
            '"' => return Some((out, &s[i + 1..])),
            _ => out.push(c),
        }
    }
    None
}

/// ini sederhana: `[Seksi]`, `kunci=nilai`. Komentar `;` / `#` di awal baris diabaikan.
fn parse_ini(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end_matches(['\r', '\n']);
        let t = line.trim();
        if t.is_empty() || t.starts_with(';') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            out.push((t[1..t.len() - 1].to_string(), Vec::new()));
            continue;
        }
        let Some(cur) = out.last_mut() else { continue };
        if let Some((k, v)) = line.split_once('=') {
            cur.1.push((k.trim().to_string(), v.to_string()));
        }
    }
    out
}

/// Dekode `%20`, `%2F`, … (nama sesi PuTTY/WinSCP).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(n) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(n);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn non_empty(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn port_of(s: Option<&str>) -> u16 {
    s.and_then(|p| p.trim().parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(22)
}

fn last_component(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

/// `user@host` di kolom alamat (PuTTY, WinSCP) → pisahkan.
fn split_user_host(host: &str, user: Option<String>) -> (String, Option<String>) {
    match host.rsplit_once('@') {
        Some((u, h)) if !u.is_empty() && !h.is_empty() => {
            (h.to_string(), user.or(Some(u.to_string())))
        }
        _ => (host.to_string(), user),
    }
}

fn host(
    label: String,
    hostname: String,
    port: u16,
    username: Option<String>,
    group: Option<String>,
) -> ImportedHost {
    ImportedHost {
        label,
        hostname,
        port,
        username: username.unwrap_or_default(),
        group,
        password: None,
        key_path: None,
        jump: None,
        use_agent: false,
        tags: Vec::new(),
        exists: false,
    }
}

// ---------------------------------------------------------------------------
// PuTTY

fn putty_scan(sections: &[Section], location: &str) -> ImportScan {
    let mut hosts = Vec::new();
    let mut skipped = 0;
    for (path, values) in sections {
        if !path
            .to_lowercase()
            .contains("\\simontatham\\putty\\sessions\\")
        {
            continue;
        }
        let name = percent_decode(last_component(path));
        if name == "Default Settings" {
            continue;
        }
        let protocol = get(values, "Protocol").unwrap_or("ssh").to_lowercase();
        let Some(raw_host) = non_empty(get(values, "HostName")) else {
            continue;
        };
        if protocol != "ssh" {
            skipped += 1;
            continue;
        }
        let (hostname, user) = split_user_host(&raw_host, non_empty(get(values, "UserName")));
        let mut h = host(
            name,
            hostname,
            port_of(get(values, "PortNumber")),
            user,
            None,
        );
        // PuTTY ≥ 0.75 memakai PublicKeyFile; versi lama juga
        h.key_path = non_empty(get(values, "PublicKeyFile"));
        hosts.push(h);
    }
    ImportScan {
        format: ImportFormat::Putty,
        title: "PuTTY".into(),
        location: location.into(),
        hosts,
        skipped,
    }
}

// ---------------------------------------------------------------------------
// WinSCP

fn winscp_scan(sections: &[Section], ini: bool, location: &str) -> ImportScan {
    let mut hosts = Vec::new();
    let mut skipped = 0;
    for (path, values) in sections {
        let lower = path.to_lowercase();
        let raw_name = if ini {
            match lower.strip_prefix("sessions\\") {
                Some(_) => &path["sessions\\".len()..],
                None => continue,
            }
        } else if lower.contains("\\martin prikryl\\winscp 2\\sessions\\") {
            last_component(path)
        } else {
            continue;
        };
        let full = percent_decode(raw_name);
        if full == "Default Settings" {
            continue;
        }
        // ini: nilai string juga di-escape dengan %XX
        let val = |k: &str| {
            get(values, k).map(|v| {
                if ini {
                    percent_decode(v)
                } else {
                    v.to_string()
                }
            })
        };
        let Some(raw_host) = non_empty(val("HostName").as_deref()) else {
            continue;
        };
        // 0 SCP, 1 SFTP (+SCP), 2 SFTP; 5 FTP, 6 WebDAV, 7 S3
        let proto = val("FSProtocol")
            .and_then(|p| p.trim().parse::<u32>().ok())
            .unwrap_or(1);
        if proto > 2 {
            skipped += 1;
            continue;
        }
        let (label, group) = match full.rsplit_once('/') {
            Some((g, l)) => (l.to_string(), Some(g.to_string())),
            None => (full.clone(), None),
        };
        let (hostname, user) = split_user_host(&raw_host, non_empty(val("UserName").as_deref()));
        let mut h = host(
            label,
            hostname,
            port_of(val("PortNumber").as_deref()),
            user,
            group,
        );
        h.key_path = non_empty(val("PublicKeyFile").as_deref());
        if let Some(enc) = non_empty(get(values, "Password")) {
            h.password = winscp_password(&enc, &h.username, &raw_host_for_key(&raw_host));
        }
        hosts.push(h);
    }
    ImportScan {
        format: ImportFormat::WinScp,
        title: "WinSCP".into(),
        location: location.into(),
        hosts,
        skipped,
    }
}

fn raw_host_for_key(raw: &str) -> String {
    raw.rsplit_once('@')
        .map(|(_, h)| h.to_string())
        .unwrap_or_else(|| raw.to_string())
}

/// Password WinSCP disamarkan (bukan dienkripsi) dengan algoritma tetap, kunci = user + host.
/// Jika WinSCP memakai master password, hasilnya tidak cocok dan password dilewati.
fn winscp_password(enc: &str, user: &str, hostname: &str) -> Option<String> {
    const MAGIC: u8 = 0xA3;
    const FLAG: u8 = 0xFF;
    let digits: Vec<u8> = enc
        .bytes()
        .filter_map(|c| (c as char).to_digit(16).map(|d| d as u8))
        .collect();
    if digits.len() != enc.len() || digits.len() % 2 != 0 {
        return None;
    }
    let mut it = digits
        .chunks_exact(2)
        .map(|p| !((p[0] << 4 | p[1]) ^ MAGIC));
    let flag = it.next()?;
    let length = if flag == FLAG {
        it.next()?;
        it.next()?
    } else {
        flag
    };
    let skip = it.next()? as usize;
    for _ in 0..skip {
        it.next()?;
    }
    let bytes: Vec<u8> = (0..length).map(|_| it.next()).collect::<Option<_>>()?;
    let text = String::from_utf8(bytes).ok()?;
    let key = format!("{user}{hostname}");
    let pw = if flag == FLAG {
        text.strip_prefix(&key)?.to_string()
    } else {
        text
    };
    (!pw.is_empty() && !pw.chars().any(char::is_control)).then_some(pw)
}

// ---------------------------------------------------------------------------
// MobaXterm

/// Escape nama/nilai bookmark MobaXterm.
fn moba_unescape(s: &str) -> String {
    s.replace("__PIPE__", "|")
        .replace("__DIEZE__", "#")
        .replace("__PTVIRG__", ";")
        .replace("__DBLQUO__", "\"")
        .replace("__PERCENT__", "%")
}

fn moba_scan(sections: &[Section], location: &str) -> ImportScan {
    let mut hosts = Vec::new();
    let mut skipped = 0;
    for (name, values) in sections {
        if !name.to_lowercase().starts_with("bookmarks") {
            continue;
        }
        let group = non_empty(get(values, "SubRep")).map(|g| g.replace('\\', "/"));
        for (key, value) in values {
            if key.eq_ignore_ascii_case("SubRep") || key.eq_ignore_ascii_case("ImgNum") {
                continue;
            }
            // `#ikon#tipe%host%port%user%...#font...#...`
            let mut parts = value.split('#');
            parts.next();
            parts.next();
            let Some(conn) = parts.next() else { continue };
            let fields: Vec<&str> = conn.split('%').collect();
            if fields.len() < 4 {
                continue;
            }
            // 0 SSH, 7 SFTP; lainnya (Telnet, RDP, VNC, FTP, serial, WSL, …) bukan SSH
            if !matches!(fields[0], "0" | "7") {
                skipped += 1;
                continue;
            }
            let Some(hostname) = non_empty(Some(fields[1])) else {
                continue;
            };
            let mut h = host(
                moba_unescape(key.trim()),
                hostname,
                port_of(Some(fields[2])),
                non_empty(Some(fields[3])),
                group.clone(),
            );
            h.key_path = fields
                .iter()
                .skip(4)
                .map(|f| moba_unescape(f))
                .find(|f| looks_like_key_path(f))
                .map(|f| moba_path(&f));
            hosts.push(h);
        }
    }
    ImportScan {
        format: ImportFormat::MobaXterm,
        title: "MobaXterm".into(),
        location: location.into(),
        hosts,
        skipped,
    }
}

fn looks_like_key_path(f: &str) -> bool {
    let l = f.to_lowercase();
    (l.contains('\\') || l.contains('/') || l.starts_with("_profiledir_"))
        && (l.ends_with(".ppk")
            || l.ends_with(".pem")
            || l.ends_with(".key")
            || l.contains("id_rsa")
            || l.contains("id_ed25519")
            || l.contains("id_ecdsa"))
}

/// `_ProfileDir_` = folder profil Windows pengguna.
fn moba_path(p: &str) -> String {
    match p.strip_prefix("_ProfileDir_") {
        Some(rest) => match home_dir() {
            // Di Mac/Linux: `\.ssh\id_rsa` → `/.ssh/id_rsa` (key yang ikut disalin ke folder rumah)
            Some(h) => format!(
                "{}{}",
                h.to_string_lossy(),
                if cfg!(windows) {
                    rest.to_string()
                } else {
                    rest.replace('\\', "/")
                }
            ),
            None => p.to_string(),
        },
        None => p.to_string(),
    }
}

// ---------------------------------------------------------------------------
// OpenSSH config

fn looks_like_ssh_config(text: &str) -> bool {
    text.lines().any(|l| {
        let t = l.trim_start().to_lowercase();
        t.starts_with("host ") || t.starts_with("host\t") || t.starts_with("host=")
    })
}

struct SshBlock {
    patterns: Vec<String>,
    /// `Match`: tidak dievaluasi, dilewati.
    is_match: bool,
    options: Vec<(String, String)>,
}

fn ssh_tokens(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let split = t.find(|c: char| c.is_whitespace() || c == '=')?;
    let key = t[..split].to_lowercase();
    let rest = t[split..]
        .trim_start_matches(|c: char| c.is_whitespace())
        .trim_start_matches('=')
        .trim();
    Some((key, rest.to_string()))
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches('"').to_string()
}

fn ssh_blocks(text: &str, base: Option<&Path>, depth: u8, out: &mut Vec<SshBlock>) {
    for line in text.lines() {
        let Some((key, value)) = ssh_tokens(line) else {
            continue;
        };
        match key.as_str() {
            "host" => out.push(SshBlock {
                patterns: value.split_whitespace().map(unquote).collect(),
                is_match: false,
                options: Vec::new(),
            }),
            "match" => out.push(SshBlock {
                patterns: Vec::new(),
                is_match: true,
                options: Vec::new(),
            }),
            "include" => {
                let Some(base) = base.filter(|_| depth < 4) else {
                    continue;
                };
                for pat in value.split_whitespace() {
                    for file in expand_include(base, &unquote(pat)) {
                        if let Ok(b) = std::fs::read(&file) {
                            // Include di dalam blok Host berlaku untuk blok itu; disederhanakan sebagai blok baru
                            ssh_blocks(&decode_text(&b), Some(base), depth + 1, out);
                        }
                    }
                }
            }
            _ => {
                if let Some(b) = out.last_mut() {
                    b.options.push((key, value));
                } else {
                    // Opsi sebelum blok Host pertama berlaku untuk semua host
                    out.push(SshBlock {
                        patterns: vec!["*".into()],
                        is_match: false,
                        options: vec![(key, value)],
                    });
                }
            }
        }
    }
}

/// `Include` relatif terhadap `~/.ssh`, dengan `*` / `?` di nama file.
fn expand_include(base: &Path, pat: &str) -> Vec<PathBuf> {
    let p = expand_tilde(pat);
    let path = if Path::new(&p).is_absolute() {
        PathBuf::from(&p)
    } else {
        base.join(&p)
    };
    let Some(file_pat) = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
    else {
        return Vec::new();
    };
    if !file_pat.contains(['*', '?']) {
        return vec![path];
    }
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|f| f.is_file())
                .collect()
        })
        .unwrap_or_default();
    files.retain(|f| {
        f.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| glob_match(&file_pat, n))
    });
    files.sort();
    files
}

fn glob_match(pat: &str, s: &str) -> bool {
    fn go(p: &[char], s: &[char]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some('*'), _) => go(&p[1..], s) || (!s.is_empty() && go(p, &s[1..])),
            (Some('?'), Some(_)) => go(&p[1..], &s[1..]),
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && go(&p[1..], &s[1..]),
            _ => false,
        }
    }
    go(
        &pat.chars().collect::<Vec<_>>(),
        &s.chars().collect::<Vec<_>>(),
    )
}

/// Pola Host: cocok jika salah satu pola positif cocok dan tidak ada pola `!` yang cocok.
fn host_matches(patterns: &[String], alias: &str) -> bool {
    let mut hit = false;
    for p in patterns {
        if let Some(neg) = p.strip_prefix('!') {
            if glob_match(neg, alias) {
                return false;
            }
        } else if glob_match(p, alias) {
            hit = true;
        }
    }
    hit
}

fn ssh_config_scan(text: &str, base: Option<&Path>, location: &str) -> ImportScan {
    let mut blocks = Vec::new();
    ssh_blocks(text, base, 0, &mut blocks);
    let mut aliases: Vec<String> = Vec::new();
    for b in blocks.iter().filter(|b| !b.is_match) {
        for p in &b.patterns {
            if !p.contains(['*', '?', '!']) && !aliases.contains(p) {
                aliases.push(p.clone());
            }
        }
    }
    let mut hosts = Vec::new();
    for alias in aliases {
        // Nilai pertama yang ditemukan menang (aturan ssh_config)
        let mut opts: HashMap<String, String> = HashMap::new();
        for b in blocks
            .iter()
            .filter(|b| !b.is_match && host_matches(&b.patterns, &alias))
        {
            for (k, v) in &b.options {
                opts.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        let hostname = opts
            .get("hostname")
            .map(|h| unquote(h).replace("%h", &alias))
            .unwrap_or_else(|| alias.clone());
        let mut h = host(
            alias.clone(),
            hostname,
            port_of(opts.get("port").map(String::as_str)),
            opts.get("user").map(|u| unquote(u)),
            None,
        );
        h.key_path = opts.get("identityfile").map(|f| expand_tilde(&unquote(f)));
        h.jump = opts
            .get("proxyjump")
            .map(|j| {
                unquote(j)
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string()
            })
            .filter(|j| !j.is_empty() && !j.eq_ignore_ascii_case("none"));
        h.use_agent = h.key_path.is_none();
        hosts.push(h);
    }
    ImportScan {
        format: ImportFormat::OpenSsh,
        title: "OpenSSH".into(),
        location: location.into(),
        hosts,
        skipped: 0,
    }
}

pub(crate) fn expand_tilde(p: &str) -> String {
    match (
        p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")),
        home_dir(),
    ) {
        (Some(rest), Some(h)) => h.join(rest).to_string_lossy().into_owned(),
        _ => p.to_string(),
    }
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

// ---------------------------------------------------------------------------
// CSV: baris pertama = judul kolom (label/name, host/hostname/address, port, user/username, group/folder)

fn csv_fields(line: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == sep && !quoted => out.push(std::mem::take(&mut cur).trim().to_string()),
            c => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out
}

fn csv_scan(text: &str, location: &str) -> Option<ImportScan> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let head = lines.next()?;
    let sep = if head.matches(';').count() > head.matches(',').count() {
        ';'
    } else {
        ','
    };
    let cols: Vec<String> = csv_fields(head, sep)
        .iter()
        .map(|c| c.to_lowercase().replace([' ', '_', '-'], ""))
        .collect();
    let find = |names: &[&str]| cols.iter().position(|c| names.contains(&c.as_str()));
    // Nama kolom umum + gaya Termius ("Hostname/IP", "Groups", "Tags", "Protocol")
    let host_col = find(&[
        "host",
        "hostname",
        "address",
        "ip",
        "server",
        "alamat",
        "hostname/ip",
        "host/ip",
        "ipaddress",
        "hostnameorip",
        "ip/hostname",
    ])?;
    let label_col = find(&["label", "name", "nama", "title", "alias"]);
    let port_col = find(&["port", "sshport"]);
    let user_col = find(&["user", "username", "login", "pengguna", "sshusername"]);
    let group_col = find(&["group", "folder", "grup", "groups", "path"]);
    let tags_col = find(&["tags", "tag", "label(s)"]);
    let pass_col = find(&["password", "pass", "sshpassword", "katasandi"]);
    let proto_col = find(&["protocol", "protokol", "type"]);
    let mut hosts = Vec::new();
    let mut skipped = 0;
    for line in lines {
        let f = csv_fields(line, sep);
        let at = |i: Option<usize>| i.and_then(|i| f.get(i)).map(String::as_str);
        let Some(raw_host) = non_empty(at(Some(host_col))) else {
            continue;
        };
        // Termius juga menyimpan Telnet/serial; hanya SSH (dan Mosh, yang memakai SSH) yang diambil
        if let Some(p) = non_empty(at(proto_col)).map(|p| p.to_lowercase()) {
            if !matches!(p.as_str(), "ssh" | "mosh" | "sftp" | "ssh+mosh") {
                skipped += 1;
                continue;
            }
        }
        let (hostname, user) = split_user_host(&raw_host, non_empty(at(user_col)));
        let label = non_empty(at(label_col)).unwrap_or_else(|| hostname.clone());
        let group = non_empty(at(group_col))
            .map(|g| {
                g.split(['>', '/', '\\'])
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .filter(|g| !g.is_empty());
        let mut h = host(label, hostname, port_of(at(port_col)), user, group);
        h.password = non_empty(at(pass_col));
        h.tags = at(tags_col)
            .map(|t| {
                t.split([',', ';', '|'])
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        hosts.push(h);
    }
    Some(ImportScan {
        format: ImportFormat::Csv,
        title: "CSV".into(),
        location: location.into(),
        hosts,
        skipped,
    })
}

// ---------------------------------------------------------------------------
// Private key PuTTY (.ppk) tanpa enkripsi → OpenSSH

/// Ubah `.ppk` (v2/v3, tanpa passphrase) ke teks OpenSSH. Mendukung Ed25519 dan RSA.
pub(crate) fn ppk_to_openssh(text: &str) -> Result<String, String> {
    use base64::Engine;
    use ssh_key::private::{Ed25519Keypair, KeypairData, RsaKeypair, RsaPrivateKey};
    use ssh_key::public::RsaPublicKey;
    use ssh_key::{LineEnding, Mpint, PrivateKey};

    let mut header: HashMap<String, String> = HashMap::new();
    let mut lines = text.lines();
    let mut public_b64 = String::new();
    let mut private_b64 = String::new();
    while let Some(line) = lines.next() {
        let Some((k, v)) = line.split_once(": ") else {
            continue;
        };
        let take = |n: &str, lines: &mut std::str::Lines| -> String {
            let count = n.trim().parse::<usize>().unwrap_or(0);
            (0..count)
                .filter_map(|_| lines.next())
                .map(str::trim)
                .collect()
        };
        match k {
            "Public-Lines" => public_b64 = take(v, &mut lines),
            "Private-Lines" => private_b64 = take(v, &mut lines),
            _ => {
                header.insert(k.to_string(), v.trim().to_string());
            }
        }
    }
    let algo = header
        .iter()
        .find(|(k, _)| k.starts_with("PuTTY-User-Key-File-"))
        .map(|(_, v)| v.clone())
        .ok_or("bukan file .ppk")?;
    if header.get("Encryption").map(String::as_str) != Some("none") {
        return Err("key .ppk memakai passphrase; ekspor dulu ke OpenSSH lewat PuTTYgen lalu impor di Keychain".into());
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let public = b64.decode(public_b64).map_err(|e| e.to_string())?;
    let private = b64.decode(private_b64).map_err(|e| e.to_string())?;
    let mut pubr = Wire(&public);
    let mut privr = Wire(&private);
    let _ = pubr.string()?;
    let comment = header.get("Comment").cloned().unwrap_or_default();
    let data = match algo.as_str() {
        "ssh-ed25519" => {
            let seed: [u8; 32] = privr
                .string()?
                .try_into()
                .map_err(|_| "panjang key Ed25519 salah")?;
            KeypairData::Ed25519(Ed25519Keypair::from_seed(&seed))
        }
        "ssh-rsa" => {
            let e = Mpint::from_bytes(pubr.string()?).map_err(|e| e.to_string())?;
            let n = Mpint::from_bytes(pubr.string()?).map_err(|e| e.to_string())?;
            let d = Mpint::from_bytes(privr.string()?).map_err(|e| e.to_string())?;
            let p = Mpint::from_bytes(privr.string()?).map_err(|e| e.to_string())?;
            let q = Mpint::from_bytes(privr.string()?).map_err(|e| e.to_string())?;
            let iqmp = Mpint::from_bytes(privr.string()?).map_err(|e| e.to_string())?;
            KeypairData::Rsa(RsaKeypair {
                public: RsaPublicKey { e, n },
                private: RsaPrivateKey { d, iqmp, p, q },
            })
        }
        other => {
            return Err(format!(
                "jenis key .ppk {other} belum didukung; ekspor ke OpenSSH lewat PuTTYgen"
            ))
        }
    };
    let key = PrivateKey::new(data, comment).map_err(|e| e.to_string())?;
    key.to_openssh(LineEnding::LF)
        .map(|s| s.to_string())
        .map_err(|e| e.to_string())
}

/// Pembaca format biner SSH: `uint32 panjang` + isi.
struct Wire<'a>(&'a [u8]);

impl<'a> Wire<'a> {
    fn string(&mut self) -> Result<&'a [u8], String> {
        if self.0.len() < 4 {
            return Err("data key terpotong".into());
        }
        let n = u32::from_be_bytes([self.0[0], self.0[1], self.0[2], self.0[3]]) as usize;
        if self.0.len() < 4 + n {
            return Err("data key terpotong".into());
        }
        let (s, rest) = self.0[4..].split_at(n);
        self.0 = rest;
        Ok(s)
    }
}

// ---------------------------------------------------------------------------
// Windows: registry & lokasi file ini

#[cfg(windows)]
mod windows {
    use super::Section;
    use std::path::PathBuf;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::types::FromRegValue;
    use winreg::RegKey;

    /// Semua subkey `path` (satu per sesi) sebagai seksi dengan nama `path\sesi`.
    pub fn registry_sections(path: &str) -> Vec<Section> {
        let Ok(root) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(path) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for name in root.enum_keys().flatten() {
            let Ok(key) = root.open_subkey(&name) else {
                continue;
            };
            let mut values = Vec::new();
            for (vname, value) in key.enum_values().flatten() {
                let text = String::from_reg_value(&value)
                    .ok()
                    .or_else(|| u32::from_reg_value(&value).ok().map(|n| n.to_string()));
                if let Some(t) = text {
                    values.push((vname, t));
                }
            }
            out.push((format!("HKEY_CURRENT_USER\\{path}\\{name}"), values));
        }
        out
    }

    /// WinSCP.ini dan MobaXterm.ini di lokasi pemasangan standar.
    pub fn ini_candidates() -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            out.push(appdata.join("WinSCP.ini"));
            out.push(appdata.join("MobaXterm").join("MobaXterm.ini"));
        }
        if let Some(home) = super::home_dir() {
            out.push(
                home.join("Documents")
                    .join("MobaXterm")
                    .join("MobaXterm.ini"),
            );
        }
        out.retain(|p| p.is_file());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn putty_reg() {
        let reg = "Windows Registry Editor Version 5.00\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\Default%20Settings]\r\n\"HostName\"=\"\"\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\Web%20Prod]\r\n\"HostName\"=\"deploy@10.0.0.5\"\r\n\"PortNumber\"=dword:00000d3d\r\n\"Protocol\"=\"ssh\"\r\n\"PublicKeyFile\"=\"C:\\\\keys\\\\web.ppk\"\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\Switch]\r\n\"HostName\"=\"10.0.0.1\"\r\n\"Protocol\"=\"telnet\"\r\n";
        // regedit menyimpan UTF-16LE + BOM
        let mut bytes = vec![0xFF, 0xFE];
        for u in reg.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let s = import_parse(bytes, "putty.reg".into()).unwrap();
        assert_eq!(s.format, ImportFormat::Putty);
        assert_eq!(s.skipped, 1);
        assert_eq!(s.hosts.len(), 1);
        let h = &s.hosts[0];
        assert_eq!(
            (
                h.label.as_str(),
                h.hostname.as_str(),
                h.port,
                h.username.as_str()
            ),
            ("Web Prod", "10.0.0.5", 3389, "deploy")
        );
        assert_eq!(h.key_path.as_deref(), Some("C:\\keys\\web.ppk"));
    }

    /// Password WinSCP dibuat dengan algoritma kebalikan agar tes tidak bergantung data asli.
    fn winscp_encrypt(pw: &str, user: &str, host: &str) -> String {
        let plain = format!("{user}{host}{pw}");
        let enc = |b: u8| format!("{:02X}", !b ^ 0xA3);
        let mut out = enc(0xFF) + &enc(0) + &enc(plain.len() as u8) + &enc(2) + &enc(7) + &enc(9);
        for b in plain.bytes() {
            out += &enc(b);
        }
        out + &enc(1) + &enc(2)
    }

    #[test]
    fn winscp_ini() {
        let ini = format!(
            "[Configuration\\Interface]\nFoo=1\n\n[Sessions\\Kantor/Server%20DB]\nHostName=db.example.com\nPortNumber=2222\nUserName=admin\nPassword={}\nPublicKeyFile=C:%5Ckeys%5Cdb.ppk\n\n[Sessions\\ftp%20lama]\nHostName=ftp.example.com\nFSProtocol=5\n",
            winscp_encrypt("rahasia!", "admin", "db.example.com")
        );
        let s = import_parse(ini.into_bytes(), "WinSCP.ini".into()).unwrap();
        assert_eq!(s.format, ImportFormat::WinScp);
        assert_eq!(s.skipped, 1);
        let h = &s.hosts[0];
        assert_eq!(
            (h.label.as_str(), h.group.as_deref(), h.port),
            ("Server DB", Some("Kantor"), 2222)
        );
        assert_eq!(h.password.as_deref(), Some("rahasia!"));
        assert_eq!(h.key_path.as_deref(), Some("C:\\keys\\db.ppk"));
    }

    #[test]
    fn winscp_master_password_is_skipped() {
        assert_eq!(winscp_password("A35C4E2D8B", "u", "h"), None);
    }

    #[test]
    fn mobaxterm_ini() {
        let ini = "[Bookmarks]\nSubRep=\nImgNum=42\nhomelab=#109#0%192.168.1.5%22%pi%%-1%-1%%%22%%0%0%0%_ProfileDir_\\.ssh\\id_ed25519%%-1%0%0%0%%1080%%0%0%1#MobaFont%10%0%0%0%15#0# #-1\n\n[Bookmarks_1]\nSubRep=Klien\\Toko\nImgNum=41\nkasir=#109#0%kasir.local%2200%root%%-1%-1%%%%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont#0# #-1\nremote desk=#91#4%10.0.0.9%3389%admin%0%0%-1#MobaFont#0# #-1\n";
        let s = import_parse(ini.as_bytes().to_vec(), "MobaXterm.ini".into()).unwrap();
        assert_eq!(s.format, ImportFormat::MobaXterm);
        assert_eq!(s.skipped, 1);
        assert_eq!(s.hosts.len(), 2);
        assert_eq!(s.hosts[0].username, "pi");
        assert!(s.hosts[0]
            .key_path
            .as_deref()
            .unwrap()
            .replace('\\', "/")
            .ends_with("/.ssh/id_ed25519"));
        assert_eq!(
            (
                s.hosts[1].label.as_str(),
                s.hosts[1].port,
                s.hosts[1].group.as_deref()
            ),
            ("kasir", 2200, Some("Klien/Toko"))
        );
    }

    #[test]
    fn ssh_config() {
        let cfg = "Host *\n  User fallback\n  ServerAliveInterval 30\n\nHost web web2\n  HostName %h.example.com\n  Port 2222\n\nHost db\n  HostName 10.0.0.20\n  User postgres\n  IdentityFile ~/.ssh/db_key\n  ProxyJump web\n\nHost *.internal !skip\n  User intern\n\nMatch host foo\n  User nope\n";
        let s = import_parse(cfg.as_bytes().to_vec(), "config".into()).unwrap();
        assert_eq!(s.format, ImportFormat::OpenSsh);
        let names: Vec<_> = s.hosts.iter().map(|h| h.label.as_str()).collect();
        assert_eq!(names, ["web", "web2", "db"]);
        assert_eq!(
            (
                s.hosts[0].hostname.as_str(),
                s.hosts[0].port,
                s.hosts[0].username.as_str()
            ),
            ("web.example.com", 2222, "fallback")
        );
        assert!(s.hosts[0].use_agent);
        // `Host *` di atas menang (nilai pertama), jadi user db tetap "fallback"
        assert_eq!(s.hosts[2].username, "fallback");
        assert_eq!(s.hosts[2].jump.as_deref(), Some("web"));
        assert!(s.hosts[2].key_path.as_deref().unwrap().ends_with("db_key"));
    }

    #[test]
    fn csv() {
        let csv =
            "Name;Host;Port;User;Group\n\"Prod; API\";10.0.0.1;22;ubuntu;Prod\n;root@10.0.0.2;;;\n";
        let s = import_parse(csv.as_bytes().to_vec(), "hosts.csv".into()).unwrap();
        assert_eq!(s.hosts.len(), 2);
        assert_eq!(s.hosts[0].label, "Prod; API");
        assert_eq!(
            (s.hosts[1].label.as_str(), s.hosts[1].username.as_str()),
            ("10.0.0.2", "root")
        );
    }

    #[test]
    fn csv_termius_style() {
        let csv = "Groups,Label,Tags,Hostname/IP,Protocol,Port,Username,Password\nProduksi > Web,web-1,\"nginx, prod\",10.0.0.1,ssh,2222,deploy,rahasia\nLab,switch,,10.0.0.2,telnet,23,admin,\n";
        let s = import_parse(csv.as_bytes().to_vec(), "termius.csv".into()).unwrap();
        assert_eq!((s.hosts.len(), s.skipped), (1, 1));
        let h = &s.hosts[0];
        assert_eq!(
            (
                h.label.as_str(),
                h.hostname.as_str(),
                h.port,
                h.username.as_str()
            ),
            ("web-1", "10.0.0.1", 2222, "deploy")
        );
        assert_eq!(h.group.as_deref(), Some("Produksi/Web"));
        assert_eq!(h.tags, vec!["nginx".to_string(), "prod".to_string()]);
        assert_eq!(h.password.as_deref(), Some("rahasia"));
    }

    #[test]
    fn unknown_format() {
        assert!(import_parse(b"hello world".to_vec(), "x.txt".into()).is_err());
    }

    #[test]
    fn ppk_ed25519_roundtrip() {
        use base64::Engine;
        let seed = [7u8; 32];
        let kp = ssh_key::private::Ed25519Keypair::from_seed(&seed);
        let wire = |parts: &[&[u8]]| {
            let mut v = Vec::new();
            for p in parts {
                v.extend_from_slice(&(p.len() as u32).to_be_bytes());
                v.extend_from_slice(p);
            }
            v
        };
        let b64 = base64::engine::general_purpose::STANDARD;
        let public = b64.encode(wire(&[b"ssh-ed25519", kp.public.as_ref()]));
        let private = b64.encode(wire(&[&seed]));
        let ppk = format!(
            "PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: none\nComment: tes\nPublic-Lines: 1\n{public}\nPrivate-Lines: 1\n{private}\nPrivate-MAC: 00\n"
        );
        let pem = ppk_to_openssh(&ppk).unwrap();
        let key = ssh_key::PrivateKey::from_openssh(&pem).unwrap();
        assert_eq!(
            key.public_key().key_data().ed25519().unwrap().as_ref(),
            kp.public.as_ref()
        );
    }
}
