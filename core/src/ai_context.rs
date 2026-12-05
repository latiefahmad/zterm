//! Menyiapkan konteks terminal untuk asisten AI: buang escape ANSI,
//! samarkan rahasia, dan batasi panjang teks yang dikirim.

use std::sync::OnceLock;

use regex::Regex;

/// Batas bawaan teks konteks (32 ribu karakter ≈ 8 ribu token).
pub const MAX_CONTEXT_CHARS: u32 = 32_000;

/// Hasil olahan konteks terminal.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AiContext {
    /// Teks bersih yang siap ditempel ke percakapan AI.
    pub text: String,
    /// Jumlah rahasia yang diganti dengan `***`.
    pub redactions: u32,
    /// Teks asli lebih panjang dari batas; bagian awal dibuang.
    pub truncated: bool,
    /// Jumlah karakter setelah escape ANSI dibuang (sebelum dipotong).
    pub captured_chars: u64,
}

/// Olah output mentah terminal menjadi konteks AI yang aman dan ringkas.
///
/// `max_chars` = batas karakter teks hasil; 0 memakai [`MAX_CONTEXT_CHARS`].
#[uniffi::export]
pub fn prepare_ai_context(raw: String, max_chars: u32) -> AiContext {
    let clean = strip_ansi(&raw);
    let captured_chars = clean.chars().count() as u64;
    let (redacted, redactions) = redact(&clean);
    let cap = match max_chars {
        0 => MAX_CONTEXT_CHARS as usize,
        n => n as usize,
    };
    let (text, truncated) = tail(&redacted, cap);
    AiContext { text, redactions, truncated, captured_chars }
}

/// Buang escape ANSI/OSC dan control char, rapikan carriage return.
/// Baris yang ditimpa progress bar (`\r`) menyisakan segmen terakhirnya.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut line = String::new();
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '\x1b' => skip_escape(&mut chars),
            '\n' => commit_line(&mut out, &mut line, true),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    commit_line(&mut out, &mut line, true);
                } else {
                    // Kursor kembali ke awal baris: output berikutnya menimpa.
                    line.clear();
                }
            }
            '\x08' => {
                line.pop();
            }
            '\t' => line.push('\t'),
            c if c.is_control() => {}
            c => line.push(c),
        }
    }
    commit_line(&mut out, &mut line, false);
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

/// Lewati satu escape sequence. CSI/OSC/DCS dibatasi agar input rusak
/// tidak menelan sisa output.
fn skip_escape<I: Iterator<Item = char>>(chars: &mut std::iter::Peekable<I>) {
    match chars.next() {
        Some('[') => {
            // CSI: parameter/intermediate lalu final byte 0x40..=0x7E.
            for _ in 0..64 {
                match chars.next() {
                    Some(c) if ('\u{40}'..='\u{7e}').contains(&c) => break,
                    Some(_) => {}
                    None => break,
                }
            }
        }
        Some(']') | Some('P') | Some('X') | Some('^') | Some('_') => {
            // OSC/DCS/SOS/PM/APC: berakhir di BEL atau ST (ESC \).
            let mut prev = '\0';
            for _ in 0..16_384 {
                match chars.next() {
                    Some('\x07') => break,
                    Some('\\') if prev == '\x1b' => break,
                    Some(c) => prev = c,
                    None => break,
                }
            }
        }
        Some('(') | Some(')') | Some('*') | Some('+') | Some('-') | Some('.') | Some('/') => {
            // Designasi charset: satu karakter berikutnya ikut dibuang.
            let _ = chars.next();
        }
        Some('#') => {
            let _ = chars.next();
        }
        _ => {}
    }
}

fn commit_line(out: &mut String, line: &mut String, newline: bool) {
    while line.ends_with(' ') || line.ends_with('\t') {
        line.pop();
    }
    if line.is_empty() {
        // Jangan menumpuk baris kosong; satu baris kosong cukup.
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
    } else {
        out.push_str(line);
        if newline {
            out.push('\n');
        }
    }
    line.clear();
}

/// Samarkan rahasia yang umum muncul di output terminal.
fn redact(text: &str) -> (String, u32) {
    let (mut text, pem_count) = redact_pem(text);
    let mut count = pem_count;

    // Private key yang diratakan satu baris (config/JSON).
    count += redact_re(&mut text, re_flat_pem(), |_| "[REDACTED PRIVATE KEY]".into());

    count += redact_re(&mut text, re_assign(), |m| format!("{}{}***", &m[1], &m[2]));
    count += redact_re(&mut text, re_flag(), |m| format!("{}***", &m[1]));
    count += redact_re(&mut text, re_bearer(), |m| format!("{}***", &m[1]));
    count += redact_re(&mut text, re_basic(), |m| format!("{}***", &m[1]));
    count += redact_re(&mut text, re_url_password(), |m| format!("{}:***@", &m[1]));
    count += redact_re(&mut text, re_url_user(), |m| format!("{}***@", &m[1]));
    count += redact_re(&mut text, re_aws(), |_| "***".into());
    count += redact_re(&mut text, re_jwt(), |_| "***".into());
    count += redact_re(&mut text, re_vendor(), |_| "***".into());

    (text, count)
}

/// Ganti semua kecocokan; kembalikan jumlah kecocokan.
fn redact_re(text: &mut String, re: &Regex, mut repl: impl FnMut(&regex::Captures) -> String) -> u32 {
    let hits = re.find_iter(text).count() as u32;
    if hits > 0 {
        *text = re.replace_all(text, |c: &regex::Captures| repl(c)).into_owned();
    }
    hits
}

/// Redaksi blok private key baris-per-baris. Blok yang belum ditutup tetap
/// disamarkan sampai akhir teks, dan baris BEGIN/END dipertahankan agar
/// model tahu bagian mana yang disembunyikan.
fn redact_pem(text: &str) -> (String, u32) {
    let mut out = String::with_capacity(text.len());
    let mut in_pem = false;
    let mut count = 0u32;
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let begin = body.contains("-----BEGIN ") && body.contains("PRIVATE KEY-----");
        let end = body.contains("-----END ") && body.contains("PRIVATE KEY-----");
        if in_pem {
            if end {
                out.push_str(line);
                in_pem = false;
            } else {
                out.push_str("[REDACTED]\n");
            }
        } else if begin {
            out.push_str(line);
            if !end {
                in_pem = true;
                count += 1;
            }
        } else {
            out.push_str(line);
        }
    }
    (out, count)
}

fn re_flat_pem() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*-----END [A-Z ]*PRIVATE KEY-----")
            .expect("pola PEM satu baris")
    })
}

fn re_assign() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(password|passwd|pwd|secret|token|api[_-]?key|apikey|access[_-]?key|private[_-]?key)(["']?[^\S\n]*[=:][^\S\n]*)("[^"\n]*"|'[^'\n]*'|[^\s"',;&]+)"#,
        )
        .expect("pola assignment rahasia")
    })
}

fn re_flag() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(--(?:password|passwd|token|secret|api-key)[= ])(\S+)")
            .expect("pola flag rahasia")
    })
}

fn re_bearer() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(bearer[^\S\n]+)[A-Za-z0-9._~+/=-]{8,}").expect("pola bearer")
    })
}

fn re_basic() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(authorization[^\S\n]*:[^\S\n]*basic[^\S\n]+)\S+").expect("pola basic")
    })
}

fn re_url_password() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"([a-zA-Z][a-zA-Z0-9+.-]*://[^\s/@:]+):[^\s/@]+@").expect("pola sandi URL")
    })
}

fn re_url_user() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"([a-zA-Z][a-zA-Z0-9+.-]*://)[^\s/@:]+@").expect("pola token URL")
    })
}

fn re_aws() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").expect("pola AWS"))
}

fn re_jwt() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\beyJ[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]*").expect("pola JWT")
    })
}

fn re_vendor() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"\b(?:ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[abprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{30,}|sk_(?:live|test|proj)_[A-Za-z0-9]{16,}|pk_(?:live|test)_[A-Za-z0-9]{16,}|glpat-[A-Za-z0-9_-]{16,})",
        )
        .expect("pola token vendor")
    })
}

/// Ambil bagian akhir teks. Bila terpotong, mulai dari awal baris terdekat
/// supaya konteks tidak dibuka dengan potongan baris.
fn tail(text: &str, max: usize) -> (String, bool) {
    let total = text.chars().count();
    if total <= max {
        return (text.to_string(), false);
    }
    let skip = total - max;
    let mut start = text.char_indices().nth(skip).map(|(i, _)| i).unwrap_or(0);
    if let Some(nl) = text[start..].find('\n') {
        if nl < 200 {
            start += nl + 1;
        }
    }
    let mut out = String::with_capacity(text.len() - start + 40);
    out.push_str("[... output awal dipotong ...]\n");
    out.push_str(text[start..].trim_start_matches('\n'));
    (out, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_control() {
        let raw = "\x1b]0;judul\x07\x1b[31mmerah\x1b[0m biasa\x1b[2K\r\nbaris";
        assert_eq!(strip_ansi(raw), "merah biasa\nbaris");
        assert_eq!(strip_ansi("a\x1b[?25lb\x1b(Bc"), "abc");
        assert_eq!(strip_ansi("progress 10%\rprogress 100%\n"), "progress 100%");
        assert_eq!(strip_ansi("salah\x08\x08\x08\x08\x08benar"), "benar");
        assert_eq!(strip_ansi("\x1b]8;;https://x.test\x07tautan\x1b]8;;\x07"), "tautan");
    }

    #[test]
    fn redacts_common_secrets() {
        let (out, n) = redact(
            "password=hunter2\nAPI_KEY: abc123\n--token=xyz\nAuthorization: Bearer abcdefghijk\nAuthorization: Basic dXNlcjpwYXNz\npostgres://deploy:s3cret@db:5432/app\nhttps://ghp_abcdefghijklmnopqrstuvwx@github.com/x\n",
        );
        assert!(!out.contains("hunter2"), "{out}");
        assert!(!out.contains("abc123"), "{out}");
        assert!(!out.contains("xyz"), "{out}");
        assert!(!out.contains("abcdefghijk"), "{out}");
        assert!(!out.contains("dXNlcjpwYXNz"), "{out}");
        assert!(!out.contains("s3cret"), "{out}");
        assert!(!out.contains("ghp_abcdefghijklmnopqrstuvwx"), "{out}");
        assert!(out.contains("***"));
        assert!(n >= 7, "hanya {n} redaksi");
    }

    #[test]
    fn redacts_pem_and_jwt_and_aws() {
        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----";
        let raw = format!(
            "{pem}\nAKIAABCDEFGHIJKLMNOP\neyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl\nghp_abcdefghijklmnopqrstuvwx\n"
        );
        let (out, n) = redact(&raw);
        assert!(!out.contains("b3BlbnNzaC1rZXktdjEAAAAA"), "{out}");
        assert!(!out.contains("AKIAABCDEFGHIJKLMNOP"), "{out}");
        assert!(!out.contains("eyJhbGciOiJIUzI1NiJ9"), "{out}");
        assert!(!out.contains("ghp_abcdefghijklmnopqrstuvwx"), "{out}");
        assert!(out.contains("BEGIN OPENSSH PRIVATE KEY"), "{out}");
        assert!(out.contains("END OPENSSH PRIVATE KEY"), "{out}");
        assert_eq!(n, 4, "{out}");
    }

    #[test]
    fn plain_text_unchanged() {
        let raw = "nginx: worker process\nroot 1 0.0 0.1 11520 3-04:05:06 /sbin/init\n";
        assert_eq!(strip_ansi(raw), raw.trim_end_matches('\n'));
        let (out, n) = redact(raw);
        assert_eq!(out, raw);
        assert_eq!(n, 0);
    }

    #[test]
    fn truncates_tail_on_char_boundary() {
        let raw = format!("old\n{}", "x".repeat(100));
        let (out, truncated) = tail(&raw, 10);
        assert!(truncated);
        assert!(out.starts_with("[... output awal dipotong ...]\n"));
        assert_eq!(out.chars().filter(|c| *c == 'x').count(), 10);

        let unicode = "é".repeat(100);
        let (out, truncated) = tail(&unicode, 10);
        assert!(truncated);
        assert_eq!(out.chars().filter(|c| *c == 'é').count(), 10);
    }

    #[test]
    fn prepare_reports_capture_and_redactions() {
        let raw = "\x1b[32mexport TOKEN=abc123\x1b[0m\n";
        let ctx = prepare_ai_context(raw.into(), 1000);
        assert_eq!(ctx.text, "export TOKEN=***");
        assert_eq!(ctx.redactions, 1);
        assert!(!ctx.truncated);
        assert_eq!(ctx.captured_chars, "export TOKEN=abc123".len() as u64);
    }
}
