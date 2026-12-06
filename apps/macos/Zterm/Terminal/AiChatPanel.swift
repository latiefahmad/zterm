import AppKit
import SwiftUI

/// Panel kanan untuk chat AI per tab terminal. Percakapan hanya di memori sesi.
struct AiChatPanel: View {
    @Environment(AppModel.self) private var model
    let session: TerminalSession

    private var chat: AiChat { session.aiChat }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            messages
            Divider()
            composer
        }
        .background(Theme.panel)
    }

    // MARK: Header

    private var header: some View {
        HStack(spacing: 10) {
            ZStack {
                RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Theme.accent.opacity(0.14))
                PhosphorIcon(sf: "sparkles", size: 14, tint: Theme.accent)
            }
            .frame(width: 32, height: 32)
            VStack(alignment: .leading, spacing: 1) {
                Text(L("Chat AI")).font(.system(size: 14, weight: .semibold)).lineLimit(1)
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(chat.saveError == nil ? Theme.ink.opacity(0.6) : Theme.orange)
                    .lineLimit(1)
                    .help(chat.saveError ?? "")
            }
            Spacer()
            if chat.saveError != nil, chat.hasPendingSave {
                IconButton(symbol: "arrow.clockwise", help: L("Coba simpan lagi")) {
                    chat.retrySave()
                }
            }
            IconButton(symbol: "clock.arrow.circlepath", help: L("Riwayat chat")) {
                withAnimation(.zterm) { model.showChatHistory = true }
            }
            IconButton(symbol: "plus", help: L("Percakapan baru")) {
                withAnimation(.zterm) { chat.clear() }
            }
            IconButton(symbol: "xmark", help: L("Tutup panel chat")) {
                withAnimation(.zterm) { model.showAiChat = false }
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 11)
    }

    private var subtitle: String {
        if chat.isStreaming { return L("Menjawab…") }
        if chat.hasPendingSave {
            return chat.isSaving ? L("Menyimpan…") : L("Belum tersimpan")
        }
        let s = model.aiSettings
        if s.hasKey, !s.model.isEmpty { return s.model }
        return L("Belum diatur")
    }

    // MARK: Pesan

    private var messages: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    if chat.entries.isEmpty {
                        emptyState
                    } else {
                        ForEach(Array(chat.entries.enumerated()), id: \.element.id) { i, entry in
                            bubble(entry, index: i)
                        }
                    }
                    Color.clear.frame(height: 1).id("bottom")
                }
                .padding(14)
            }
            .onChange(of: chat.entries.count) { _, _ in scroll(proxy) }
            .onChange(of: chat.entries.last?.text.count) { _, _ in scroll(proxy) }
            .onAppear { scroll(proxy, animated: false) }
        }
    }

    private var emptyState: some View {
        VStack(spacing: 8) {
            PhosphorIcon(sf: "sparkles", size: 26, tint: Theme.accent.opacity(0.85))
            Text(L("Belum ada percakapan")).font(.system(size: 13, weight: .semibold))
            Text(L("Tanya tentang perintah, error, atau isi terminal."))
                .font(.system(size: 11.5)).foregroundStyle(.secondary).multilineTextAlignment(.center)
            if !model.aiReady {
                Text(L("Atur penyedia AI dulu di halaman Akun."))
                    .font(.system(size: 11.5)).foregroundStyle(.secondary).multilineTextAlignment(.center)
                    .padding(.top, 2)
                Button(L("Buka pengaturan")) {
                    withAnimation(.zterm) {
                        model.showAiChat = false
                        model.activeSessionID = nil
                    }
                    model.section = .account
                }
                .buttonStyle(SecondaryButtonStyle())
                .padding(.top, 2)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 30)
    }

    @ViewBuilder
    private func bubble(_ entry: AiChat.Entry, index: Int) -> some View {
        if entry.role == "user" {
            HStack {
                Spacer(minLength: 36)
                Text(entry.text)
                    .font(.system(size: 12.5))
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 11).padding(.vertical, 8)
                    .background(Theme.accent.opacity(0.16), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            }
        } else {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 6) {
                    PhosphorIcon(sf: "sparkles", size: 11, tint: Theme.accent)
                    Text("AI").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(.secondary)
                    Spacer()
                    IconButton(symbol: "copy", help: L("Salin jawaban")) {
                        let pb = NSPasteboard.general
                        pb.clearContents()
                        pb.setString(chat.entries[index].text, forType: .string)
                        model.flash(L("Jawaban disalin"))
                    }
                }
                Text(entry.text.isEmpty ? "…" : entry.text)
                    .font(.system(size: 12.5))
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(10)
            .background(Theme.card, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Theme.cardStroke))
        }
    }

    private func scroll(_ proxy: ScrollViewProxy, animated: Bool = true) {
        DispatchQueue.main.async {
            if animated {
                withAnimation(.easeOut(duration: 0.18)) { proxy.scrollTo("bottom", anchor: .bottom) }
            } else {
                proxy.scrollTo("bottom", anchor: .bottom)
            }
        }
    }

    // MARK: Composer

    private var composer: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let error = chat.error {
                Text(error)
                    .font(.system(size: 11.5))
                    .foregroundStyle(Theme.orange)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Theme.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            }
            HStack(spacing: 6) {
                Toggle(isOn: Binding(get: { chat.includeContext }, set: { chat.includeContext = $0 })) {
                    Text(L("Sertakan konteks terminal")).font(.system(size: 11.5)).foregroundStyle(.secondary)
                }
                .toggleStyle(.checkbox)
                Spacer()
                IconButton(symbol: "eye", help: L("Pratinjau konteks")) {
                    model.openAiContext(for: session)
                }
            }
            TextEditor(text: Binding(get: { chat.draft }, set: { chat.draft = $0 }))
                .font(.system(size: 12.5))
                .scrollContentBackground(.hidden)
                .padding(6)
                .frame(minHeight: 58, maxHeight: 120)
                .background(Theme.field, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Theme.cardStroke))
                .onKeyPress(.return) {
                    if NSEvent.modifierFlags.contains(.shift) { return .ignored }
                    send()
                    return .handled
                }
            HStack {
                Spacer()
                if chat.isStreaming {
                    Button { chat.stop() } label: {
                        PhosphorLabel(sf: "stop.fill", text: L("Hentikan"), size: 12, tint: Theme.orange)
                    }
                    .buttonStyle(SecondaryButtonStyle())
                } else {
                    Button { send() } label: {
                        PhosphorLabel(sf: "paperplane", text: L("Kirim"), size: 12)
                    }
                    .buttonStyle(PrimaryButtonStyle())
                    .disabled(chat.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
        .padding(12)
    }

    private func send() {
        chat.send(in: session, model: model)
    }
}
