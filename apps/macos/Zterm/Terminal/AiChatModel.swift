import Foundation
import Observation

/// Jembatan streaming core → UI. Potongan teks diantrekan ke main thread.
final class AiStreamBridge: AiStreamSink, @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private let push: @MainActor (String) -> Void

    init(push: @escaping @MainActor (String) -> Void) { self.push = push }

    func cancel() {
        lock.lock()
        cancelled = true
        lock.unlock()
    }

    var wasCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }

    func isCancelled() -> Bool { wasCancelled }

    func onDelta(text: String) {
        Task { @MainActor [push] in push(text) }
    }
}

/// Satu percakapan AI untuk satu tab terminal. Isi chat tampil dari memori,
/// sedangkan arsip terenkripsi disimpan ke Google Drive setelah tiap jawaban.
/// Kunci API tetap di core; kelas ini hanya mengirim pesan dan menerima teks.
@MainActor
@Observable
final class AiChat {
    struct Entry: Identifiable {
        let id = UUID()
        let role: String
        var text: String
    }

    private struct Pending {
        var conversation: ChatConversation
        var fileId: String?
    }

    private struct WeakChat {
        weak var chat: AiChat?
    }

    private static var instances: [WeakChat] = []

    private(set) var entries: [Entry] = []
    var includeContext = true
    var draft = ""
    private(set) var isStreaming = false
    private(set) var error: String?
    private(set) var saveError: String?
    private(set) var isSaving = false

    @ObservationIgnored private weak var app: AppModel?
    @ObservationIgnored private let source: String
    @ObservationIgnored private var bridge: AiStreamBridge?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var conversation: ChatConversation?
    @ObservationIgnored private var fileID: String?
    @ObservationIgnored private var pending: [Pending] = []
    @ObservationIgnored private var deleted: Set<String> = []
    @ObservationIgnored private var retryTask: Task<Void, Never>?
    @ObservationIgnored private var disposed = false

    init(source: String, app: AppModel?) {
        self.source = source.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "Zterm" : source.trimmingCharacters(in: .whitespacesAndNewlines)
        self.app = app
        Self.instances.append(WeakChat(chat: self))
    }

    /// ID arsip percakapan aktif, nil bila belum ada pesan yang disimpan.
    var conversationID: String? { conversation?.id }

    /// Ada jawaban yang belum tersimpan atau masih berjalan (dipakai sebelum menutup app).
    var hasPendingSave: Bool { !pending.isEmpty || isSaving }

    /// Semua tab (termasuk yang sudah ditutup) masih punya jawaban/arsip yang belum terunggah.
    static var anyUnsaved: Bool {
        all.contains { $0.isStreaming || $0.hasPendingSave }
    }

    /// Hentikan semua jawaban yang berjalan; isi parsial tetap disimpan.
    static func stopStreamingAll() {
        for chat in all where chat.isStreaming { chat.stop() }
    }

    /// Coba lagi semua antrean simpan (mis. setelah login Google).
    static func retryAllSaves() {
        for chat in all { chat.retrySave() }
    }

    /// Arsip dihapus: buang antrean simpan dan lepaskan percakapan aktif dari arsip itu.
    static func forgetArchive(_ id: String) {
        for chat in all { chat.forgetArchiveCore(id) }
    }

    /// Vault terkunci: hentikan semua timer, termasuk tab yang sudah ditutup.
    static func shutdownAll() {
        for chat in all { chat.shutdown() }
    }

    private static var all: [AiChat] {
        instances.removeAll { $0.chat == nil }
        return instances.compactMap(\.chat)
    }

    /// Kirim pertanyaan baru. Tidak melakukan apa pun bila kosong / sedang streaming.
    func send(in session: TerminalSession, model: AppModel) {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !isStreaming, !text.isEmpty else { return }
        guard model.aiReady else {
            error = L("Atur penyedia AI dulu di halaman Akun.")
            return
        }

        app = model
        var history = entries.map { ChatMessage(role: $0.role, content: $0.text) }
        history.append(ChatMessage(role: "user", content: text))
        entries.append(Entry(role: "user", text: text))
        entries.append(Entry(role: "assistant", text: ""))
        draft = ""
        error = nil
        isStreaming = true

        var context: String?
        if includeContext {
            let ctx = session.aiContext()
            if !ctx.text.isEmpty { context = ctx.text }
        }

        generation += 1
        let gen = generation
        let bridge = AiStreamBridge { [weak self] delta in
            self?.append(delta, gen: gen)
        }
        self.bridge = bridge

        Task { [weak self] in
            guard let self else { return }
            do {
                let full = try await model.streamAi(messages: history, context: context, sink: bridge)
                self.finish(gen: gen, error: nil, full: full)
            } catch {
                let message = bridge.wasCancelled ? nil : error.ztermMessage
                self.finish(gen: gen, error: message, full: nil)
            }
        }
    }

    func stop() {
        guard isStreaming else { return }
        generation += 1
        bridge?.cancel()
        bridge = nil
        isStreaming = false
        dropEmptyAssistant()
        persist()
    }

    /// Mulai percakapan baru. Arsip lama tetap ada di riwayat sampai dihapus manual.
    func clear() {
        if isStreaming { stop() } else { persist() }

        generation += 1
        bridge?.cancel()
        bridge = nil
        isStreaming = false
        error = nil
        draft = ""
        entries.removeAll()
        conversation = nil
        fileID = nil
        saveError = nil
        retryTask?.cancel()
        retryTask = nil
    }

    /// Pakai percakapan hasil fork dari riwayat sebagai percakapan aktif.
    func adopt(_ fork: ChatConversation, model: AppModel) {
        app = model
        if isStreaming { stop() } else { persist() }

        generation += 1
        bridge?.cancel()
        bridge = nil
        isStreaming = false
        error = nil
        draft = ""
        conversation = fork
        fileID = nil
        entries.removeAll()
        for m in fork.messages where m.content.isEmpty == false {
            guard m.role == "user" || m.role == "assistant" else { continue }
            entries.append(Entry(role: m.role, text: m.content))
        }
        saveError = nil
        retryTask?.cancel()
        retryTask = nil
        if !entries.isEmpty { persist() }
    }

    /// Coba lagi simpan tanpa menunggu timer (mis. setelah login Google).
    func retrySave() {
        guard !disposed, !pending.isEmpty else { return }
        retryTask?.cancel()
        retryTask = nil
        saveLoop()
    }

    func shutdown() {
        disposed = true
        retryTask?.cancel()
        retryTask = nil
        bridge?.cancel()
        bridge = nil
        isStreaming = false
    }

    private func forgetArchiveCore(_ id: String) {
        deleted.insert(id)
        pending.removeAll { $0.conversation.id == id }
        if conversation?.id == id {
            conversation = nil
            fileID = nil
        }
        saveError = nil
        if pending.isEmpty {
            retryTask?.cancel()
            retryTask = nil
        }
    }

    private func append(_ delta: String, gen: Int) {
        guard gen == generation, isStreaming, let last = entries.last, last.role == "assistant" else { return }
        entries[entries.count - 1].text += delta
    }

    private func finish(gen: Int, error: String?, full: String?) {
        guard gen == generation else { return }
        bridge = nil
        isStreaming = false
        if let full, !full.isEmpty, let last = entries.last, last.role == "assistant" {
            entries[entries.count - 1].text = full
        }
        if let error {
            self.error = error
        }
        dropEmptyAssistant()
        persist()
    }

    /// Jangan sisakan gelembung asisten kosong saat permintaan gagal/dihentikan.
    private func dropEmptyAssistant() {
        if let last = entries.last, last.role == "assistant", last.text.isEmpty {
            entries.removeLast()
        }
    }

    // MARK: Arsip

    /// Salin isi chat ke model arsip lalu antrekan simpan.
    private func persist() {
        guard !disposed, let app, let archive = app.chats, !entries.isEmpty else { return }

        var conv = conversation ?? archive.newConversation(source: source)
        var messages: [ChatMessage] = []
        for e in entries where !e.text.isEmpty {
            messages.append(ChatMessage(role: e.role, content: e.text))
        }
        guard !messages.isEmpty else { return }

        if conv.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           let first = entries.first(where: { $0.role == "user" && !$0.text.isEmpty }) {
            conv.title = chatTitle(text: first.text)
        }
        conv.messages = messages
        conversation = conv
        enqueue(conv)
        saveLoop()
    }

    /// Antrekan snapshot terbaru; snapshot lama untuk percakapan yang sama diganti.
    private func enqueue(_ conv: ChatConversation) {
        guard !deleted.contains(conv.id) else { return }
        let index = pending.firstIndex { $0.conversation.id == conv.id }
        let fileID = index.map { pending[$0].fileId } ?? self.fileID
        let item = Pending(conversation: conv, fileId: fileID)
        if let index {
            pending[index] = item
        } else {
            pending.append(item)
        }
        retryTask?.cancel()
        retryTask = nil
    }

    private func saveLoop() {
        guard !disposed, !isSaving, !pending.isEmpty else { return }
        isSaving = true
        Task { await runSaves() }
    }

    private func runSaves() async {
        var waiting = false
        while !disposed, !pending.isEmpty {
            guard let app, let archive = app.chats else {
                saveError = L("Vault terkunci")
                waiting = true
                break
            }

            let item = pending.removeFirst()
            guard !item.conversation.messages.isEmpty else { continue }
            do {
                let token = try await app.chatToken()
                guard !disposed else { break }
                let result = try await archive.save(token: token, conversation: item.conversation, fileId: item.fileId)
                guard !disposed else { break }
                if result.deleted {
                    forgetArchiveCore(item.conversation.id)
                    continue
                }
                if conversation?.id == item.conversation.id { fileID = result.entry.fileId }
                updateQueuedFileID(result.entry.fileId, conversationID: item.conversation.id)
                if let indexError = result.indexError, !indexError.isEmpty {
                    saveError = indexError
                    requeue(item, fileID: result.entry.fileId)
                    waiting = true
                    break
                }
                saveError = nil
            } catch {
                guard !disposed else { break }
                if deleted.contains(item.conversation.id) { continue }
                saveError = error.ztermMessage
                requeue(item, fileID: item.fileId)
                waiting = true
                break
            }
        }

        isSaving = false
        if waiting, !disposed, !pending.isEmpty {
            scheduleRetry()
        } else if !pending.isEmpty, !disposed {
            saveLoop()
        }
    }

    /// Kembalikan snapshot yang gagal, kecuali sudah ada snapshot lebih baru.
    private func requeue(_ item: Pending, fileID: String?) {
        guard !pending.contains(where: { $0.conversation.id == item.conversation.id }) else { return }
        pending.insert(Pending(conversation: item.conversation, fileId: fileID), at: 0)
    }

    private func updateQueuedFileID(_ fileID: String, conversationID: String) {
        for i in pending.indices where pending[i].conversation.id == conversationID {
            pending[i].fileId = fileID
        }
    }

    private func scheduleRetry() {
        guard !disposed else { return }
        retryTask?.cancel()
        retryTask = Task {
            try? await Task.sleep(for: .seconds(30))
            guard !Task.isCancelled, !self.disposed else { return }
            self.retryTask = nil
            self.retrySave()
        }
    }
}

enum AiChatUnavailable: LocalizedError {
    case locked
    var errorDescription: String? { L("Vault terkunci") }
}
