import AppKit
import SwiftUI

/// Sheet pratinjau konteks terminal untuk AI: ANSI dibersihkan, rahasia disamarkan, siap disalin.
struct AiContextSheet: View {
    let session: TerminalSession
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @AppStorage(PrivacyKeys.hideAddresses) private var hideAddresses = true
    @State private var context: AiContext?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                PhosphorIcon(sf: "sparkle", size: 20, tint: Theme.accent)
                Text(L("Konteks untuk AI")).font(.title3.bold())
                Spacer()
                Button(L("Tutup")) { dismiss() }
            }

            Text(L("Pratinjau konteks terminal. Rahasia yang dikenali sudah disamarkan otomatis — periksa sekali lagi sebelum ditempel ke AI."))
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            if let ctx = context {
                HStack(spacing: 8) {
                    Badge(text: L("{} karakter", Int(ctx.capturedChars).formatted()), color: Theme.accent2)
                    if ctx.redactions > 0 {
                        Badge(text: L("{} rahasia disamarkan", ctx.redactions), color: Theme.orange)
                    } else {
                        Badge(text: L("Tidak ada rahasia terdeteksi"), color: .secondary)
                    }
                    if ctx.truncated {
                        Badge(text: L("Output lama dipotong"), color: Theme.orange)
                    }
                    Spacer()
                }

                if ctx.text.isEmpty {
                    Text(L("Belum ada output untuk dijadikan konteks."))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, minHeight: 300)
                        .background(Theme.field, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                } else {
                    ScrollView([.horizontal, .vertical]) {
                        Text(buildText(ctx))
                            .font(.system(size: 12, design: .monospaced))
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(10)
                    }
                    .frame(minHeight: 300, maxHeight: 400)
                    .background(Theme.field, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(Theme.cardStroke))
                }

                Text(L("Hanya teks di kotak ini yang disalin. Tidak ada data yang dikirim ke mana pun."))
                    .font(.caption)
                    .foregroundStyle(.secondary)

                HStack {
                    Spacer()
                    Button(L("Salin")) {
                        let pb = NSPasteboard.general
                        pb.clearContents()
                        pb.setString(buildText(ctx), forType: .string)
                        model.flash(L("Konteks AI disalin"))
                        dismiss()
                    }
                    .buttonStyle(PrimaryButtonStyle())
                    .keyboardShortcut(.defaultAction)
                    .disabled(ctx.text.isEmpty)
                }
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, minHeight: 300)
            }
        }
        .padding(24)
        .frame(width: 720, height: 620)
        .background(Theme.panel)
        .onAppear { context = session.aiContext() }
    }

    /// Header netral berbahasa Inggris supaya konteks siap ditempel ke AI mana pun.
    private func buildText(_ ctx: AiContext) -> String {
        let connection = session.isLocal
            ? "local shell"
            : session.host.displayAddress(hidden: hideAddresses)
        var lines = [
            "Zterm terminal context",
            "Host: \(session.host.title)",
            "Connection: \(connection)",
            "Captured: \(ctx.capturedChars) chars",
            "Redacted: \(ctx.redactions) secret\(ctx.redactions == 1 ? "" : "s")",
        ]
        if ctx.truncated { lines.append("Truncated: yes (older output omitted)") }
        return lines.joined(separator: "\n") + "\n\n" + ctx.text
    }
}
