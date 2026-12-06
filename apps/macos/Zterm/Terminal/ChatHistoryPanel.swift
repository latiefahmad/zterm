import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Panel kanan untuk riwayat chat terenkripsi di Google Drive.
/// Percakapan dibuka read-only; "Lanjutkan" membuat fork baru untuk tab aktif.
struct ChatHistoryPanel: View {
    @Environment(AppModel.self) private var model

    @State private var list: ChatList?
    @State private var open: ChatConversation?
    @State private var openEntry: ChatEntry?
    @State private var loading = false
    @State private var loadingText = ""
    @State private var failure: String?
    @State private var needSignIn = false
    @State private var cacheBanner: String?
    @State private var signingIn = false
    @State private var confirmDelete = false
    @State private var generation = 0

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let cacheBanner {
                Text(cacheBanner)
                    .font(.system(size: 11))
                    .foregroundStyle(Theme.ink.opacity(0.7))
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(8)
                    .background(Theme.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .padding(.horizontal, 12)
                    .padding(.top, 10)
            }
            content
        }
        .background(Theme.panel)
        .task { await load() }
        .alert(L("Hapus riwayat chat"), isPresented: $confirmDelete) {
            Button(L("Hapus"), role: .destructive) { Task { await deleteOpen() } }
            Button(L("Batal"), role: .cancel) {}
        } message: {
            Text(L("Hapus percakapan ini? Tindakan ini tidak bisa dibatalkan."))
        }
    }

    // MARK: Header

    private var header: some View {
        HStack(spacing: 10) {
            ZStack {
                RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Theme.accent.opacity(0.14))
                PhosphorIcon(sf: "clock.arrow.circlepath", size: 14, tint: Theme.accent)
            }
            .frame(width: 32, height: 32)
            VStack(alignment: .leading, spacing: 1) {
                Text(L("Riwayat chat")).font(.system(size: 14, weight: .semibold)).lineLimit(1)
                Text(subtitle).font(.caption).foregroundStyle(Theme.ink.opacity(0.6)).lineLimit(1)
            }
            Spacer()
            IconButton(symbol: "arrow.clockwise", help: L("Muat ulang riwayat")) {
                Task { await load() }
            }
            IconButton(symbol: "xmark", help: L("Tutup panel riwayat")) {
                withAnimation(.zterm) { model.showChatHistory = false }
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 11)
    }

    private var subtitle: String {
        if open != nil { return L("Hanya baca") }
        guard let list else { return "" }
        return list.entries.isEmpty ? L("Belum ada riwayat") : L("{} percakapan", list.entries.count)
    }

    // MARK: Isi

    @ViewBuilder
    private var content: some View {
        if loading {
            loadingView
        } else if let open {
            detail(open)
        } else if let failure, let entry = openEntry {
            openError(failure, entry: entry)
        } else if let list {
            listView(list)
        } else {
            unavailable
        }
    }

    private var loadingView: some View {
        VStack(spacing: 10) {
            ProgressView().controlSize(.small)
            Text(loadingText).font(.system(size: 11.5)).foregroundStyle(Theme.ink.opacity(0.6))
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(.top, 30)
    }

    private func listView(_ list: ChatList) -> some View {
        ScrollView {
            LazyVStack(spacing: 8) {
                if list.entries.isEmpty {
                    emptyState
                } else {
                    ForEach(list.entries.sorted { $0.updatedAt > $1.updatedAt }, id: \.id) { entry in
                        entryCard(entry)
                    }
                }
            }
            .padding(14)
        }
    }

    private var emptyState: some View {
        VStack(spacing: 8) {
            PhosphorIcon(sf: "clock.arrow.circlepath", size: 26, tint: Theme.accent.opacity(0.85))
            Text(L("Belum ada riwayat chat")).font(.system(size: 13, weight: .semibold))
            Text(L("Percakapan tersimpan otomatis setelah jawaban AI selesai."))
                .font(.system(size: 11.5)).foregroundStyle(Theme.ink.opacity(0.6)).multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 30)
    }

    private func entryCard(_ entry: ChatEntry) -> some View {
        Button {
            Task { await openConversation(entry) }
        } label: {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(entry.title.isEmpty ? L("Percakapan") : entry.title)
                        .font(.system(size: 12.5, weight: .semibold))
                        .multilineTextAlignment(.leading)
                        .lineLimit(2)
                    Text("\(entry.source) · \(relative(entry.updatedAt))")
                        .font(.system(size: 10.5))
                        .foregroundStyle(Theme.ink.opacity(0.55))
                        .lineLimit(1)
                    Text(entry.deviceName)
                        .font(.system(size: 10.5))
                        .foregroundStyle(Theme.ink.opacity(0.45))
                        .lineLimit(1)
                }
                Spacer(minLength: 4)
                PhosphorIcon(sf: "chevron.right", size: 11, tint: Theme.ink.opacity(0.4))
                    .padding(.top, 2)
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Theme.card, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Theme.cardStroke))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(L("Buka percakapan"))
    }

    private func detail(_ conversation: ChatConversation) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Button { backToList() } label: {
                    HStack(spacing: 5) {
                        PhosphorIcon(sf: "chevron.left", size: 11)
                        Text(L("Kembali")).font(.system(size: 11.5))
                    }
                    .foregroundStyle(Theme.ink.opacity(0.65))
                }
                .buttonStyle(.plain)

                HStack(spacing: 7) {
                    Text(L("Hanya baca"))
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(Theme.accent)
                        .padding(.horizontal, 8).padding(.vertical, 3)
                        .background(Theme.accent.opacity(0.14), in: Capsule())
                    Text(conversation.title.isEmpty ? L("Percakapan") : conversation.title)
                        .font(.system(size: 14, weight: .semibold))
                        .fixedSize(horizontal: false, vertical: true)
                }
                Text("\(conversation.source) · \(openEntry?.deviceName ?? conversation.deviceName) · \(relative(conversation.updatedAt))")
                    .font(.system(size: 10.5))
                    .foregroundStyle(Theme.ink.opacity(0.55))
                    .fixedSize(horizontal: false, vertical: true)

                HStack(spacing: 7) {
                    Button { continueChat(conversation) } label: {
                        PhosphorLabel(sf: "play.fill", text: L("Lanjutkan"), size: 12)
                    }
                    .buttonStyle(PrimaryButtonStyle())
                    Button { Task { await export(conversation) } } label: {
                        PhosphorLabel(sf: "square.and.arrow.up", text: L("Ekspor"), size: 12)
                    }
                    .buttonStyle(SecondaryButtonStyle())
                    Spacer()
                    IconButton(symbol: "trash", help: L("Hapus riwayat chat"), tint: Theme.red) {
                        confirmDelete = true
                    }
                }

                Divider()

                if conversation.messages.isEmpty {
                    Text(L("Percakapan ini tidak berisi pesan."))
                        .font(.system(size: 11.5)).foregroundStyle(Theme.ink.opacity(0.6))
                } else {
                    ForEach(Array(conversation.messages.enumerated()), id: \.offset) { _, message in
                        if !message.content.isEmpty {
                            messageBubble(message)
                        }
                    }
                }
            }
            .padding(14)
        }
    }

    @ViewBuilder
    private func messageBubble(_ message: ChatMessage) -> some View {
        if message.role == "user" {
            HStack {
                Spacer(minLength: 36)
                Text(message.content)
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
                    Text("AI").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(Theme.ink.opacity(0.6))
                    Spacer()
                    IconButton(symbol: "copy", help: L("Salin jawaban")) {
                        let pb = NSPasteboard.general
                        pb.clearContents()
                        pb.setString(message.content, forType: .string)
                        model.flash(L("Jawaban disalin"))
                    }
                }
                Text(message.content)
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

    private var unavailable: some View {
        VStack(spacing: 9) {
            PhosphorIcon(sf: "cloud", size: 26, tint: Theme.accent.opacity(0.85))
            Text(L("Riwayat chat")).font(.system(size: 13, weight: .semibold))
            Text(failure ?? L("Masuk Google untuk membuka riwayat chat di perangkat lain."))
                .font(.system(size: 11.5))
                .foregroundStyle(Theme.ink.opacity(0.6))
                .multilineTextAlignment(.center)
                .textSelection(.enabled)
            if needSignIn {
                Button { Task { await signIn() } } label: {
                    PhosphorLabel(sf: "cloud", text: L("Masuk Google"), size: 12)
                }
                .buttonStyle(PrimaryButtonStyle())
                .disabled(signingIn)
            }
            Button(L("Coba lagi")) { Task { await load() } }
                .buttonStyle(SecondaryButtonStyle())
            Button(L("Buka pengaturan")) {
                withAnimation(.zterm) {
                    model.showChatHistory = false
                    model.activeSessionID = nil
                }
                model.section = .account
            }
            .buttonStyle(SecondaryButtonStyle())
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(20)
    }

    private func openError(_ message: String, entry: ChatEntry) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 9) {
                Button { backToList() } label: {
                    HStack(spacing: 5) {
                        PhosphorIcon(sf: "chevron.left", size: 11)
                        Text(L("Kembali")).font(.system(size: 11.5))
                    }
                    .foregroundStyle(Theme.ink.opacity(0.65))
                }
                .buttonStyle(.plain)
                PhosphorIcon(sf: "exclamationmark.triangle", size: 24, tint: Theme.orange)
                Text(L("Gagal membuka percakapan")).font(.system(size: 13, weight: .semibold))
                Text(message)
                    .font(.system(size: 11.5))
                    .foregroundStyle(Theme.ink.opacity(0.6))
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                if needSignIn {
                    Button { Task { await signInThenOpen(entry) } } label: {
                        PhosphorLabel(sf: "cloud", text: L("Masuk Google"), size: 12)
                    }
                    .buttonStyle(PrimaryButtonStyle())
                    .disabled(signingIn)
                }
                Button(L("Coba lagi")) { Task { await openConversation(entry) } }
                    .buttonStyle(SecondaryButtonStyle())
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(14)
        }
    }

    // MARK: Aksi

    @MainActor
    private func load() async {
        generation += 1
        let gen = generation
        open = nil
        openEntry = nil
        failure = nil
        needSignIn = false
        cacheBanner = nil
        loadingText = L("Memuat riwayat…")

        guard let archive = model.chats else {
            loading = false
            failure = L("Arsip chat belum siap. Buka vault lalu coba lagi.")
            return
        }

        // Cache tampil lebih dulu; Drive menyusul tanpa mengosongkan panel.
        if let cached = archive.cached() {
            list = cached
            loading = false
            cacheBanner = L("Daftar dari cache. Sinkron terakhir {}.", relative(cached.syncedAt))
        } else {
            loading = true
        }

        var token: String?
        var message: String?
        var auth = false
        do {
            token = try await model.chatToken()
        } catch {
            message = error.ztermMessage
            auth = isAuthError(error)
            if let e = error as? CoreError, case .GoogleScope = e { GoogleTokens.markDriveFileScope(false) }
        }

        var result: ChatList?
        if let token {
            do {
                result = try await archive.list(token: token)
            } catch {
                message = error.ztermMessage
                auth = auth || isAuthError(error)
                if let e = error as? CoreError, case .GoogleScope = e { GoogleTokens.markDriveFileScope(false) }
            }
        }
        guard gen == generation else { return }

        var fromCache = false
        if result == nil {
            result = archive.cached()
            fromCache = result != nil
        }
        loading = false
        guard let result else {
            failure = message ?? L("Masuk Google untuk membuka riwayat chat di perangkat lain.")
            needSignIn = auth || GoogleTokens.hasRefreshToken == false
            return
        }

        list = result
        needSignIn = false
        if result.fromCache || fromCache || message != nil {
            cacheBanner = L("Daftar dari cache. Sinkron terakhir {}.", relative(result.syncedAt))
        } else if result.unreadable > 0 {
            cacheBanner = L(
                "{} indeks perangkat tidak terbaca. Pastikan semua perangkat memakai vault dan kunci yang sama.",
                result.unreadable
            )
        } else {
            cacheBanner = nil
        }
    }

    @MainActor
    private func openConversation(_ entry: ChatEntry) async {
        guard let archive = model.chats else { return }
        generation += 1
        let gen = generation
        open = nil
        openEntry = entry
        failure = nil
        needSignIn = false
        loading = true
        loadingText = L("Membuka percakapan…")

        do {
            let token = try await model.chatToken()
            let conversation = try await archive.load(token: token, entry: entry)
            guard gen == generation else { return }
            loading = false
            open = conversation
            openEntry = entry
        } catch {
            guard gen == generation else { return }
            loading = false
            failure = error.ztermMessage
            needSignIn = isAuthError(error)
            if let e = error as? CoreError, case .GoogleScope = e { GoogleTokens.markDriveFileScope(false) }
        }
    }

    @MainActor
    private func export(_ conversation: ChatConversation) async {
        guard let archive = model.chats else { return }
        let panel = NSSavePanel()
        panel.nameFieldStringValue = chatExportName(conversation: conversation)
        if let markdown = UTType(filenameExtension: "md") {
            panel.allowedContentTypes = [markdown]
        }
        panel.canCreateDirectories = true
        panel.isExtensionHidden = false

        guard panel.runModal() == .OK, let url = panel.url else { return }

        do {
            try archive.exportMarkdown(conversation: conversation, path: url.path)
            model.flash(L("Disimpan ke {}", url.lastPathComponent))
        } catch {
            model.flash(L("Gagal mengekspor: {}", error.ztermMessage))
        }
    }

    @MainActor
    private func deleteOpen() async {
        guard let archive = model.chats, let entry = openEntry else { return }
        do {
            let token = try await model.chatToken()
            try await archive.delete(token: token, entry: entry)
            AiChat.forgetArchive(entry.id)
            model.flash(L("Riwayat dihapus"))
            open = nil
            openEntry = nil
            failure = nil
            await load()
        } catch {
            model.flash(L("Gagal menghapus riwayat: {}", error.ztermMessage))
        }
    }

    @MainActor
    private func signIn() async {
        guard !signingIn else { return }
        signingIn = true
        defer { signingIn = false }
        do {
            _ = try await model.signInGoogle()
            model.retryChatSaves()
            await load()
        } catch GoogleAuth.AuthError.cancelled {
        } catch {
            model.flash(error.ztermMessage)
        }
    }

    @MainActor
    private func signInThenOpen(_ entry: ChatEntry) async {
        guard !signingIn else { return }
        signingIn = true
        defer { signingIn = false }
        do {
            _ = try await model.signInGoogle()
            model.retryChatSaves()
        } catch GoogleAuth.AuthError.cancelled {
            return
        } catch {
            model.flash(error.ztermMessage)
            return
        }
        await openConversation(entry)
    }

    private func continueChat(_ conversation: ChatConversation) {
        guard let archive = model.chats else { return }
        model.continueChat(archive.forkConversation(original: conversation))
    }

    private func backToList() {
        generation += 1
        open = nil
        openEntry = nil
        failure = nil
        loading = false
    }

    // MARK: Bantuan

    private func relative(_ ms: Int64) -> String {
        guard ms > 0 else { return "-" }
        let date = Date(timeIntervalSince1970: TimeInterval(ms) / 1000)
        return date.formatted(.relative(presentation: .named, unitsStyle: .abbreviated))
    }

    private func isAuthError(_ error: Error) -> Bool {
        if let e = error as? DriveError, case .notSignedIn = e { return true }
        if let e = error as? CoreError {
            switch e {
            case .GoogleAuth, .GoogleScope: return true
            default: return false
            }
        }
        return false
    }
}
