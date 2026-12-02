//! Riwayat versi untuk halaman Tentang: `CHANGELOG.md` dan `CHANGELOG.en.md` ikut
//! terkompilasi ke core, jadi semua app (macOS, Windows, Linux, iOS) menampilkan
//! catatan yang sama dengan versinya.

const SOURCE_ID: &str = include_str!("../../CHANGELOG.md");
const SOURCE_EN: &str = include_str!("../../CHANGELOG.en.md");

/// Satu poin perubahan (Markdown inline: `**tebal**`, `` `kode` ``, `[tautan](url)`), dengan sub-poin.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChangelogItem {
    pub text: String,
    pub children: Vec<String>,
}

/// Mis. "Baru", "Diubah", "Diperbaiki".
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChangelogSection {
    pub title: String,
    pub items: Vec<ChangelogItem>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChangelogRelease {
    /// "1.2.3"
    pub version: String,
    /// "2026-11-30"
    pub date: String,
    /// Paragraf pembuka rilis, jika ada.
    pub summary: Option<String>,
    pub sections: Vec<ChangelogSection>,
}

/// Semua rilis, terbaru dulu, dalam bahasa Inggris (`english`) atau Indonesia.
/// Bagian "Unreleased" tidak ditampilkan (belum ada di versi mana pun).
#[uniffi::export]
pub fn changelog(english: bool) -> Vec<ChangelogRelease> {
    parse(if english { SOURCE_EN } else { SOURCE_ID })
}

fn parse(text: &str) -> Vec<ChangelogRelease> {
    let mut out: Vec<ChangelogRelease> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_end();
        if let Some(head) = trimmed.strip_prefix("## ") {
            // "## [1.2.3] - 2026-11-30"
            let version = head
                .split(']')
                .next()
                .unwrap_or(head)
                .trim_start_matches('[')
                .trim()
                .to_string();
            let date = head
                .split_once(" - ")
                .map(|(_, d)| d.trim().to_string())
                .unwrap_or_default();
            out.push(ChangelogRelease {
                version,
                date,
                summary: None,
                sections: Vec::new(),
            });
            continue;
        }
        let Some(rel) = out.last_mut() else { continue };
        if let Some(title) = trimmed.strip_prefix("### ") {
            // Judul sama berurutan (mis. dua "Baru") digabung
            if rel.sections.last().map(|s| s.title.as_str()) != Some(title.trim()) {
                rel.sections.push(ChangelogSection {
                    title: title.trim().to_string(),
                    items: Vec::new(),
                });
            }
            continue;
        }
        if trimmed.starts_with('[') && trimmed.contains("]: ") || trimmed == "---" {
            continue;
        }
        // Kutipan (mis. peringatan "PENTING" di rilis lama) bukan isi riwayat.
        if trimmed.trim_start().starts_with('>') {
            continue;
        }
        let indent = trimmed.len() - trimmed.trim_start().len();
        if let Some(item) = trimmed.trim_start().strip_prefix("- ") {
            let Some(sec) = rel.sections.last_mut() else {
                continue;
            };
            match sec.items.last_mut() {
                Some(parent) if indent >= 2 => parent.children.push(item.trim().to_string()),
                _ => sec.items.push(ChangelogItem {
                    text: item.trim().to_string(),
                    children: Vec::new(),
                }),
            }
            continue;
        }
        let t = trimmed.trim();
        if t.is_empty() {
            continue;
        }
        if rel.sections.is_empty() {
            rel.summary = Some(match rel.summary.take() {
                Some(s) => format!("{s} {t}"),
                None => t.to_string(),
            });
        } else if let Some(last) = rel.sections.last_mut().and_then(|s| s.items.last_mut()) {
            // Lanjutan baris poin sebelumnya
            match last.children.last_mut() {
                Some(c) if indent >= 4 => c.push_str(&format!(" {t}")),
                _ => last.text.push_str(&format!(" {t}")),
            }
        }
    }
    out.retain(|r| !r.version.eq_ignore_ascii_case("unreleased"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_changelog_is_complete() {
        let all = changelog(false);
        assert!(all
            .iter()
            .all(|r| !r.version.eq_ignore_ascii_case("unreleased")));
        let first = all
            .iter()
            .find(|r| r.version == "1.0.0")
            .expect("rilis pertama ada");
        assert!(first
            .summary
            .as_deref()
            .is_some_and(|s| s.starts_with("Rilis pertama Zterm")));
        assert!(first.sections[0].items.len() >= 5);
        let newest = &all[0];
        assert_eq!(newest.version, env!("CARGO_PKG_VERSION"));
        // dua "### Baru" berurutan digabung (jika ada di masa depan)
        assert!(all.iter().all(|r| {
            let mut titles = r.sections.iter().map(|s| s.title.as_str());
            let mut seen = std::collections::HashSet::new();
            titles.all(|t| seen.insert(t))
        }));
        // versi core ada di changelog (lupa menulis catatan rilis = tes gagal)
        assert!(
            all.iter().any(|r| r.version == env!("CARGO_PKG_VERSION")),
            "CHANGELOG belum punya {}",
            env!("CARGO_PKG_VERSION")
        );
    }

    /// Versi Inggris harus memuat rilis, tanggal, bagian, dan jumlah poin yang sama dengan versi Indonesia.
    #[test]
    fn english_matches_indonesian() {
        let (id, en) = (changelog(false), changelog(true));
        assert_eq!(
            id.len(),
            en.len(),
            "jumlah rilis CHANGELOG.md dan CHANGELOG.en.md beda"
        );
        for (a, b) in id.iter().zip(&en) {
            assert_eq!((&a.version, &a.date), (&b.version, &b.date));
            assert_eq!(
                a.summary.is_some(),
                b.summary.is_some(),
                "ringkasan {}",
                a.version
            );
            assert_eq!(a.sections.len(), b.sections.len(), "bagian {}", a.version);
            for (x, y) in a.sections.iter().zip(&b.sections) {
                let count = |s: &ChangelogSection| {
                    s.items.iter().map(|i| 1 + i.children.len()).sum::<usize>()
                };
                assert_eq!(
                    count(x),
                    count(y),
                    "jumlah poin {} / {}",
                    a.version,
                    x.title
                );
            }
        }
        assert_eq!(
            en.iter().find(|r| r.version == "1.0.0").unwrap().sections[0].title,
            "Added"
        );
    }

    #[test]
    fn parse_shapes() {
        let md = "# Changelog\n\nIntro\n\n---\n\n## [Unreleased]\n\n## [1.0.0] - 2026-01-02\n\nRingkas\nlanjut.\n\n### Baru\n- **A** satu\n  - sub\n- B\n\n### Diperbaiki\n- C\n\n> kutipan\n\n[1.0.0]: https://x\n";
        let r = parse(md);
        assert_eq!(r.len(), 1);
        assert_eq!(
            (r[0].version.as_str(), r[0].date.as_str()),
            ("1.0.0", "2026-01-02")
        );
        assert_eq!(r[0].summary.as_deref(), Some("Ringkas lanjut."));
        assert_eq!(r[0].sections.len(), 2);
        assert_eq!(r[0].sections[0].items[0].children, vec!["sub".to_string()]);
    }
}
