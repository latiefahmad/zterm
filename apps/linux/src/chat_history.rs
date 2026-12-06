//! Panel riwayat chat terenkripsi di Google Drive.
//!
//! Percakapan dibuka read-only. "Lanjutkan" membuat fork baru untuk tab aktif,
//! sedangkan ekspor Markdown hanya menulis file polos ke komputer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use adw::prelude::*;
use gtk::{gio, glib};
use zterm_core::{
    ChatConversation, ChatEntry, ChatList, CoreError, chat_export_name,
};

use crate::ctx::{self, Ctx};
use crate::{ai_chat, google_ui, icons, page};

pub struct HistoryPanel {
    root: gtk::Box,
    subtitle: gtk::Label,
    banner: gtk::Label,
    content: gtk::Box,
    scroll: gtk::ScrolledWindow,
    generation: Cell<u64>,
    on_close: RefCell<Option<Rc<dyn Fn()>>>,
    on_continue: RefCell<Option<Rc<dyn Fn(ChatConversation)>>>,
}

impl HistoryPanel {
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_visible(self: &Rc<Self>, on: bool, ctx: &Ctx) {
        self.root.set_visible(on);
        if on {
            self.load(ctx);
        }
    }

    pub fn on_close(&self, f: impl Fn() + 'static) {
        *self.on_close.borrow_mut() = Some(Rc::new(f));
    }

    pub fn on_continue(&self, f: impl Fn(ChatConversation) + 'static) {
        *self.on_continue.borrow_mut() = Some(Rc::new(f));
    }

    fn reset(&self) {
        page::clear(&self.content);
        self.scroll.vadjustment().set_value(0.0);
    }

    fn loading(&self) {
        self.reset();
        let label = gtk::Label::builder()
            .label(tr!("Memuat riwayat…"))
            .margin_top(28)
            .build();
        label.add_css_class("zterm-muted");
        self.content.append(&label);
    }

    fn load(self: &Rc<Self>, ctx: &Ctx) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.banner.set_visible(false);
        self.subtitle.set_label(&tr!("Memuat riwayat…"));

        let Some(archive) = ctx.chats() else {
            self.loading();
            self.unavailable(ctx, tr!("Arsip chat belum siap. Buka vault lalu coba lagi."), false);
            return;
        };
        let cached = archive.cached();
        let Some(google) = ctx.google() else {
            let message =
                tr!("Masuk Google untuk membuka riwayat chat di perangkat lain.");
            if let Some(cached) = cached {
                self.render_list(ctx, cached, Some(message), true, generation);
            } else {
                self.loading();
                self.unavailable(ctx, message, false);
            }
            return;
        };

        // Tampilkan cache dulu supaya panel tidak kosong selama menunggu Drive.
        if let Some(cached) = &cached {
            self.render_list(ctx, cached.clone(), None, true, generation);
        } else {
            self.loading();
        }

        let this = self.clone();
        let ctx = ctx.clone();
        glib::MainContext::default().spawn_local(async move {
            let mut list = None;
            let mut message = None;
            let mut auth = false;
            match google.access_token().await {
                Ok(token) => match archive.list(token).await {
                    Ok(result) => list = Some(result),
                    Err(e) => {
                        auth = is_auth(&e);
                        message = Some(crate::i18n::msg(&e.to_string()));
                    }
                },
                Err(e) => {
                    auth = is_auth(&e);
                    message = Some(crate::i18n::msg(&e.to_string()));
                }
            }
            if this.generation.get() != generation {
                return;
            }
            if let Some(list) = list {
                this.render_list(&ctx, list, message, false, generation);
            } else if let Some(cached) = archive.cached() {
                this.render_list(&ctx, cached, message, true, generation);
            } else {
                this.unavailable(
                    &ctx,
                    message.unwrap_or_else(|| {
                        tr!("Masuk Google untuk membuka riwayat chat di perangkat lain.")
                    }),
                    auth,
                );
            }
        });
    }

    fn render_list(
        self: &Rc<Self>,
        ctx: &Ctx,
        list: ChatList,
        message: Option<String>,
        from_cache: bool,
        generation: u64,
    ) {
        if self.generation.get() != generation {
            return;
        }
        self.reset();
        self.subtitle.set_label(&if list.entries.is_empty() {
            tr!("Belum ada riwayat")
        } else {
            tr!("{} percakapan", list.entries.len())
        });

        let cache = from_cache || list.from_cache;
        if cache {
            let since = relative(list.synced_at);
            self.banner
                .set_label(&tr!("Daftar dari cache. Sinkron terakhir {}.", since));
            self.banner.set_tooltip_text(message.as_deref());
            self.banner.set_visible(true);
        } else if list.unreadable > 0 {
            self.banner.set_label(&tr!(
                "{} indeks perangkat tidak terbaca. Pastikan semua perangkat memakai vault dan kunci yang sama.",
                list.unreadable
            ));
            self.banner.set_tooltip_text(None);
            self.banner.set_visible(true);
        } else {
            self.banner.set_tooltip_text(None);
            self.banner.set_visible(false);
        }

        if list.entries.is_empty() {
            let empty = gtk::Box::new(gtk::Orientation::Vertical, 8);
            empty.set_margin_top(28);
            empty.set_halign(gtk::Align::Center);
            empty.append(&icons::image("clock", 28));
            let title = gtk::Label::new(Some(&tr!("Belum ada riwayat chat")));
            title.add_css_class("zterm-card-title");
            empty.append(&title);
            let hint = gtk::Label::builder()
                .label(tr!("Percakapan tersimpan otomatis setelah jawaban AI selesai."))
                .wrap(true)
                .justify(gtk::Justification::Center)
                .max_width_chars(34)
                .build();
            hint.add_css_class("zterm-muted");
            empty.append(&hint);
            self.content.append(&empty);
            return;
        }

        let mut entries = list.entries;
        entries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let rows = gtk::ListBox::new();
        rows.add_css_class("boxed-list");
        rows.set_selection_mode(gtk::SelectionMode::None);
        for entry in entries {
            let title = if entry.title.trim().is_empty() {
                tr!("Percakapan")
            } else {
                entry.title.clone()
            };
            let subtitle = format!(
                "{} · {} · {}",
                entry.source,
                relative(entry.updated_at),
                entry.device_name
            );
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&title))
                .subtitle(glib::markup_escape_text(&subtitle))
                .activatable(true)
                .build();
            row.set_subtitle_lines(1);
            row.add_suffix(&icons::image("arrow-right", 16));
            let this = self.clone();
            let ctx = ctx.clone();
            row.connect_activated(move |_| this.open(&ctx, entry.clone()));
            rows.append(&row);
        }
        self.content.append(&rows);
    }

    fn open(self: &Rc<Self>, ctx: &Ctx, entry: ChatEntry) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.banner.set_visible(false);
        self.subtitle.set_label(&tr!("Membuka percakapan…"));
        self.loading();

        let Some(archive) = ctx.chats() else {
            self.unavailable(ctx, tr!("Arsip chat belum siap. Buka vault lalu coba lagi."), false);
            return;
        };
        let Some(google) = ctx.google() else {
            self.open_error(
                ctx,
                entry,
                tr!("Masuk Google untuk membuka riwayat chat di perangkat lain."),
                true,
            );
            return;
        };

        let this = self.clone();
        let ctx = ctx.clone();
        glib::MainContext::default().spawn_local(async move {
            match google.access_token().await {
                Ok(token) => match archive.load(token, entry.clone()).await {
                    Ok(conversation) => {
                        if this.generation.get() == generation {
                            this.render_detail(&ctx, conversation, entry);
                        }
                    }
                    Err(e) => {
                        if this.generation.get() == generation {
                            let auth = is_auth(&e);
                            this.open_error(
                                &ctx,
                                entry,
                                crate::i18n::msg(&e.to_string()),
                                auth,
                            );
                        }
                    }
                },
                Err(e) => {
                    if this.generation.get() == generation {
                        let auth = is_auth(&e);
                        this.open_error(&ctx, entry, crate::i18n::msg(&e.to_string()), auth);
                    }
                }
            }
        });
    }

    fn open_error(
        self: &Rc<Self>,
        ctx: &Ctx,
        entry: ChatEntry,
        message: String,
        auth: bool,
    ) {
        self.reset();
        self.subtitle.set_label(&tr!("Gagal membuka percakapan"));
        self.banner.set_visible(false);

        let back = gtk::Button::builder()
            .label(tr!("Kembali"))
            .halign(gtk::Align::Start)
            .build();
        back.add_css_class("flat");
        let this = self.clone();
        let ctx2 = ctx.clone();
        back.connect_clicked(move |_| this.load(&ctx2));
        self.content.append(&back);

        self.content.append(&icons::image("warning-circle", 26));
        let title = gtk::Label::builder()
            .label(tr!("Gagal membuka percakapan"))
            .xalign(0.0)
            .build();
        title.add_css_class("zterm-card-title");
        self.content.append(&title);
        let label = gtk::Label::builder()
            .label(&message)
            .wrap(true)
            .selectable(true)
            .xalign(0.0)
            .build();
        label.add_css_class("zterm-muted");
        self.content.append(&label);

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        if auth {
            let sign_in = gtk::Button::with_label(&tr!("Masuk Google"));
            sign_in.add_css_class("suggested-action");
            let c = ctx.clone();
            sign_in.connect_clicked(move |_| google_ui::sign_in(&c));
            actions.append(&sign_in);
        }
        let retry = gtk::Button::with_label(&tr!("Coba lagi"));
        let this = self.clone();
        let ctx2 = ctx.clone();
        retry.connect_clicked(move |_| this.open(&ctx2, entry.clone()));
        actions.append(&retry);
        self.content.append(&actions);
    }

    fn render_detail(
        self: &Rc<Self>,
        ctx: &Ctx,
        conversation: ChatConversation,
        entry: ChatEntry,
    ) {
        self.reset();
        self.subtitle.set_label(&tr!("Hanya baca"));
        self.banner.set_visible(false);

        let back = gtk::Button::builder()
            .label(tr!("Kembali"))
            .halign(gtk::Align::Start)
            .build();
        back.add_css_class("flat");
        let this = self.clone();
        let ctx2 = ctx.clone();
        back.connect_clicked(move |_| this.load(&ctx2));
        self.content.append(&back);

        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let badge = gtk::Label::new(Some(&tr!("Hanya baca")));
        badge.add_css_class("zterm-badge");
        badge.add_css_class("blue");
        head.append(&badge);
        let title = gtk::Label::builder()
            .label(if conversation.title.trim().is_empty() {
                tr!("Percakapan")
            } else {
                conversation.title.clone()
            })
            .wrap(true)
            .xalign(0.0)
            .hexpand(true)
            .build();
        title.add_css_class("zterm-card-title");
        head.append(&title);
        self.content.append(&head);

        let meta = gtk::Label::builder()
            .label(format!(
                "{} · {} · {}",
                conversation.source,
                entry.device_name,
                relative(conversation.updated_at)
            ))
            .wrap(true)
            .xalign(0.0)
            .build();
        meta.add_css_class("zterm-hint");
        self.content.append(&meta);

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let resume = gtk::Button::with_label(&tr!("Lanjutkan"));
        resume.add_css_class("suggested-action");
        let this = self.clone();
        let ctx2 = ctx.clone();
        let conv = conversation.clone();
        resume.connect_clicked(move |_| {
            let Some(archive) = ctx2.chats() else { return };
            let fork = archive.fork_conversation(conv.clone());
            if let Some(f) = this.on_continue.borrow().as_ref() {
                f(fork);
            }
        });
        actions.append(&resume);

        let export = gtk::Button::with_label(&tr!("Ekspor"));
        let this = self.clone();
        let ctx2 = ctx.clone();
        let conv = conversation.clone();
        export.connect_clicked(move |_| this.export(&ctx2, conv.clone()));
        actions.append(&export);

        let delete = gtk::Button::with_label(&tr!("Hapus"));
        delete.add_css_class("destructive-action");
        let this = self.clone();
        let ctx2 = ctx.clone();
        delete.connect_clicked(move |_| this.confirm_delete(&ctx2, entry.clone()));
        actions.append(&delete);
        self.content.append(&actions);

        self.content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        if conversation.messages.is_empty() {
            let empty = gtk::Label::builder()
                .label(tr!("Percakapan ini tidak berisi pesan."))
                .xalign(0.0)
                .wrap(true)
                .build();
            empty.add_css_class("zterm-muted");
            self.content.append(&empty);
            return;
        }

        for message in &conversation.messages {
            if message.content.is_empty() {
                continue;
            }
            if message.role == "user" {
                let label = gtk::Label::builder()
                    .label(&message.content)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .selectable(true)
                    .xalign(0.0)
                    .halign(gtk::Align::End)
                    .max_width_chars(38)
                    .build();
                label.add_css_class("zterm-bubble-user");
                self.content.append(&label);
                continue;
            }
            if message.role != "assistant" {
                continue;
            }

            let card = gtk::Box::new(gtk::Orientation::Vertical, 5);
            card.add_css_class("zterm-bubble-ai");
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            row.append(&icons::image("sparkle", 14));
            let who = gtk::Label::new(Some("AI"));
            who.add_css_class("zterm-hint");
            row.append(&who);
            let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            spacer.set_hexpand(true);
            row.append(&spacer);
            let copy = icons::button("copy", &tr!("Salin jawaban"));
            let text = message.content.clone();
            let c = ctx.clone();
            copy.connect_clicked(move |_| {
                ctx::copy_text(&text);
                c.toast(&tr!("Jawaban disalin"));
            });
            row.append(&copy);
            card.append(&row);

            let body = gtk::Label::builder()
                .label(&message.content)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .selectable(true)
                .xalign(0.0)
                .build();
            card.append(&body);
            self.content.append(&card);
        }
    }

    fn export(self: &Rc<Self>, ctx: &Ctx, conversation: ChatConversation) {
        let Some(archive) = ctx.chats() else { return };
        let name = chat_export_name(conversation.clone());
        let dialog = gtk::FileDialog::builder()
            .title(tr!("Ekspor percakapan"))
            .modal(true)
            .build();
        dialog.set_initial_name(Some(&name));
        let parent = ctx.window.clone();
        let ctx = ctx.clone();
        dialog.save(
            Some(&parent),
            gio::Cancellable::NONE,
            move |result| {
                let Ok(file) = result else { return };
                let Some(path) = file.path() else { return };
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match archive.export_markdown(
                    conversation.clone(),
                    path.to_string_lossy().into_owned(),
                ) {
                    Ok(()) => ctx.toast(&tr!("Disimpan ke {}", name)),
                    Err(e) => ctx.error(e),
                }
            },
        );
    }

    fn confirm_delete(self: &Rc<Self>, ctx: &Ctx, entry: ChatEntry) {
        let dialog = adw::AlertDialog::new(
            Some(&tr!("Hapus riwayat chat")),
            Some(&tr!("Hapus percakapan ini? Tindakan ini tidak bisa dibatalkan.")),
        );
        let cancel = tr!("Batal");
        let delete = tr!("Hapus");
        dialog.add_responses(&[("cancel", &cancel), ("delete", &delete)]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        let this = self.clone();
        let ctx = ctx.clone();
        let window = ctx.window.clone();
        dialog.connect_response(None, move |_, response| {
            if response != "delete" {
                return;
            }
            let Some(archive) = ctx.chats() else { return };
            let Some(google) = ctx.google() else { return };
            let this = this.clone();
            let ctx = ctx.clone();
            let entry = entry.clone();
            let conversation_id = entry.id.clone();
            glib::MainContext::default().spawn_local(async move {
                match google.access_token().await {
                    Ok(token) => match archive.delete(token, entry).await {
                        Ok(()) => {
                            ctx.saves.forget(&ctx, &conversation_id);
                            ai_chat::forget_deleted(&ctx, &conversation_id);
                            ctx.toast(&tr!("Riwayat dihapus"));
                            this.load(&ctx);
                        }
                        Err(e) => ctx.error(e),
                    },
                    Err(e) => ctx.error(e),
                }
            });
        });
        dialog.present(Some(&window));
    }

    fn unavailable(self: &Rc<Self>, ctx: &Ctx, message: String, auth: bool) {
        self.reset();
        self.banner.set_visible(false);
        self.subtitle.set_label(&tr!("Riwayat chat"));

        let box_ = gtk::Box::new(gtk::Orientation::Vertical, 9);
        box_.set_margin_top(26);
        box_.set_halign(gtk::Align::Center);
        box_.append(&icons::image("cloud", 28));
        let title = gtk::Label::new(Some(&tr!("Riwayat chat")));
        title.add_css_class("zterm-card-title");
        box_.append(&title);
        let label = gtk::Label::builder()
            .label(&message)
            .wrap(true)
            .justify(gtk::Justification::Center)
            .selectable(true)
            .max_width_chars(38)
            .build();
        label.add_css_class("zterm-muted");
        box_.append(&label);

        if auth {
            let sign_in = gtk::Button::with_label(&tr!("Masuk Google"));
            sign_in.add_css_class("suggested-action");
            let c = ctx.clone();
            sign_in.connect_clicked(move |_| google_ui::sign_in(&c));
            box_.append(&sign_in);
        }
        let retry = gtk::Button::with_label(&tr!("Coba lagi"));
        let this = self.clone();
        let ctx = ctx.clone();
        retry.connect_clicked(move |_| this.load(&ctx));
        box_.append(&retry);
        self.content.append(&box_);
    }
}

fn is_auth(error: &CoreError) -> bool {
    matches!(error, CoreError::GoogleAuth | CoreError::GoogleScope)
}

fn relative(ms: i64) -> String {
    if ms <= 0 {
        return "-".into();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let seconds = (now - ms).max(0) / 1000;
    match seconds {
        0..=59 => tr!("baru saja"),
        60..=3599 => tr!("{} menit lalu", seconds / 60),
        3600..=86399 => tr!("{} jam lalu", seconds / 3600),
        86400..=604_799 => tr!("{} hari lalu", seconds / 86_400),
        _ => glib::DateTime::from_unix_local(ms / 1000)
            .ok()
            .and_then(|date| date.format("%d/%m/%Y").ok())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "-".into()),
    }
}

/// Bangun panel riwayat kanan (tersembunyi sampai tombol header dinyalakan).
pub fn build(ctx: &Ctx) -> Rc<HistoryPanel> {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.set_width_request(380);
    root.add_css_class("zterm-ai-panel");
    root.set_visible(false);

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    head.set_margin_top(8);
    head.set_margin_bottom(8);
    head.set_margin_start(12);
    head.set_margin_end(8);
    head.append(&icons::image("clock", 18));
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
    titles.set_hexpand(true);
    let title = gtk::Label::builder()
        .label(tr!("Riwayat chat"))
        .xalign(0.0)
        .build();
    title.add_css_class("zterm-card-title");
    let subtitle = gtk::Label::builder()
        .label(tr!("Belum ada riwayat"))
        .xalign(0.0)
        .build();
    subtitle.add_css_class("zterm-hint");
    titles.append(&title);
    titles.append(&subtitle);
    head.append(&titles);
    let reload_btn = icons::button("arrows-clockwise", &tr!("Muat ulang riwayat"));
    let close_btn = icons::button("x", &tr!("Tutup panel riwayat"));
    head.append(&reload_btn);
    head.append(&close_btn);
    root.append(&head);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let banner = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .margin_top(8)
        .margin_start(12)
        .margin_end(12)
        .build();
    banner.add_css_class("zterm-status-card");
    banner.add_css_class("zterm-hint");
    root.append(&banner);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 9);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&content)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    root.append(&scroll);

    let panel = Rc::new(HistoryPanel {
        root,
        subtitle,
        banner,
        content,
        scroll,
        generation: Cell::new(0),
        on_close: RefCell::new(None),
        on_continue: RefCell::new(None),
    });

    {
        let this = panel.clone();
        let ctx = ctx.clone();
        reload_btn.connect_clicked(move |_| this.load(&ctx));
    }
    {
        let this = panel.clone();
        let close_btn = close_btn.clone();
        close_btn.connect_clicked(move |_| {
            if let Some(f) = this.on_close.borrow().as_ref() {
                f();
            }
        });
    }
    // Login Google selesai lewat browser: muat ulang daftar bila panel terbuka.
    {
        let this = panel.clone();
        let ctx = ctx.clone();
        let signed = Cell::new(ctx.google().and_then(|g| g.account()).is_some());
        let c = ctx.clone();
        ctx.on_change(move || {
            let now = c.google().and_then(|g| g.account()).is_some();
            if now == signed.replace(now) {
                return;
            }
            if now && this.root.is_visible() {
                this.load(&c);
            }
        });
    }
    panel
}
