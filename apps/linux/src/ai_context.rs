//! Pratinjau konteks terminal untuk AI: bersihkan ANSI, samarkan rahasia,
//! lalu salin ke clipboard. Tidak ada data yang dikirim ke mana pun.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use vte::prelude::*;
use zterm_core::AiContext;

use crate::ctx::{self, Ctx};
use crate::terminal::Session;

/// Buka dialog pratinjau untuk sesi terminal ini.
pub fn open(session: &Rc<Session>) {
    let Some(ctx) = session.app() else { return };

    let ai = match prepare(session) {
        Ok(ai) => ai,
        Err(e) => {
            ctx.toast(&tr!("Gagal menyiapkan konteks: {}", e.message()));
            return;
        }
    };
    let text = build_text(&ctx, session, &ai);

    let dialog = adw::AlertDialog::new(Some(&tr!("Konteks untuk AI")), None);
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_width_request(640);

    let note = gtk::Label::builder()
        .label(tr!("Pratinjau konteks terminal. Rahasia yang dikenali sudah disamarkan otomatis — periksa sekali lagi sebelum ditempel ke AI."))
        .wrap(true)
        .xalign(0.0)
        .build();
    note.add_css_class("dim-label");
    body.append(&note);

    let stats = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    stats.append(&chip(&tr!("{} karakter", ai.captured_chars)));
    if ai.redactions > 0 {
        stats.append(&chip(&tr!("{} rahasia disamarkan", ai.redactions)));
    } else {
        stats.append(&chip(&tr!("Tidak ada rahasia terdeteksi")));
    }
    if ai.truncated {
        stats.append(&chip(&tr!("Output lama dipotong")));
    }
    body.append(&stats);

    if ai.text.is_empty() {
        let empty = gtk::Label::builder()
            .label(tr!("Belum ada output untuk dijadikan konteks."))
            .wrap(true)
            .vexpand(true)
            .xalign(0.0)
            .build();
        empty.add_css_class("dim-label");
        body.append(&empty);
    } else {
        let view = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::None)
            .top_margin(10)
            .bottom_margin(10)
            .left_margin(10)
            .right_margin(10)
            .build();
        view.buffer().set_text(&text);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .min_content_height(300)
            .max_content_height(400)
            .build();
        scroll.add_css_class("card");
        body.append(&scroll);
    }

    let foot = gtk::Label::builder()
        .label(tr!(
            "Hanya teks di kotak ini yang disalin. Tidak ada data yang dikirim ke mana pun."
        ))
        .wrap(true)
        .xalign(0.0)
        .build();
    foot.add_css_class("dim-label");
    body.append(&foot);
    dialog.set_extra_child(Some(&body));

    if ai.text.is_empty() {
        dialog.add_response("close", &tr!("Tutup"));
        dialog.set_default_response(Some("close"));
    } else {
        dialog.add_responses(&[("close", &tr!("Tutup")), ("copy", &tr!("Salin"))]);
        dialog.set_response_appearance("copy", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("copy"));
    }

    let c = ctx.clone();
    dialog.connect_response(None, move |_, r| {
        if r == "copy" {
            ctx::copy_text(&text);
            c.toast(&tr!("Konteks AI disalin"));
        }
    });
    dialog.present(Some(&ctx.window));
}

/// Ambil teks terminal (termasuk scrollback), lalu olah di core.
pub(crate) fn prepare(session: &Session) -> Result<AiContext, glib::Error> {
    let stream = gio::MemoryOutputStream::new_resizable();
    session
        .term
        .write_contents_sync(&stream, vte::WriteFlags::Default, gio::Cancellable::NONE)?;
    let raw = String::from_utf8_lossy(stream.steal_as_bytes().as_ref()).into_owned();
    Ok(zterm_core::prepare_ai_context(raw, 0))
}

/// Header netral berbahasa Inggris supaya konteks siap ditempel ke AI mana pun.
fn build_text(ctx: &Ctx, session: &Session, ai: &AiContext) -> String {
    let connection = if session.local {
        "local shell".to_string()
    } else {
        ctx::host_address(&session.host, ctx.hide_addresses.get())
    };
    let mut text = format!(
        "Zterm terminal context\nHost: {}\nConnection: {}\nCaptured: {} chars\nRedacted: {} secret{}\n",
        ctx::host_title(&session.host),
        connection,
        ai.captured_chars,
        ai.redactions,
        if ai.redactions == 1 { "" } else { "s" }
    );
    if ai.truncated {
        text.push_str("Truncated: yes (older output omitted)\n");
    }
    text.push('\n');
    text.push_str(&ai.text);
    text
}

fn chip(text: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(text).build();
    label.add_css_class("zterm-chip");
    label
}
