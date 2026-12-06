//! Pengaturan aplikasi: penyedia AI untuk panel Chat AI.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

use crate::ctx::Ctx;
use crate::{google_ui, icons, page};

fn apply_google(ctx: &Ctx, row: &adw::ActionRow, button: &gtk::Button) {
    let ready = ctx.google().is_some();
    button.set_visible(ctx.vault().is_some());
    button.set_sensitive(ready);
    match ctx.google().and_then(|g| g.account()) {
        Some(account) => {
            row.set_subtitle(&account.email);
            button.set_label(&tr!("Keluar"));
            button.remove_css_class("suggested-action");
        }
        None => {
            row.set_subtitle(&tr!("Belum masuk"));
            button.set_label(&tr!("Masuk"));
            button.add_css_class("suggested-action");
        }
    }
}

fn apply_status(label: &gtk::Label, has_key: bool) {
    label.set_label(&if has_key {
        tr!("Kunci tersimpan")
    } else {
        tr!("Belum ada kunci")
    });
    if has_key {
        label.add_css_class("mint");
    } else {
        label.remove_css_class("mint");
    }
}

pub fn build(ctx: &Ctx) -> gtk::Widget {
    let ai = ctx.vault().map(|v| v.ai_settings());
    let has_key = ai.as_ref().is_some_and(|s| s.has_key);

    let (root, body) = page::scaffold(
        &tr!("Pengaturan"),
        &tr!(
            "Penyedia AI untuk panel Chat AI. Kunci disimpan terenkripsi di vault dan ikut tersinkron antar perangkat."
        ),
        &[],
    );

    let group = adw::PreferencesGroup::builder()
        .title(tr!("Asisten AI"))
        .build();

    let provider = adw::ComboRow::builder().title(tr!("Penyedia AI")).build();
    provider.set_model(Some(&gtk::StringList::new(&[
        "Anthropic",
        "OpenAI-compatible",
    ])));
    provider.set_selected(if ai.as_ref().is_some_and(|s| s.provider == "openai") {
        1
    } else {
        0
    });
    group.add(&provider);

    let base = adw::EntryRow::builder().title(tr!("URL dasar")).build();
    base.set_text(ai.as_ref().map(|s| s.base_url.as_str()).unwrap_or(""));
    group.add(&base);

    let model = adw::EntryRow::builder().title(tr!("Nama model")).build();
    model.set_text(ai.as_ref().map(|s| s.model.as_str()).unwrap_or(""));
    group.add(&model);

    let key = adw::PasswordEntryRow::builder()
        .title(tr!("Kunci API"))
        .build();
    group.add(&key);

    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("zterm-badge");
    apply_status(&status, has_key);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let save = gtk::Button::builder().build();
    save.set_child(Some(&icons::content("floppy-disk", &tr!("Simpan"))));
    save.add_css_class("suggested-action");
    actions.append(&save);
    let remove = gtk::Button::with_label(&tr!("Hapus kunci"));
    remove.set_visible(has_key);
    actions.append(&remove);

    let hint = gtk::Label::builder()
        .label(tr!(
            "Kosongkan untuk memakai bawaan. HTTP hanya diizinkan untuk host lokal."
        ))
        .wrap(true)
        .xalign(0.0)
        .build();
    hint.add_css_class("zterm-hint");
    let swap = gtk::Label::builder()
        .label(tr!(
            "Ganti penyedia menghapus kunci lama; isi ulang kuncinya."
        ))
        .wrap(true)
        .xalign(0.0)
        .build();
    swap.add_css_class("zterm-hint");

    body.append(&group);
    body.append(&status);
    body.append(&actions);
    body.append(&hint);
    body.append(&swap);

    // ---- Google Drive ----
    let drive_group = adw::PreferencesGroup::builder()
        .title(tr!("Google Drive"))
        .description(tr!(
            "Riwayat chat dienkripsi di perangkat ini lalu diunggah ke folder Zterm Chat. Ekspor Markdown tetap di komputer ini."
        ))
        .build();
    let account = adw::ActionRow::builder().title(tr!("Akun Google")).build();
    let google_btn = gtk::Button::with_label(&tr!("Masuk"));
    google_btn.add_css_class("flat");
    account.add_suffix(&google_btn);
    drive_group.add(&account);
    body.append(&drive_group);
    apply_google(ctx, &account, &google_btn);

    {
        let (c, account, google_btn) = (ctx.clone(), account.clone(), google_btn.clone());
        let btn = google_btn.clone();
        google_btn.connect_clicked(move |_| {
            if c.google().and_then(|g| g.account()).is_some() {
                google_ui::sign_out(&c);
            } else {
                google_ui::sign_in(&c);
            }
            apply_google(&c, &account, &btn);
        });
    }

    {
        let (c, provider, base, model, key, remove, status) = (
            ctx.clone(),
            provider.clone(),
            base.clone(),
            model.clone(),
            key.clone(),
            remove.clone(),
            status.clone(),
        );
        save.connect_clicked(move |_| {
            let Some(v) = c.vault() else { return };
            let p = if provider.selected() == 1 {
                "openai"
            } else {
                "anthropic"
            };
            match v.set_ai_settings(
                p.into(),
                base.text().trim().to_string(),
                model.text().trim().to_string(),
            ) {
                Ok(()) => {
                    let entered = key.text().trim().to_string();
                    if !entered.is_empty() {
                        if let Err(e) = v.set_ai_api_key(Some(entered)) {
                            c.error(e);
                            return;
                        }
                        key.set_text("");
                    }
                    let saved = v.ai_settings().has_key;
                    remove.set_visible(saved);
                    apply_status(&status, saved);
                    c.toast(&tr!("Setelan AI disimpan"));
                }
                Err(e) => c.error(e),
            }
        });
    }
    {
        let (c, status) = (ctx.clone(), status.clone());
        let r = remove.clone();
        remove.connect_clicked(move |_| {
            let Some(v) = c.vault() else { return };
            match v.set_ai_api_key(None) {
                Ok(()) => {
                    r.set_visible(false);
                    apply_status(&status, false);
                    c.toast(&tr!("Kunci AI dihapus"));
                }
                Err(e) => c.error(e),
            }
        });
    }
    // Halaman dibangun saat vault masih terkunci; muat sekali setelah unlock.
    {
        let loaded = Rc::new(Cell::new(ctx.vault().is_some()));
        let (c, provider, base, model, key, remove, status) = (
            ctx.clone(),
            provider.clone(),
            base.clone(),
            model.clone(),
            key.clone(),
            remove.clone(),
            status.clone(),
        );
        let (account, google_btn) = (account.clone(), google_btn.clone());
        ctx.on_change(move || {
            apply_google(&c, &account, &google_btn);
            if loaded.replace(true) {
                return;
            }
            let Some(v) = c.vault() else {
                loaded.set(false);
                return;
            };
            let ai = v.ai_settings();
            provider.set_selected(if ai.provider == "openai" { 1 } else { 0 });
            base.set_text(&ai.base_url);
            model.set_text(&ai.model);
            key.set_text("");
            remove.set_visible(ai.has_key);
            apply_status(&status, ai.has_key);
        });
    }

    root
}
