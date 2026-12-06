//! Login Google untuk Linux: buka browser, terima callback custom URI,
//! lalu simpan refresh token lewat `GoogleSession` di core.

use std::path::{Path, PathBuf};

use gtk::gio;
use gtk::glib;
use zterm_core::CoreError;

use crate::config;
use crate::ctx::Ctx;

/// Skema URL yang didaftarkan ke desktop environment.
pub fn uri_prefix() -> String {
    format!("{}:", zterm_core::google_scheme())
}

pub fn is_google_uri(uri: &str) -> bool {
    uri.starts_with(&uri_prefix())
}

/// Mulai OAuth: buka URL izin Google di browser default.
pub fn sign_in(ctx: &Ctx) {
    let Some(google) = ctx.google() else {
        ctx.toast(&tr!("Buka vault dulu untuk masuk Google."));
        return;
    };
    match google.begin() {
        Ok(sign_in) => {
            match gio::AppInfo::launch_default_for_uri(&sign_in.url, None::<&gio::AppLaunchContext>) {
                Ok(()) => ctx.toast(&tr!("Lanjutkan login Google di browser.")),
                Err(e) => ctx.error(e),
            }
        }
        Err(e) => ctx.error(e),
    }
}

/// Lupakan akun di perangkat ini. Arsip di Drive tidak dihapus.
pub fn sign_out(ctx: &Ctx) {
    let Some(google) = ctx.google() else { return };
    match google.sign_out() {
        Ok(()) => {
            ctx.toast(&tr!("Akun Google dilupakan di perangkat ini"));
            ctx.changed();
        }
        Err(e) => ctx.error(e),
    }
}

/// Proses URL `com.googleusercontent.apps...:/oauth2redirect?code=...`.
/// Dipanggil dari sinyal `open` GApplication, termasuk dari instance kedua.
pub fn handle_callback(ctx: &Ctx, uri: String) {
    if !is_google_uri(&uri) {
        return;
    }
    let Some(google) = ctx.google() else {
        ctx.toast(&tr!("Buka vault dulu untuk menyelesaikan login Google."));
        return;
    };
    let ctx = ctx.clone();
    glib::MainContext::default().spawn_local(async move {
        let result = google.complete(uri).await;
        // Vault dikunci selama login berjalan: jangan tinggalkan token baru.
        if ctx.google().is_none() {
            let _ = google.sign_out();
            return;
        }
        match result {
            Ok(account) => {
                ctx.toast(&tr!("Masuk sebagai {}", account.email));
                ctx.changed();
                ctx.saves.retry_now(&ctx);
            }
            Err(CoreError::Cancelled) => {}
            Err(e) => ctx.error(e),
        }
    });
}

/// Path executable untuk `Exec=` pada file `.desktop` (escape `\` dan `"`).
fn desktop_exec(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

/// Isi file `.desktop` untuk handler skema OAuth AppImage. Dipisahkan agar
/// `%u` dan `MimeType` bisa diuji tanpa menyentuh sistem file pengguna.
fn desktop_entry(exec: &str, scheme: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Zterm\n\
         GenericName=SSH Client\n\
         Comment=Semua servermu, satu terminal\n\
         Exec=\"{exec}\" %u\n\
         Icon=com.latiefahmad.zterm\n\
         Terminal=false\n\
         Categories=Network;System;TerminalEmulator;\n\
         Keywords=ssh;terminal;server;sftp;\n\
         StartupNotify=true\n\
         StartupWMClass=com.latiefahmad.zterm\n\
         MimeType=x-scheme-handler/{scheme};\n"
    )
}

/// AppImage tidak menjalankan integrasi desktop otomatis. Daftarkan handler
/// skema OAuth per pengguna memakai path `$APPIMAGE` yang sebenarnya.
pub fn register_appimage_scheme() {
    let Some(appimage) = std::env::var_os("APPIMAGE") else {
        return;
    };
    let appimage = PathBuf::from(appimage);
    let scheme = zterm_core::google_scheme();
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| config::home().join(".local/share"));
    let dir = data_home.join("applications");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let exec = desktop_exec(&appimage);
    let desktop = desktop_entry(&exec, &scheme);
    let path = dir.join("com.latiefahmad.zterm.desktop");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(desktop.as_str()) {
        if std::fs::write(&path, desktop).is_err() {
            return;
        }
    }
    let _ = std::process::Command::new("xdg-mime")
        .args([
            "default",
            "com.latiefahmad.zterm.desktop",
            &format!("x-scheme-handler/{scheme}"),
        ])
        .spawn();
    let _ = std::process::Command::new("update-desktop-database")
        .arg(&dir)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_uri_filter_accepts_only_callback_scheme() {
        let prefix = uri_prefix();
        assert!(is_google_uri(&format!(
            "{prefix}/oauth2redirect?code=abc&state=def"
        )));
        assert!(is_google_uri(&format!("{prefix}?error=access_denied")));
        assert!(!is_google_uri(
            "https://accounts.google.com/o/oauth2/v2/auth"
        ));
        assert!(!is_google_uri("file:///tmp/zterm"));
        assert!(!is_google_uri(""));
    }

    #[test]
    fn appimage_desktop_entry_handles_urls() {
        let entry = desktop_entry(
            "/home/me/Apps/Zterm.AppImage",
            "com.googleusercontent.apps.example",
        );
        assert!(entry.contains("Exec=\"/home/me/Apps/Zterm.AppImage\" %u"));
        assert!(entry.contains(
            "MimeType=x-scheme-handler/com.googleusercontent.apps.example;"
        ));
        let quoted = desktop_entry(&desktop_exec(Path::new("/tmp/a \"b\"")), "scheme");
        assert!(quoted.contains("Exec=\"/tmp/a \\\"b\\\"\" %u"));
    }
}
