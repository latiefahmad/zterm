# Changelog

Semua perubahan penting di Zterm. Format mengikuti [Keep a Changelog](https://keepachangelog.com/id-ID/1.1.0/), versi mengikuti [Semantic Versioning](https://semver.org/lang/id/).

Download versi terbaru: [Releases](https://github.com/latiefahmad/zterm/releases/latest) · Website: [latief.id/zterm](https://latief.id/zterm/)

---

## [1.4.0] - 2026-12-06

Riwayat chat AI kini tersimpan terenkripsi, bisa dibuka dari perangkat lain, dan diekspor sebagai Markdown.

### Baru

- **Riwayat chat** - setiap jawaban AI disimpan otomatis sebagai arsip terenkripsi di folder **Zterm Chat** pada Google Drive, termasuk jawaban parsial saat dihentikan atau gagal. Percakapan dibuka read-only dari panel Riwayat; tombol **Lanjutkan** membuat percakapan baru hasil fork tanpa mengubah arsip asli. Percakapan juga bisa diekspor menjadi Markdown lokal atau dihapus permanen.
- **Login Google di Linux** - hubungkan akun Google lewat OAuth di halaman Pengaturan untuk menyimpan dan membuka riwayat chat. Refresh token disimpan terenkripsi di vault, sedangkan arsip dan indeks tetap terenkripsi di Google Drive.

### Diperbaiki

- **Simpan riwayat chat** - permintaan Google Drive yang kena `429`/`5xx` dicoba ulang dengan `Retry-After` dan backoff; kuota Drive penuh memberi pesan khusus. Tersedia tombol **Coba simpan lagi** di panel chat ketiga platform.
- **Daftar riwayat chat** - cache metadata tampil lebih dulu saat Drive lambat, arsip yatim setelah penghapusan dibersihkan saat daftar dimuat, dan indeks dari vault/kunci berbeda ditandai dengan peringatan yang jelas.
- **CI** - tes core, alur Google Drive tiruan, dan tes aplikasi Linux kini ikut dijalankan di GitHub Actions.

[1.4.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.4.0

## [1.3.0] - 2026-12-03

Impor host dari aplikasi SSH lain dan riwayat versi di halaman Tentang.

### Baru

- **Impor host** - pindahkan sesi dari PuTTY, WinSCP, MobaXterm, `~/.ssh/config`, dan CSV gaya Termius sekaligus di macOS dan Windows. Sesi non-SSH dan host duplikat dilewati; private key OpenSSH/`.ppk`, password WinSCP, dan ProxyJump ikut diimpor bila tersedia.
- **Riwayat versi** - tautan **Riwayat versi** di footer Tentang macOS dan Windows membuka daftar perubahan semua rilis, mengikuti bahasa app. Catatan rilis Inggris kini tersedia di `CHANGELOG.en.md`.

[1.3.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.3.0

## [1.2.3] - 2026-11-30

Unduhan SFTP file besar kini tahan putus dan bisa dilanjutkan.

### Diperbaiki

- **Unduhan SFTP file besar** - batas waktu permintaan dinaikkan dan jumlah baca paralel dikurangi supaya link lambat tidak berhenti di 3,4 MB. Unduhan kini memakai file `.part`, melanjutkan dari byte terakhir, memverifikasi ukuran dan mtime file server, lalu mengganti nama secara atomik. File parsial disimpan saat jaringan gagal atau transfer dibatalkan agar bisa dilanjutkan; file parsial dibuang jika file di server berubah.
- **Transfer SFTP** - unduhan yang terputus kini ditandai jelas dan bisa dilanjutkan lewat tombol **Coba lagi** di Windows dan macOS. File parsial juga bisa dihapus langsung dari baris transfer, termasuk saat folder tujuan sudah berisi file dengan nama sama.
- **Ruang disk** - unduhan berhenti dengan pesan yang jelas sebelum disk penuh, bukan gagal di tengah file.

[1.2.3]: https://github.com/latiefahmad/zterm/releases/tag/v1.2.3

## [1.2.2] - 2026-11-28

Halaman Tentang baru yang ringkas dan konsisten di macOS, Windows, dan Linux.

### Diubah

- **Halaman Tentang** - hero berbingkai terminal dengan logo, versi, badge core, dan status pembaruan; panel **Jelajahi** dan **Di balik layar**; footer berisi tautan privasi, syarat layanan, dan tombol **Support me**
- **Windows** - seluruh konten tetap muat dalam satu layar tanpa scroll dan diskalakan saat jendela diperkecil; latar grid titik dan sorotan mint senada dengan macOS
- **macOS** - pemilih bahasa dan tombol **Support me** kini berada di footer halaman Tentang
- **Linux (beta)** - halaman Tentang baru di sidebar; kartu versi menampilkan rilis resmi dan catatan rilis (tanpa tombol update), baris Sync menyebut penyimpanan lokal karena sinkronisasi belum tersedia

### Diperbaiki

- **Penampil log file** - offset log kini maju dengan benar; sebelumnya penanda ukuran gagal dibaca sehingga log file selalu memuat ulang potongan yang sama

### Platform

- **macOS 15+** - universal (Apple Silicon & Intel)
- **Windows 10/11** - x64 dan ARM64
- **Linux (beta)** - x86_64 dan ARM64

[1.2.2]: https://github.com/latiefahmad/zterm/releases/tag/v1.2.2

## [1.2.1] - 2026-11-27

Memperbaiki pembaruan otomatis Windows yang crash sebelum mengunduh.

> **PENTING — Windows 1.1.1 / 1.2.0**
>
> Tombol update di versi tersebut crash sebelum mengunduh. Pasang 1.2.1 secara manual **satu kali**:
>
> - **x64:** [Zterm-win-x64.exe](https://github.com/latiefahmad/zterm/releases/latest/download/Zterm-win-x64.exe)
> - **ARM64:** [Zterm-win-arm64.exe](https://github.com/latiefahmad/zterm/releases/latest/download/Zterm-win-arm64.exe)
>
> Setelah 1.2.1 terpasang, pembaruan berikutnya berjalan otomatis.

### Diperbaiki

- **Update Windows** - bilah progress tidak lagi memicu crash WinUI; unduhan, pemasangan senyap, dan pembukaan ulang Zterm berjalan normal
- **Ketahanan update** - kegagalan render UI tidak membatalkan unduhan; status direset, error dicatat ke `updates/update.log`, dan tersedia tombol **Unduh manual** / **Coba lagi**
- **Migrasi aset Windows** - aset 1.2.1 bernama `Zterm-win-x64.exe` dan `Zterm-win-arm64.exe`; checker lama tidak lagi mencoba memasang lewat jalur yang rusak dan membuka halaman rilis
- **Halaman Tentang** - seluruh konten muat dalam satu layar tanpa scroll dan menyesuaikan ukuran jendela; tombol **Support me** di pojok kanan bawah menuju saweria.co/latiefahmad

### Catatan

- **Windows 1.1.1/1.2.0** perlu memasang 1.2.1 secara manual satu kali. Ini tidak bisa dihindari karena updater yang rusak sudah terpasang di versi tersebut.
- Setelah 1.2.1, pembaruan berikutnya otomatis dan Zterm dibuka ulang setelah pemasangan.

[1.2.1]: https://github.com/latiefahmad/zterm/releases/tag/v1.2.1

## [1.2.0] - 2026-11-27

Password login host yang tersimpan kini bisa diisi langsung saat prompt sudo, tanpa mengetik ulang dan tanpa membocorkannya ke riwayat atau sesi lain.

### Ditambahkan

- **Isi password sudo (macOS & Windows)** - saat prompt `[sudo] password for <user>:` atau `[sudo] kata sandi untuk <user>:` muncul untuk user host yang tersimpan, Zterm menawarkan password login host; tekan Tab atau klik untuk mengisi, Esc untuk menutup
- **Tidak pernah otomatis** - tawaran hanya muncul untuk user host yang cocok, tidak ditawarkan untuk `su` atau prompt login SSH biasa, dan password tidak masuk riwayat perintah maupun broadcast
- **Ikut pengaturan Autocomplete** - tawaran hanya muncul saat saran perintah terminal diaktifkan

### Catatan

- Yang diisi adalah password login host. Jika password sudo berbeda, ketik manual seperti biasa.

[1.2.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.2.0

## [1.1.1] - 2026-11-26

Pembaruan otomatis kini benar-benar memasang versi baru dan membuka Zterm kembali, dengan progress unduhan yang halus.

### Diperbaiki

- **Progress unduhan** - laporan progress dibatasi dan bilah dianimasikan, sehingga tidak lagi terasa patah-patah; sidebar dan halaman Tentang tidak digambar ulang setiap potongan data
- **Pasang otomatis (Windows)** - installer dijalankan langsung dengan mode senyap, menutup sisa proses Zterm, memasang, lalu membuka Zterm lagi lewat entri `[Run]`; tidak lagi bergantung pada helper `.cmd` yang bisa menunggu proses induk selamanya
- **Pasang otomatis (macOS)** - helper menunggu proses dengan batas waktu, mencatat langkah pemasangan ke `update.log`, dan tetap membuka Zterm lagi bila penggantian bundle gagal

### Catatan

- Pengguna versi 1.1.0 atau lebih lama perlu memasang 1.1.1 secara manual satu kali; pembaruan otomatis berikutnya sudah memakai alur baru.

[1.1.1]: https://github.com/latiefahmad/zterm/releases/tag/v1.1.1

## [1.1.0] - 2026-11-26

Dialog keamanan saat kunci server berubah, plus hapus semua key satu host dari Known Hosts.

### Ditambahkan

- **Host key berubah** - SFTP di macOS dan Windows menampilkan fingerprint lama dan baru berdampingan, dengan aksi **Ganti key** dan pintasan ke Known Hosts
- **Known Hosts** - hapus semua key untuk satu host sekaligus (termasuk entri ter-hash), dengan konfirmasi eksplisit dan cadangan `known_hosts.old`

### Diubah

- **Core** - `HostKeyChanged` membawa host, port, fingerprint, dan tipe key lama/baru; path `known_hosts` konsisten memakai `HOME` lalu `USERPROFILE`
- **Keamanan** - Ganti key tidak pernah menjadi tombol default; Batal/Escape tetap menjadi aksi aman

### Platform

- **macOS 15+** - universal (Apple Silicon & Intel)
- **Windows 10/11** - x64 dan ARM64
- **Linux (beta)** - x86_64 dan ARM64

[1.1.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.1.0

## [1.0.1] - 2026-11-25

Pembaruan tampilan untuk macOS, Windows, dan Linux (beta). Seluruh ikon kini memakai Phosphor Duotone, dengan permukaan netral, border tipis, dan status berbentuk badge.

### Diubah

- **Antarmuka baru** — ikon Phosphor Duotone di seluruh halaman macOS, Windows, dan Linux, ukuran ikon diseragamkan, gradient dan glow berlebihan dihapus, aksen teal Zterm dipertahankan
- **Dashboard & sidebar** — tata letak baru dengan kartu server, status titik/badge, dan navigasi yang lebih ringkas di macOS dan Windows
- **Linux (beta)** — sidebar, onboarding, Hosts, Keychain, Snippets, editor, dan tab terminal memakai Phosphor Duotone; 174 ikon SVG simbolik ikut dipaketkan di AppImage dan Flatpak

### Diperbaiki

- macOS: halaman Akun gagal dibangun karena `PageHeader` tanpa aksi
- macOS: Dashboard menyegarkan daftar host saat host ditambah, diubah, atau dihapus
- Linux: ikon tetap ditemukan saat build release dijalankan langsung dari repo

### Platform

- **macOS 15+** — universal (Apple Silicon & Intel)
- **Windows 10/11** — x64 dan ARM64
- **Linux (beta)** — x86_64 dan ARM64

[1.0.1]: https://github.com/latiefahmad/zterm/releases/tag/v1.0.1

## [1.0.0] - 2026-11-24

Rilis pertama Zterm untuk macOS, Windows, dan Linux (beta). Satu aplikasi native untuk seluruh pekerjaan server: terminal SSH, SFTP, Docker, database, server lokal, dan kolaborasi tim.

### Ditambahkan

- **Hosts & terminal** — koneksi SSH multi-tab, terminal lokal, autocomplete, info server, split 2–4 panel, dan broadcast ke semua panel
- **Dashboard** — CPU, RAM, disk, uptime, dan jaringan semua server dalam satu layar, diperbarui tiap 5 detik, dengan notifikasi saat server mati atau penuh
- **Jalankan perintah di banyak server** — satu perintah paralel ke puluhan server, lengkap dengan exit code, output, dan durasi per server
- **Kelola Server** — proses ala htop, service systemd, crontab dengan preset bahasa manusia, serta log journalctl dan file log
- **SFTP** — dua panel, drag & drop, progress dan tombol batal, kelola file dan chmod, editor bawaan dengan nomor baris dan pencarian, serta opsi buka dengan app lain
- **Database ala phpMyAdmin** — MySQL, MariaDB, PostgreSQL, SQL Server, SQLite, Redis, MongoDB, ClickHouse, dan 15 preset layanan cloud; telusuri, struktur, pencarian per kolom, SQL dengan riwayat, ekspor CSV
- **Backup & restore database** — sekali klik atau terjadwal, kompresi `.gz`, simpan N backup terakhir, dan opsi unggah ke Google Drive
- **Docker** — container per proyek Compose, detail CPU/RAM live, port yang bisa diklik, log berjalan, shell dalam container, serta kelola image, volume, dan network
- **Server Lokal** — Apache atau Nginx + PHP 8.4, MySQL 8.4, PostgreSQL 17, dan MongoDB 8 di komputer sendiri, dengan unduhan komponen sesuai kebutuhan
- **Tim** — berbagi host terenkripsi ke rekan kerja lewat Google Drive, dengan kunci tim X25519 dan tanda tangan admin Ed25519
- **Keychain & tunnel** — generate atau impor SSH key, port forwarding local/remote/SOCKS, proxy SOCKS5/HTTP per host, snippets, known hosts, dan riwayat sesi
- **Antarmuka** — mode gelap dan terang, 7 tema terminal, bahasa Indonesia dan English, serta alamat server yang bisa disamarkan
- **Linux (beta)** — AppImage untuk x86_64 dan ARM64 dengan GTK4, libadwaita, dan VTE
- **Update dari dalam app** — Windows dan macOS mengunduh, memverifikasi SHA-256, memasang, dan membuka ulang Zterm otomatis; pilih **Update sekarang** atau **Nanti**, dengan progres unduhan di sidebar dan halaman Tentang

### Keamanan

- Vault terenkripsi Argon2id + XChaCha20-Poly1305, tanpa akun Zterm dan tanpa server perantara
- Sinkronisasi ke folder tersembunyi Google Drive milik pengguna (`drive.appdata`)
- Buka vault dengan Touch ID atau Windows Hello; kunci cepat dengan ⇧⌘L / Ctrl+Shift+L
- Fingerprint server diverifikasi terhadap `known_hosts`; kunci yang berubah ditolak

### Platform

- **macOS 15+** — universal (Apple Silicon & Intel), dibangun dengan SwiftUI dan SwiftTerm
- **Windows 10/11** — x64 dan ARM64, dibangun dengan WinUI 3, WebView2, dan ConPTY
- **Linux (beta)** — x86_64 dan ARM64, dibangun dengan GTK4 + libadwaita dan VTE

### Catatan

- **Linux (beta)** — pembaruan masih manual: unduh AppImage terbaru dari halaman rilis.

[1.0.0]: https://github.com/latiefahmad/zterm/releases/tag/v1.0.0
