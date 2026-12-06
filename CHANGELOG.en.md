# Changelog

All notable changes to Zterm. Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), versions follow [Semantic Versioning](https://semver.org/).

Download the latest version: [Releases](https://github.com/latiefahmad/zterm/releases/latest) · Website: [latief.id/zterm](https://latief.id/zterm/)

---

## [1.4.0] - 2026-12-06

AI chat history is now stored encrypted, can be opened from other devices, and exported as Markdown.

### Added

- **Chat history** - every AI answer is saved automatically as an encrypted archive in the **Zterm Chat** folder on Google Drive, including partial answers when stopped or failed. Conversations open read-only from the History panel; **Continue** creates a new forked conversation without changing the original archive. Conversations can also be exported as local Markdown or deleted permanently.
- **Google sign-in on Linux** - connect a Google account via OAuth in Settings to save and open chat history. The refresh token is stored encrypted in the vault, while archives and indexes stay encrypted on Google Drive.

### Fixed

- **Chat history saving** - Google Drive requests that hit `429`/`5xx` are retried with `Retry-After` and backoff; a full Drive quota shows a dedicated message. A **Try saving again** button is available in the chat panel on all three platforms.
- **Chat history list** - the metadata cache appears first when Drive is slow, orphaned archives left after deletion are cleaned up when the list loads, and indexes from a different vault/key are marked with a clear warning.
- **CI** - core tests, the mock Google Drive flow, and Linux app tests now run in GitHub Actions.

[1.4.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.4.0

## [1.3.0] - 2026-12-03

Import hosts from other SSH apps and version history on the About page.

### Added

- **Host import** - move sessions from PuTTY, WinSCP, MobaXterm, `~/.ssh/config`, and Termius-style CSV all at once on macOS and Windows. Non-SSH sessions and duplicate hosts are skipped; OpenSSH/`.ppk` private keys, WinSCP passwords, and ProxyJump are imported when available.
- **Version history** - the **Version history** link in the macOS and Windows About footer opens the change list for every release, following the app language. English release notes are now available in `CHANGELOG.en.md`.

[1.3.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.3.0

## [1.2.3] - 2026-11-30

Large SFTP downloads now survive interruptions and can be resumed.

### Fixed

- **Large SFTP downloads** - request timeout raised and parallel reads reduced so slow links no longer stop at 3.4 MB. Downloads now use a `.part` file, resume from the last byte, verify the server file's size and mtime, then rename atomically. Partial files are kept when the network fails or the transfer is cancelled so they can be resumed; partial files are discarded if the server file changes.
- **SFTP transfers** - interrupted downloads are now clearly marked and can be resumed with the **Retry** button on Windows and macOS. Partial files can also be deleted right from the transfer row, including when the destination folder already has a file with the same name.
- **Disk space** - downloads stop with a clear message before the disk is full, instead of failing mid-file.

[1.2.3]: https://github.com/latiefahmad/zterm/releases/tag/v1.2.3

## [1.2.2] - 2026-11-28

A new, compact About page that is consistent across macOS, Windows, and Linux.

### Changed

- **About page** - terminal-framed hero with logo, version, core badge, and update status; **Explore** and **Under the hood** panels; footer with privacy and terms links plus a **Support me** button
- **Windows** - all content still fits on one screen without scrolling and scales when the window shrinks; dot-grid background and mint glow match macOS
- **macOS** - language picker and **Support me** button now live in the About page footer
- **Linux (beta)** - new About page in the sidebar; version card shows official releases and release notes (no update button), Sync row mentions local storage because sync is not available

### Fixed

- **Log file viewer** - log offset now advances correctly; previously the size marker could not be read so the log file kept reloading the same chunk

### Platform

- **macOS 15+** - universal (Apple Silicon & Intel)
- **Windows 10/11** - x64 and ARM64
- **Linux (beta)** - x86_64 and ARM64

[1.2.2]: https://github.com/latiefahmad/zterm/releases/tag/v1.2.2

## [1.2.1] - 2026-11-27

Fixes the Windows auto-update crash that happened before downloading.

> **IMPORTANT — Windows 1.1.1 / 1.2.0**
>
> The update button in those versions crashed before downloading. Install 1.2.1 manually **once**:
>
> - **x64:** [Zterm-win-x64.exe](https://github.com/latiefahmad/zterm/releases/latest/download/Zterm-win-x64.exe)
> - **ARM64:** [Zterm-win-arm64.exe](https://github.com/latiefahmad/zterm/releases/latest/download/Zterm-win-arm64.exe)
>
> After 1.2.1 is installed, future updates run automatically.

### Fixed

- **Windows update** - progress bar no longer triggers a WinUI crash; download, silent install, and relaunching Zterm work normally
- **Update resilience** - a UI render failure no longer cancels the download; status is reset, errors are written to `updates/update.log`, and **Download manually** / **Retry** buttons are available
- **Windows asset migration** - 1.2.1 assets are named `Zterm-win-x64.exe` and `Zterm-win-arm64.exe`; the old checker no longer tries to install through the broken path and opens the releases page instead
- **About page** - all content fits on one screen without scrolling and adapts to the window size; **Support me** button in the bottom-right corner goes to saweria.co/latiefahmad

### Notes

- **Windows 1.1.1/1.2.0** must install 1.2.1 manually once. This is unavoidable because the broken updater is already installed in those versions.
- After 1.2.1, future updates are automatic and Zterm reopens after installation.

[1.2.1]: https://github.com/latiefahmad/zterm/releases/tag/v1.2.1

## [1.2.0] - 2026-11-27

A saved host login password can now be filled directly at the sudo prompt, without retyping it and without leaking it into history or other sessions.

### Added

- **Fill sudo password (macOS & Windows)** - when a `[sudo] password for <user>:` or `[sudo] kata sandi untuk <user>:` prompt appears for the saved host user, Zterm offers the host login password; press Tab or click to fill, Esc to dismiss
- **Never automatic** - the offer only appears for a matching host user, is not offered for `su` or regular SSH login prompts, and the password never enters command history or broadcast
- **Follows Autocomplete setting** - the offer only appears when terminal command suggestions are enabled

### Notes

- This fills the host login password. If the sudo password is different, type it manually as usual.

[1.2.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.2.0

## [1.1.1] - 2026-11-26

Auto-update now actually installs the new version and reopens Zterm, with smooth download progress.

### Fixed

- **Download progress** - progress reports are throttled and the bar is animated, so it no longer feels choppy; the sidebar and About page are not redrawn for every data chunk
- **Automatic install (Windows)** - the installer runs directly in silent mode, closes leftover Zterm processes, installs, then reopens Zterm through the `[Run]` entry; no longer depends on a `.cmd` helper that could wait for the parent process forever
- **Automatic install (macOS)** - the helper waits for the process with a timeout, logs installation steps to `update.log`, and still reopens Zterm if replacing the bundle fails

### Notes

- Users on 1.1.0 or older must install 1.1.1 manually once; subsequent auto-updates use the new flow.

[1.1.1]: https://github.com/latiefahmad/zterm/releases/tag/v1.1.1

## [1.1.0] - 2026-11-26

Security dialog when a server key changes, plus deleting all keys for one host from Known Hosts.

### Added

- **Host key changed** - SFTP on macOS and Windows shows the old and new fingerprints side by side, with a **Replace key** action and a shortcut to Known Hosts
- **Known Hosts** - delete all keys for one host at once (including hashed entries), with explicit confirmation and a `known_hosts.old` backup

### Changed

- **Core** - `HostKeyChanged` carries the host, port, fingerprints, and old/new key types; `known_hosts` path consistently uses `HOME` then `USERPROFILE`
- **Security** - Replace key is never the default button; Cancel/Escape remains the safe action

### Platform

- **macOS 15+** - universal (Apple Silicon & Intel)
- **Windows 10/11** - x64 and ARM64
- **Linux (beta)** - x86_64 and ARM64

[1.1.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.1.0

## [1.0.1] - 2026-11-25

Visual refresh for macOS, Windows, and Linux (beta). All icons now use Phosphor Duotone, with neutral surfaces, thin borders, and badge-style status.

### Changed

- **New interface** — Phosphor Duotone icons across macOS, Windows, and Linux, standardized icon sizes, excessive gradients and glows removed, Zterm's teal accent kept
- **Dashboard & sidebar** — new layout with server cards, dot/badge status, and more compact navigation on macOS and Windows
- **Linux (beta)** — sidebar, onboarding, Hosts, Keychain, Snippets, editor, and terminal tabs use Phosphor Duotone; 174 symbolic SVG icons are bundled in the AppImage and Flatpak

### Fixed

- macOS: Account page failed to build because of a `PageHeader` without an action
- macOS: Dashboard refreshes the host list when a host is added, changed, or deleted
- Linux: icons are still found when the release build runs directly from the repo

### Platform

- **macOS 15+** — universal (Apple Silicon & Intel)
- **Windows 10/11** — x64 and ARM64
- **Linux (beta)** — x86_64 and ARM64

[1.0.1]: https://github.com/latiefahmad/zterm/releases/tag/v1.0.1

## [1.0.0] - 2026-11-24

Zterm's first release for macOS, Windows, and Linux (beta). One native app for all server work: SSH terminal, SFTP, Docker, databases, local servers, and team collaboration.

### Added

- **Hosts & terminal** — multi-tab SSH connections, local terminal, autocomplete, server info, 2–4 panel split, and broadcast to all panels
- **Dashboard** — CPU, RAM, disk, uptime, and network for all servers on one screen, refreshed every 5 seconds, with notifications when a server goes down or fills up
- **Run commands on many servers** — one command in parallel to dozens of servers, complete with exit code, output, and duration per server
- **Server Manager** — htop-style processes, systemd services, crontab with human-language presets, plus journalctl and file logs
- **SFTP** — dual pane, drag & drop, progress and cancel button, file management and chmod, built-in editor with line numbers and search, and open-with option
- **phpMyAdmin-style database** — MySQL, MariaDB, PostgreSQL, SQL Server, SQLite, Redis, MongoDB, ClickHouse, and 15 cloud service presets; browse, structure, per-column search, SQL with history, CSV export
- **Database backup & restore** — one click or scheduled, `.gz` compression, keep the last N backups, and optional upload to Google Drive
- **Docker** — containers per Compose project, live CPU/RAM details, clickable ports, running logs, shell inside containers, plus image, volume, and network management
- **Local Server** — Apache or Nginx + PHP 8.4, MySQL 8.4, PostgreSQL 17, and MongoDB 8 on your own computer, with on-demand component downloads
- **Team** — share encrypted hosts with coworkers through Google Drive, with X25519 team keys and Ed25519 admin signatures
- **Keychain & tunnels** — generate or import SSH keys, local/remote/SOCKS port forwarding, per-host SOCKS5/HTTP proxy, snippets, known hosts, and session history
- **Interface** — dark and light mode, 7 terminal themes, Indonesian and English, and masked server addresses
- **Linux (beta)** — AppImage for x86_64 and ARM64 with GTK4, libadwaita, and VTE
- **In-app updates** — Windows and macOS download, verify SHA-256, install, and reopen Zterm automatically; choose **Update now** or **Later**, with download progress in the sidebar and About page

### Security

- Vault encrypted with Argon2id + XChaCha20-Poly1305, no Zterm account and no intermediary server
- Sync to the user's hidden Google Drive folder (`drive.appdata`)
- Unlock the vault with Touch ID or Windows Hello; quick lock with ⇧⌘L / Ctrl+Shift+L
- Server fingerprints verified against `known_hosts`; changed keys are rejected

### Platform

- **macOS 15+** — universal (Apple Silicon & Intel), built with SwiftUI and SwiftTerm
- **Windows 10/11** — x64 and ARM64, built with WinUI 3, WebView2, and ConPTY
- **Linux (beta)** — x86_64 and ARM64, built with GTK4 + libadwaita and VTE

### Notes

- **Linux (beta)** — updates are still manual: download the latest AppImage from the releases page.

[1.0.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.0.0
