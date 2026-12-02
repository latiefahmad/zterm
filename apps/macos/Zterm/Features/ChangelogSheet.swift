import SwiftUI

/// Sheet riwayat versi di halaman Tentang (dari CHANGELOG.md / CHANGELOG.en.md yang ikut di core).
struct ChangelogSheet: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                PhosphorIcon(name: "clock", size: 20, tint: Theme.accent)
                Text(L("Riwayat versi")).font(.title3.bold())
                Spacer()
                Button(L("Selesai")) { dismiss() }
                    .buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
            }
            ScrollView {
                ChangelogView()
            }
        }
        .padding(24)
        .frame(width: 720, height: 620)
    }
}

/// Riwayat semua versi (dari CHANGELOG.md yang ikut di core), terbaru dulu.
struct ChangelogView: View {
    private var releases: [ChangelogRelease] { changelog(english: L10n.shared.english) }
    private let current = AppVersion.current
    @State private var open: Set<String> = []

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Text(L("{} rilis", releases.count)).font(.callout).foregroundStyle(.secondary)
                Spacer()
                Button(open.count == releases.count ? L("Tutup semua") : L("Buka semua")) {
                    withAnimation(.zterm) { open = open.count == releases.count ? [] : Set(releases.map(\.version)) }
                }
                .buttonStyle(.plain).font(.callout).foregroundStyle(Theme.accent)
            }
            ForEach(releases, id: \.version) { r in
                ReleaseCard(release: r, isCurrent: r.version == current, open: open.contains(r.version)) {
                    withAnimation(.zterm) { if !open.insert(r.version).inserted { open.remove(r.version) } }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onAppear {
            if open.isEmpty, let first = releases.first { open = [first.version] }
        }
    }
}

private struct ReleaseCard: View {
    let release: ChangelogRelease
    let isCurrent: Bool
    let open: Bool
    let toggle: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button(action: toggle) {
                HStack(spacing: 10) {
                    Text("v\(release.version)").font(.system(size: 15, weight: .bold, design: .rounded))
                    if isCurrent { Badge(text: L("VERSI INI"), color: Theme.accent2) }
                    Text(Self.date(release.date)).font(.callout).foregroundStyle(.secondary)
                    Spacer()
                    if !open { Text(L("{} perubahan", release.sections.reduce(0) { $0 + $1.items.count })).font(.caption).foregroundStyle(.tertiary) }
                    PhosphorIcon(sf: "chevron.right", size: 10, tint: .secondary)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .padding(.horizontal, 16).padding(.vertical, 12)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if open {
                VStack(alignment: .leading, spacing: 14) {
                    if let s = release.summary { Text(Self.md(s)).foregroundStyle(.secondary) }
                    ForEach(release.sections, id: \.title) { sec in
                        VStack(alignment: .leading, spacing: 8) {
                            Badge(text: sec.title.uppercased(), color: Self.color(sec.title))
                            ForEach(Array(sec.items.enumerated()), id: \.offset) { _, item in
                                VStack(alignment: .leading, spacing: 5) {
                                    bullet(item.text, dot: 5)
                                    ForEach(Array(item.children.enumerated()), id: \.offset) { _, c in
                                        bullet(c, dot: 4).padding(.leading, 16).foregroundStyle(.secondary)
                                    }
                                }
                            }
                        }
                    }
                }
                .font(.system(size: 13))
                .textSelection(.enabled)
                .padding(.horizontal, 16).padding(.bottom, 16)
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
        }
        .glassCard(padding: 0)
        .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(isCurrent ? Theme.accent.opacity(0.35) : .clear))
    }

    private func bullet(_ text: String, dot: CGFloat) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Circle().fill(Color.secondary.opacity(0.6)).frame(width: dot, height: dot).alignmentGuide(.firstTextBaseline) { $0[.bottom] + 1 }
            Text(Self.md(text)).fixedSize(horizontal: false, vertical: true)
        }
    }

    static func md(_ s: String) -> AttributedString {
        (try? AttributedString(markdown: s, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(s)
    }

    static func color(_ title: String) -> Color {
        switch title.lowercased() {
        case "baru", "new", "ditambahkan", "added": Theme.accent
        case "diperbaiki", "fixed": Theme.orange
        default: Theme.accent3
        }
    }

    /// "2026-11-30" → "30 Nov 2026" / "Nov 30, 2026"
    static func date(_ iso: String) -> String {
        let p = DateFormatter()
        p.dateFormat = "yyyy-MM-dd"
        p.locale = Locale(identifier: "en_US_POSIX")
        guard let d = p.date(from: iso) else { return iso }
        let f = DateFormatter()
        f.locale = Locale(identifier: L10n.shared.english ? "en_US" : "id_ID")
        f.dateFormat = L10n.shared.english ? "MMM d, yyyy" : "d MMM yyyy"
        return f.string(from: d)
    }
}
