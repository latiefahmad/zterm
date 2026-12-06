//! Zterm untuk Linux — GTK4 + libadwaita + VTE, memakai zterm-core langsung.

#[macro_use]
mod i18n;
mod about;
mod ai_chat;
mod ai_context;
mod chat_history;
mod chat_saves;
mod config;
mod ctx;
mod editor;
mod google_ui;
mod hosts;
mod icons;
mod keychain;
mod onboarding;
mod page;
mod settings;
mod snippets;
mod terminal;
mod theme;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use zterm_core::{HostProxy, ProxyKind};

use crate::ctx::Ctx;

/// Jendela bisa dibuat oleh `activate` (peluncuran biasa) atau `open`
/// (peluncuran lewat custom URI OAuth). Keduanya memakai satu Ctx.
fn ensure_window(
    app: &adw::Application,
    state: &Rc<RefCell<Option<Ctx>>>,
    pending: &Rc<RefCell<Vec<String>>>,
) -> Ctx {
    if let Some(ctx) = state.borrow().clone() {
        if let Some(w) = app.active_window() {
            w.present();
        }
        for uri in pending.borrow_mut().drain(..) {
            google_ui::handle_callback(&ctx, uri);
        }
        return ctx;
    }
    let ctx = window::build(app);
    google_ui::register_appimage_scheme();
    *state.borrow_mut() = Some(ctx.clone());
    for uri in pending.borrow_mut().drain(..) {
        google_ui::handle_callback(&ctx, uri);
    }
    ctx
}

fn main() -> gtk::glib::ExitCode {
    let args: Vec<String> = std::env::args().collect();

    // Mode ProxyCommand: `ssh -o ProxyCommand="<app> --zterm-proxy <socks5|http> <proxy-host> <proxy-port> %h %p"`.
    // Proses ini hanya menyalurkan stdin/stdout ke server lewat proxy, tanpa membuka UI.
    if args.len() >= 7 && args[1] == "--zterm-proxy" {
        let proxy = HostProxy {
            kind: if args[2] == "http" { ProxyKind::Http } else { ProxyKind::Socks5 },
            host: args[3].clone(),
            port: args[4].parse().unwrap_or(1080),
            username: std::env::var("ZTERM_PROXY_USER").ok(),
            password: std::env::var("ZTERM_PROXY_PASS").ok(),
        };
        return match zterm_core::proxy_stdio(proxy, args[5].clone(), args[6].parse().unwrap_or(22)) {
            Ok(()) => gtk::glib::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("Zterm: {e}");
                gtk::glib::ExitCode::FAILURE
            }
        };
    }
    if args.get(1).map(String::as_str) == Some("--version") {
        println!("Zterm {} (core {})", env!("CARGO_PKG_VERSION"), zterm_core::core_version());
        return gtk::glib::ExitCode::SUCCESS;
    }

    // AppImage: hook linuxdeploy-plugin-gtk memaksa GTK_THEME=Adwaita, yang menimpa gaya libadwaita.
    if std::env::var_os("APPIMAGE").is_some() {
        // SAFETY: masih satu thread, sebelum GTK dimulai.
        unsafe { std::env::remove_var("GTK_THEME") };
    }

    let app = adw::Application::builder()
        .application_id(config::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(|_| {
        gtk::Window::set_default_icon_name(config::APP_ID);
        theme::load_css();
    });
    let state: Rc<RefCell<Option<Ctx>>> = Rc::new(RefCell::new(None));
    let pending: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    {
        let state = state.clone();
        let pending = pending.clone();
        app.connect_activate(move |app| {
            ensure_window(app, &state, &pending);
        });
    }
    {
        let state = state.clone();
        let pending = pending.clone();
        app.connect_open(move |app, files, _hint| {
            // Callback OAuth datang sebagai URI, bukan path file. URI lain diabaikan.
            let uris: Vec<String> = files
                .iter()
                .map(|f| f.uri().to_string())
                .filter(|uri| google_ui::is_google_uri(uri))
                .collect();
            if let Some(ctx) = state.borrow().clone() {
                if let Some(w) = app.active_window() {
                    w.present();
                }
                for uri in uris {
                    google_ui::handle_callback(&ctx, uri);
                }
            } else {
                pending.borrow_mut().extend(uris);
                ensure_window(app, &state, &pending);
            }
        });
    }
    // Teruskan hanya URI OAuth ke GApplication; argumen lain sudah ditangani di atas.
    let launch_args: Vec<String> = std::iter::once(args[0].clone())
        .chain(args.iter().skip(1).filter(|a| google_ui::is_google_uri(a)).cloned())
        .collect();
    app.run_with_args(&launch_args)
}
