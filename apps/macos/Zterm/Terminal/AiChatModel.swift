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

/// Satu percakapan AI untuk satu tab terminal, disimpan di memori sesi.
/// Kunci API tetap di core; kelas ini hanya mengirim pesan dan menerima teks.
@MainActor
@Observable
final class AiChat {
    struct Entry: Identifiable {
        let id = UUID()
        let role: String
        var text: String
    }

    private(set) var entries: [Entry] = []
    var includeContext = true
    var draft = ""
    private(set) var isStreaming = false
    private(set) var error: String?

    @ObservationIgnored private var bridge: AiStreamBridge?
    @ObservationIgnored private var generation = 0

    /// Kirim pertanyaan baru. Tidak melakukan apa pun bila kosong / sedang streaming.
    func send(in session: TerminalSession, model: AppModel) {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !isStreaming, !text.isEmpty else { return }
        guard model.aiReady else {
            error = L("Atur penyedia AI dulu di halaman Akun.")
            return
        }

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
    }

    func clear() {
        generation += 1
        bridge?.cancel()
        bridge = nil
        isStreaming = false
        error = nil
        draft = ""
        entries.removeAll()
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
            // Jangan sisakan gelembung asisten kosong saat permintaan gagal.
            if let last = entries.last, last.role == "assistant", last.text.isEmpty {
                entries.removeLast()
            }
        }
    }
}

enum AiChatUnavailable: LocalizedError {
    case locked
    var errorDescription: String? { L("Vault terkunci") }
}
