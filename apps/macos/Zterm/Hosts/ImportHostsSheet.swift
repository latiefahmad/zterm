import AppKit
import SwiftUI

/// Impor host dari PuTTY, WinSCP, MobaXterm, `~/.ssh/config`, atau CSV sekaligus.
struct ImportHostsSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    @State private var sources: [ImportScan]?
    @State private var scan: ImportScan?
    @State private var hosts: [ImportedHost] = []
    @State private var picked: Set<Int> = []
    @State private var report: ImportReport?
    @State private var error: String?
    @State private var working = false

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let report {
                done(report)
            } else if let scan {
                preview(scan)
            } else {
                chooser
            }
        }
        .padding(24)
        .frame(width: 560)
        .animation(.zterm, value: scan?.location)
        .animation(.zterm, value: report?.added)
        .task {
            let found = await Task.detached { importDetect() }.value
            withAnimation(.zterm) { sources = found }
        }
    }

    // MARK: Langkah 1 - pilih sumber

    private var chooser: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(L("Impor host")).font(.title3.bold())
            Text(L("Pindahkan sesi dari aplikasi SSH lain sekaligus, tanpa mengisi satu per satu."))
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)

            VStack(spacing: 6) {
                if let sources {
                    ForEach(sources, id: \.location) { s in
                        Button { open(s) } label: {
                            sourceRow(icon: icon(s.format), title: s.title, detail: L("{} host", s.hosts.count))
                        }
                        .buttonStyle(.plain)
                    }
                } else {
                    HStack(spacing: 8) { ProgressView().controlSize(.small); Text(L("Mencari sesi di Mac ini.")) }
                        .font(.callout).foregroundStyle(.secondary).padding(10)
                }
                Button { pickFile() } label: {
                    sourceRow(icon: "file-arrow-down", title: L("Pilih file."),
                              detail: L("PuTTY/WinSCP .reg, WinSCP.ini, MobaXterm.ini/.mxtsessions, ssh config, CSV"))
                }
                .buttonStyle(.plain)
            }

            VStack(alignment: .leading, spacing: 4) {
                Text(L("Dari Windows")).font(.caption.bold()).foregroundStyle(.secondary)
                Text(L("PuTTY: `regedit` → ekspor `HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions`. WinSCP: Tools → Export/Backup Configuration. MobaXterm: klik kanan folder sesi → Export, atau salin `MobaXterm.ini`."))
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            .padding(12)
            .background(Theme.ink.opacity(0.04), in: RoundedRectangle(cornerRadius: 10))

            if let error {
                Text(error).font(.caption).foregroundStyle(.red).transition(.opacity)
            }
            HStack {
                Spacer()
                Button(L("Batal")) { dismiss() }.buttonStyle(SecondaryButtonStyle()).keyboardShortcut(.cancelAction)
            }
        }
    }

    private func sourceRow(icon: String, title: String, detail: String) -> some View {
        HStack(spacing: 12) {
            PhosphorIcon(name: icon, size: 16, tint: Theme.accent).frame(width: 26)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.system(size: 13, weight: .semibold))
                Text(detail).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            }
            Spacer()
            PhosphorIcon(name: "caret-right", size: 11).foregroundStyle(.tertiary)
        }
        .padding(.horizontal, 12).padding(.vertical, 10)
        .background(Theme.ink.opacity(0.05), in: RoundedRectangle(cornerRadius: 10))
        .contentShape(Rectangle())
    }

    private func icon(_ f: ImportFormat) -> String {
        switch f {
        case .openSsh: "terminal-window"
        case .putty: "desktop-tower"
        case .winScp: "folder"
        case .mobaXterm: "squares-four"
        case .csv: "table"
        }
    }

    private func pickFile() {
        let panel = NSOpenPanel()
        panel.showsHiddenFiles = true
        panel.allowsMultipleSelection = false
        panel.message = L("Pilih file ekspor PuTTY, WinSCP, MobaXterm, ssh config, atau CSV")
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            let data = try Data(contentsOf: url)
            open(try importParse(bytes: data, fileName: url.lastPathComponent))
        } catch {
            withAnimation(.zterm) { self.error = Lmsg(error.localizedDescription) }
        }
    }

    private func open(_ s: ImportScan) {
        error = nil
        let checked = model.importCheck(s.hosts)
        hosts = checked
        picked = Set(checked.indices.filter { !checked[$0].exists })
        scan = s
        if checked.isEmpty { error = L("Tidak ada sesi SSH di sumber ini") }
    }

    // MARK: Langkah 2 - pratinjau

    private func preview(_ s: ImportScan) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                IconButton(symbol: "chevron.left", help: L("Kembali")) { withAnimation(.zterm) { scan = nil; error = nil } }
                Text(L("Impor dari {}", s.title)).font(.title3.bold())
            }
            Group {
                if s.skipped > 0 {
                    Text(L("{} host SSH ditemukan — {} sesi non-SSH (RDP, FTP, Telnet, …) dilewati", hosts.count, s.skipped))
                } else {
                    Text(L("{} host SSH ditemukan", hosts.count))
                }
            }
            .font(.callout).foregroundStyle(.secondary)

            ScrollView {
                VStack(spacing: 2) {
                    ForEach(hosts.indices, id: \.self) { i in row(i) }
                }
                .padding(4)
            }
            .frame(height: 320)
            .background(Theme.ink.opacity(0.04), in: RoundedRectangle(cornerRadius: 12))

            if let error {
                Text(error).font(.caption).foregroundStyle(.red)
            }
            HStack {
                let selectable = hosts.indices.filter { !hosts[$0].exists }
                Button(picked.count == selectable.count ? L("Batal pilih") : L("Pilih semua")) {
                    picked = picked.count == selectable.count ? [] : Set(selectable)
                }
                .buttonStyle(SecondaryButtonStyle())
                .disabled(selectable.isEmpty)
                Spacer()
                Button(L("Batal")) { dismiss() }.buttonStyle(SecondaryButtonStyle()).keyboardShortcut(.cancelAction)
                Button(working ? L("Mengimpor.") : L("Impor {} host", picked.count)) { runImport() }
                    .buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
                    .disabled(picked.isEmpty || working)
            }
        }
    }

    private func row(_ i: Int) -> some View {
        let h = hosts[i]
        let on = picked.contains(i)
        return Button {
            if on { picked.remove(i) } else { picked.insert(i) }
        } label: {
            HStack(spacing: 10) {
                PhosphorIcon(name: h.exists || on ? "check-square" : "square", size: 14,
                             tint: h.exists ? .secondary : (on ? Theme.accent : .secondary))
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: 6) {
                        Text(h.label).font(.system(size: 13, weight: .medium)).lineLimit(1)
                        if let g = h.group, !g.isEmpty { Text(g).font(.system(size: 11)).foregroundStyle(.tertiary).lineLimit(1) }
                    }
                    Text(address(h)).font(.system(size: 11, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer()
                if h.keyPath != nil { badge("key", L("Private key ikut diimpor ke Keychain")) }
                if h.password != nil { badge("lock-simple", L("Password tersimpan ikut diimpor")) }
                if h.jump != nil { badge("arrows-left-right", L("Lewat jump host {}", h.jump ?? "")) }
                if h.exists { Text(L("sudah ada")).font(.caption).foregroundStyle(.tertiary) }
            }
            .padding(.horizontal, 10).padding(.vertical, 6)
            .contentShape(Rectangle())
            .opacity(h.exists ? 0.55 : 1)
        }
        .buttonStyle(.plain)
        .disabled(h.exists)
    }

    private func badge(_ icon: String, _ help: String) -> some View {
        PhosphorIcon(name: icon, size: 11).foregroundStyle(.secondary).help(help)
    }

    private func address(_ h: ImportedHost) -> String {
        let user = h.username.isEmpty ? "" : "\(h.username)@"
        return h.port == 22 ? "\(user)\(h.hostname)" : "\(user)\(h.hostname):\(h.port)"
    }

    private func runImport() {
        working = true
        defer { working = false }
        do {
            let r = try model.importHosts(picked.sorted().map { hosts[$0] })
            withAnimation(.zterm) { report = r }
        } catch {
            self.error = Lmsg(error.localizedDescription)
        }
    }

    // MARK: Langkah 3 - selesai

    private func done(_ r: ImportReport) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                PhosphorIcon(name: "check-circle", size: 24, tint: Color(hex: "#4ADE80"))
                Text(L("{} host diimpor", r.added)).font(.title3.bold())
            }
            VStack(alignment: .leading, spacing: 4) {
                if r.keysAdded > 0 { Text(L("{} SSH key masuk Keychain", r.keysAdded)) }
                if r.skipped > 0 { Text(L("{} host dilewati karena sudah ada", r.skipped)) }
            }
            .font(.callout).foregroundStyle(.secondary)
            if !r.warnings.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("Perlu dicek")).font(.caption.bold()).foregroundStyle(.orange)
                    ScrollView {
                        VStack(alignment: .leading, spacing: 4) {
                            ForEach(r.warnings, id: \.self) { w in
                                Text(Lmsg(w)).font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                    }
                    .frame(maxHeight: 140)
                }
                .padding(12)
                .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
            }
            HStack {
                Spacer()
                Button(L("Selesai")) { dismiss() }.buttonStyle(PrimaryButtonStyle()).keyboardShortcut(.defaultAction)
            }
        }
    }
}
