import AppKit

/// Menahan penutupan app selama masih ada jawaban/arsip chat yang belum
/// terunggah. Setelah pengguna setuju, Zterm mencoba menyimpan dulu (maks 8 detik).
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    weak var model: AppModel?
    private var terminating = false

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let model, !model.updateBusy, model.anyUnsavedChats, !terminating else {
            return .terminateNow
        }

        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = L("Tutup Zterm?")
        alert.informativeText = L("Masih ada percakapan yang belum tersimpan ke Google Drive. Zterm akan mencoba menyimpannya sebelum menutup.")
        alert.addButton(withTitle: L("Tutup"))
        alert.addButton(withTitle: L("Batal"))
        guard alert.runModal() == .alertFirstButtonReturn else { return .terminateCancel }

        terminating = true
        Task { @MainActor in
            await model.flushChatSaves()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }
}
