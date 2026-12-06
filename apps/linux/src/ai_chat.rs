//! Panel chat AI per tab terminal: percakapan di memori, konteks terminal
//! disiapkan lewat `ai_context`, dan streaming dari zterm-core.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use zterm_core::{AiStreamSink, ChatConversation, ChatMessage, chat_title};

use crate::chat_saves::SaveStatus;
use crate::ctx::{self, Ctx};
use crate::terminal::{self, Session};
use crate::{ai_context, icons};

pub struct Entry {
    pub role: String,
    pub text: String,
}

/// Status percakapan satu tab. Isi chat hanya di memori; arsip terenkripsi
/// disimpan ke Google Drive setelah tiap jawaban selesai.
pub struct ChatState {
    pub entries: Vec<Entry>,
    pub include_context: bool,
    pub draft: String,
    pub streaming: bool,
    pub error: Option<String>,
    pub version: u64,
    /// Percakapan arsip yang sedang aktif (judul, ID, sumber).
    pub conversation: Option<ChatConversation>,
    /// `file_id` Drive dari hasil simpan terakhir.
    pub file_id: Option<String>,
    generation: u64,
    cancel: Option<Arc<AtomicBool>>,
    rx: Option<mpsc::Receiver<Event>>,
}

impl Default for ChatState {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            include_context: true,
            draft: String::new(),
            streaming: false,
            error: None,
            version: 0,
            conversation: None,
            file_id: None,
            generation: 0,
            cancel: None,
            rx: None,
        }
    }
}

struct Event {
    generation: u64,
    text: String,
}

struct GtkSink {
    cancel: Arc<AtomicBool>,
    tx: Mutex<mpsc::Sender<Event>>,
    generation: u64,
}

impl AiStreamSink for GtkSink {
    fn on_delta(&self, text: String) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(Event {
                generation: self.generation,
                text,
            });
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

fn drain(st: &mut ChatState) {
    let Some(rx) = st.rx.take() else { return };
    while let Ok(ev) = rx.try_recv() {
        if ev.generation != st.generation || !st.streaming {
            continue;
        }
        if let Some(last) = st.entries.last_mut() {
            if last.role == "assistant" {
                last.text.push_str(&ev.text);
                st.version += 1;
            }
        }
    }
    st.rx = Some(rx);
}

/// Hentikan generasi yang sedang berjalan (dipakai tombol Hentikan & tab ditutup).
pub fn cancel(st: &mut ChatState) {
    st.generation += 1;
    if let Some(c) = st.cancel.take() {
        c.store(true, Ordering::Relaxed);
    }
    st.rx = None;
    st.streaming = false;
    // Jangan sisakan gelembung asisten kosong saat dihentikan.
    if st
        .entries
        .last()
        .is_some_and(|e| e.role == "assistant" && e.text.is_empty())
    {
        st.entries.pop();
    }
    st.version += 1;
}

/// Salin isi chat ke arsip lalu antrekan simpan. Tidak melakukan apa pun bila
/// percakapan masih kosong atau vault belum siap.
pub fn persist(ctx: &Ctx, source: &str, chat: &Rc<RefCell<ChatState>>) {
    let Some(archive) = ctx.chats() else { return };
    let pending = {
        let mut st = chat.borrow_mut();
        let messages: Vec<ChatMessage> = st
            .entries
            .iter()
            .filter(|e| !e.text.trim().is_empty() && (e.role == "user" || e.role == "assistant"))
            .map(|e| ChatMessage {
                role: e.role.clone(),
                content: e.text.clone(),
            })
            .collect();
        if messages.is_empty() {
            return;
        }

        let mut conversation = st
            .conversation
            .clone()
            .unwrap_or_else(|| archive.new_conversation(source.to_string()));
        if conversation.title.trim().is_empty() {
            if let Some(first) = st
                .entries
                .iter()
                .find(|e| e.role == "user" && !e.text.trim().is_empty())
            {
                conversation.title = chat_title(first.text.clone());
            }
        }
        conversation.messages = messages;
        st.conversation = Some(conversation.clone());
        (conversation, st.file_id.clone())
    };
    ctx.saves.enqueue(ctx, pending.0, pending.1);
}

/// Hentikan jawaban (isi parsial tetap disimpan).
pub fn stop(ctx: &Ctx, session: &Rc<Session>) {
    {
        let mut st = session.chat.borrow_mut();
        cancel(&mut st);
    }
    persist(ctx, &ctx::host_title(&session.host), &session.chat);
}

/// Mulai percakapan baru. Percakapan lama disimpan dulu dan tetap ada di riwayat
/// sampai dihapus manual.
pub fn new_conversation(ctx: &Ctx, session: &Rc<Session>) {
    {
        let mut st = session.chat.borrow_mut();
        cancel(&mut st);
    }
    persist(ctx, &ctx::host_title(&session.host), &session.chat);

    let mut st = session.chat.borrow_mut();
    st.entries.clear();
    st.error = None;
    st.draft.clear();
    st.conversation = None;
    st.file_id = None;
    st.version += 1;
}

/// Pakai percakapan hasil fork dari riwayat sebagai percakapan aktif.
pub fn adopt(ctx: &Ctx, session: &Rc<Session>, fork: ChatConversation) {
    {
        let mut st = session.chat.borrow_mut();
        cancel(&mut st);
    }
    persist(ctx, &ctx::host_title(&session.host), &session.chat);

    {
        let mut st = session.chat.borrow_mut();
        st.entries = fork
            .messages
            .iter()
            .filter(|m| !m.content.trim().is_empty() && (m.role == "user" || m.role == "assistant"))
            .map(|m| Entry {
                role: m.role.clone(),
                text: m.content.clone(),
            })
            .collect();
        st.conversation = Some(fork);
        st.file_id = None;
        st.error = None;
        st.draft.clear();
        st.version += 1;
    }
    persist(ctx, &ctx::host_title(&session.host), &session.chat);
}

/// Arsip dihapus: lepaskan percakapan aktif dari ID itu supaya jawaban
/// berikutnya disimpan sebagai percakapan baru, bukan menghidupkan tombstone.
pub fn forget_deleted(ctx: &Ctx, conversation_id: &str) {
    for session in ctx.sessions.borrow().iter() {
        let mut st = session.chat.borrow_mut();
        if st
            .conversation
            .as_ref()
            .is_some_and(|c| c.id == conversation_id)
        {
            st.conversation = None;
            st.file_id = None;
            st.version += 1;
        }
    }
}

/// Kirim pertanyaan baru untuk sesi ini.
pub fn send(ctx: &Ctx, session: &Rc<Session>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let Some(vault) = ctx.vault() else { return };
    let settings = vault.ai_settings();

    let mut st = session.chat.borrow_mut();
    if st.streaming {
        return;
    }
    if !settings.has_key || settings.model.trim().is_empty() {
        st.error = Some(tr!("Atur penyedia AI dulu di halaman Pengaturan."));
        st.version += 1;
        return;
    }

    let mut history: Vec<ChatMessage> = st
        .entries
        .iter()
        .map(|e| ChatMessage {
            role: e.role.clone(),
            content: e.text.clone(),
        })
        .collect();
    history.push(ChatMessage {
        role: "user".into(),
        content: text.to_string(),
    });
    st.entries.push(Entry {
        role: "user".into(),
        text: text.to_string(),
    });
    st.entries.push(Entry {
        role: "assistant".into(),
        text: String::new(),
    });
    st.draft.clear();
    st.error = None;
    st.streaming = true;
    st.generation += 1;
    let generation = st.generation;
    st.version += 1;

    let context = if st.include_context {
        ai_context::prepare(session).ok().and_then(|c| {
            if c.text.is_empty() {
                None
            } else {
                Some(c.text)
            }
        })
    } else {
        None
    };

    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    st.cancel = Some(cancel.clone());
    st.rx = Some(rx);
    drop(st);

    let sink: Arc<dyn AiStreamSink> = Arc::new(GtkSink {
        cancel,
        tx: Mutex::new(tx),
        generation,
    });
    let chat = session.chat.clone();
    let ctx = ctx.clone();
    let source = ctx::host_title(&session.host);
    glib::MainContext::default().spawn_local(async move {
        let result = zterm_core::ai_chat_stream(vault, history, context, sink).await;
        let mut st = chat.borrow_mut();
        if st.generation != generation {
            return;
        }
        drain(&mut st);
        match result {
            Ok(full) => {
                if !full.is_empty() {
                    if let Some(last) = st.entries.last_mut() {
                        if last.role == "assistant" {
                            last.text = full;
                        }
                    }
                }
            }
            Err(e) => {
                st.error = Some(crate::i18n::msg(&e.to_string()));
                if st
                    .entries
                    .last()
                    .is_some_and(|e| e.role == "assistant" && e.text.is_empty())
                {
                    st.entries.pop();
                }
            }
        }
        st.streaming = false;
        st.cancel = None;
        st.rx = None;
        st.version += 1;
        drop(st);
        // Simpan juga jawaban parsial saat error: arsip tidak menunggu sukses.
        persist(&ctx, &source, &chat);
    });
}

fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn text_label(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .xalign(0.0)
        .build()
}

fn muted(text: &str) -> gtk::Label {
    let l = gtk::Label::builder()
        .label(text)
        .wrap(true)
        .xalign(0.5)
        .build();
    l.add_css_class("zterm-muted");
    l
}

/// Panel kanan yang bisa dipasang di jendela utama.
pub struct ChatPanel {
    root: gtk::Box,
    subtitle: gtk::Label,
    messages: gtk::Box,
    scroll: gtk::ScrolledWindow,
    error: gtk::Label,
    draft: gtk::TextView,
    include: gtk::CheckButton,
    send_btn: gtk::Button,
    stop_btn: gtk::Button,
    retry_btn: gtk::Button,
    shown_session: Cell<usize>,
    shown_version: Cell<u64>,
    on_close: RefCell<Option<Rc<dyn Fn()>>>,
    on_history: RefCell<Option<Rc<dyn Fn()>>>,
}

impl ChatPanel {
    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn set_visible(&self, on: bool) {
        self.root.set_visible(on);
        if !on {
            self.shown_session.set(0);
        }
    }

    /// Daftarkan aksi tombol tutup (untuk mematikan toggle di header).
    pub fn on_close(&self, f: impl Fn() + 'static) {
        *self.on_close.borrow_mut() = Some(Rc::new(f));
    }

    /// Daftarkan aksi tombol Riwayat di header panel.
    pub fn on_history(&self, f: impl Fn() + 'static) {
        *self.on_history.borrow_mut() = Some(Rc::new(f));
    }

    pub fn refresh(&self, ctx: &Ctx) {
        let session = terminal::active_session(ctx);
        let ptr = session
            .as_ref()
            .map(|s| Rc::as_ptr(s) as usize)
            .unwrap_or(0);
        if ptr != self.shown_session.get() {
            self.shown_session.set(ptr);
            self.shown_version.set(u64::MAX);
            if let Some(s) = &session {
                // Salin dulu, lepas borrow sebelum set widget: sinyal `changed`
                // dan `toggled` akan meminjam state yang sama.
                let (draft, include) = {
                    let st = s.chat.borrow();
                    (st.draft.clone(), st.include_context)
                };
                self.draft.buffer().set_text(&draft);
                self.include.set_active(include);
            }
        }

        let settings = ctx.vault().map(|v| v.ai_settings());
        let configured = settings
            .as_ref()
            .is_some_and(|s| s.has_key && !s.model.trim().is_empty());
        let Some(s) = session else { return };

        let mut st = s.chat.borrow_mut();
        drain(&mut st);
        if st.version != self.shown_version.get() {
            self.shown_version.set(st.version);
            render(ctx, &self.messages, &st, configured);
            scroll_to_end(&self.scroll);
        }

        let conversation_id = st.conversation.as_ref().map(|c| c.id.as_str());
        let save = ctx.saves.status(conversation_id);
        let subtitle = if st.streaming {
            tr!("Menjawab…")
        } else if matches!(&save, Some(SaveStatus::Saving)) {
            tr!("Menyimpan…")
        } else if matches!(&save, Some(SaveStatus::Failed(_))) {
            tr!("Belum tersimpan")
        } else if configured {
            settings
                .as_ref()
                .map(|s| s.model.clone())
                .unwrap_or_default()
        } else {
            tr!("Belum diatur")
        };
        self.subtitle.set_label(&subtitle);
        self.retry_btn
            .set_visible(matches!(&save, Some(SaveStatus::Failed(_))));
        let save_error = match &save {
            Some(SaveStatus::Failed(message)) => Some(message.clone()),
            _ => None,
        };
        let message = st.error.clone().or(save_error);
        self.error.set_label(message.as_deref().unwrap_or(""));
        self.error.set_visible(message.is_some());
        self.send_btn.set_visible(!st.streaming);
        self.stop_btn.set_visible(st.streaming);
        self.send_btn
            .set_sensitive(!st.streaming && !st.draft.trim().is_empty());
    }
}

fn scroll_to_end(scroll: &gtk::ScrolledWindow) {
    let adj = scroll.vadjustment();
    glib::timeout_add_local_once(Duration::from_millis(30), move || {
        adj.set_value(adj.upper() - adj.page_size());
    });
}

fn render(ctx: &Ctx, messages: &gtk::Box, st: &ChatState, configured: bool) {
    clear(messages);
    if st.entries.is_empty() {
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 8);
        empty.set_halign(gtk::Align::Center);
        empty.set_valign(gtk::Align::Start);
        empty.set_margin_top(36);
        empty.set_margin_start(14);
        empty.set_margin_end(14);
        empty.append(&icons::image("sparkle", 28));
        let title = gtk::Label::new(Some(&tr!("Belum ada percakapan")));
        title.add_css_class("zterm-card-title");
        empty.append(&title);
        empty.append(&muted(&tr!(
            "Tanya tentang perintah, error, atau isi terminal."
        )));
        if !configured {
            empty.append(&muted(&tr!("Atur penyedia AI dulu di halaman Pengaturan.")));
            let open = gtk::Button::builder()
                .label(&tr!("Buka pengaturan"))
                .build();
            open.add_css_class("suggested-action");
            open.set_halign(gtk::Align::Center);
            let c = ctx.clone();
            open.connect_clicked(move |_| c.show_page("settings"));
            empty.append(&open);
        }
        messages.append(&empty);
        return;
    }

    for e in &st.entries {
        if e.role == "user" {
            let label = text_label(&e.text);
            label.add_css_class("zterm-bubble-user");
            label.set_halign(gtk::Align::End);
            label.set_max_width_chars(38);
            messages.append(&label);
            continue;
        }

        let card = gtk::Box::new(gtk::Orientation::Vertical, 5);
        card.add_css_class("zterm-bubble-ai");
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        head.append(&icons::image("sparkle", 14));
        let who = gtk::Label::new(Some("AI"));
        who.add_css_class("zterm-hint");
        head.append(&who);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        head.append(&spacer);
        let copy = icons::button("copy", &tr!("Salin jawaban"));
        let text = e.text.clone();
        let c = ctx.clone();
        copy.connect_clicked(move |_| {
            ctx::copy_text(&text);
            c.toast(&tr!("Jawaban disalin"));
        });
        head.append(&copy);
        card.append(&head);
        card.append(&text_label(if e.text.is_empty() {
            "…"
        } else {
            e.text.as_str()
        }));
        messages.append(&card);
    }
}

/// Bangun panel chat kanan (tersembunyi sampai tombol header dinyalakan).
pub fn build(ctx: &Ctx) -> Rc<ChatPanel> {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.set_width_request(360);
    root.add_css_class("zterm-ai-panel");
    root.set_visible(false);

    // ---- Header ----
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    head.set_margin_top(8);
    head.set_margin_bottom(8);
    head.set_margin_start(12);
    head.set_margin_end(8);
    head.append(&icons::image("sparkle", 18));
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
    titles.set_hexpand(true);
    let title = gtk::Label::builder()
        .label(tr!("Chat AI"))
        .xalign(0.0)
        .build();
    title.add_css_class("zterm-card-title");
    let subtitle = gtk::Label::builder()
        .label(tr!("Belum diatur"))
        .xalign(0.0)
        .build();
    subtitle.add_css_class("zterm-hint");
    titles.append(&title);
    titles.append(&subtitle);
    head.append(&titles);
    let retry_btn = icons::button("arrows-clockwise", &tr!("Coba simpan lagi"));
    retry_btn.set_visible(false);
    let history_btn = icons::button("clock", &tr!("Riwayat chat"));
    let new_btn = icons::button("plus", &tr!("Percakapan baru"));
    let close_btn = icons::button("x", &tr!("Tutup panel chat"));
    head.append(&retry_btn);
    head.append(&history_btn);
    head.append(&new_btn);
    head.append(&close_btn);
    root.append(&head);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    // ---- Pesan ----
    let messages = gtk::Box::new(gtk::Orientation::Vertical, 10);
    messages.set_margin_top(12);
    messages.set_margin_bottom(12);
    messages.set_margin_start(12);
    messages.set_margin_end(12);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&messages)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    root.append(&scroll);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    // ---- Composer ----
    let bottom = gtk::Box::new(gtk::Orientation::Vertical, 8);
    bottom.set_margin_top(8);
    bottom.set_margin_bottom(10);
    bottom.set_margin_start(12);
    bottom.set_margin_end(12);

    let error = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    error.add_css_class("zterm-error");
    bottom.append(&error);

    let ctx_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let include = gtk::CheckButton::with_label(&tr!("Sertakan konteks terminal"));
    include.set_active(true);
    ctx_row.append(&include);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    ctx_row.append(&spacer);
    let preview = icons::button("eye", &tr!("Pratinjau konteks"));
    ctx_row.append(&preview);
    bottom.append(&ctx_row);

    let draft = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    let draft_scroll = gtk::ScrolledWindow::builder()
        .child(&draft)
        .min_content_height(58)
        .max_content_height(120)
        .build();
    draft_scroll.add_css_class("card");
    bottom.append(&draft_scroll);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    actions.append(&spacer);
    let send_btn = gtk::Button::builder().build();
    send_btn.set_child(Some(&icons::content("paper-plane-tilt", &tr!("Kirim"))));
    send_btn.add_css_class("suggested-action");
    actions.append(&send_btn);
    let stop_btn = gtk::Button::builder().build();
    stop_btn.set_child(Some(&icons::content("stop", &tr!("Hentikan"))));
    stop_btn.set_visible(false);
    actions.append(&stop_btn);
    bottom.append(&actions);
    root.append(&bottom);

    let panel = Rc::new(ChatPanel {
        root,
        subtitle,
        messages,
        scroll,
        error,
        draft,
        include: include.clone(),
        send_btn: send_btn.clone(),
        stop_btn: stop_btn.clone(),
        retry_btn: retry_btn.clone(),
        shown_session: Cell::new(0),
        shown_version: Cell::new(u64::MAX),
        on_close: RefCell::new(None),
        on_history: RefCell::new(None),
    });

    // ---- Aksi ----
    {
        let c = ctx.clone();
        let p = panel.clone();
        new_btn.connect_clicked(move |_| {
            if let Some(s) = terminal::active_session(&c) {
                new_conversation(&c, &s);
                p.draft.buffer().set_text("");
                p.refresh(&c);
            }
        });
    }
    {
        let c = ctx.clone();
        let p = panel.clone();
        retry_btn.connect_clicked(move |_| {
            c.saves.retry_now(&c);
            p.refresh(&c);
        });
    }
    {
        let p = panel.clone();
        history_btn.connect_clicked(move |_| {
            if let Some(f) = p.on_history.borrow().as_ref() {
                f();
            }
        });
    }
    {
        let p = panel.clone();
        close_btn.connect_clicked(move |_| {
            if let Some(f) = p.on_close.borrow().as_ref() {
                f();
            }
        });
    }
    {
        let c = ctx.clone();
        let p = panel.clone();
        send_btn.connect_clicked(move |_| {
            if let Some(s) = terminal::active_session(&c) {
                let buf = p.draft.buffer();
                let text = buf
                    .text(&buf.start_iter(), &buf.end_iter(), true)
                    .to_string();
                send(&c, &s, &text);
                buf.set_text("");
                p.refresh(&c);
                p.draft.grab_focus();
            }
        });
    }
    {
        let c = ctx.clone();
        let p = panel.clone();
        stop_btn.connect_clicked(move |_| {
            if let Some(s) = terminal::active_session(&c) {
                stop(&c, &s);
                p.refresh(&c);
            }
        });
    }
    {
        let c = ctx.clone();
        include.connect_toggled(move |b| {
            if let Some(s) = terminal::active_session(&c) {
                s.chat.borrow_mut().include_context = b.is_active();
            }
        });
    }
    {
        let c = ctx.clone();
        preview.connect_clicked(move |_| {
            if let Some(s) = terminal::active_session(&c) {
                ai_context::open(&s);
            }
        });
    }
    {
        let c = ctx.clone();
        let p = panel.clone();
        let buf = panel.draft.buffer();
        buf.connect_changed(move |buf| {
            if let Some(s) = terminal::active_session(&c) {
                let text = buf
                    .text(&buf.start_iter(), &buf.end_iter(), true)
                    .to_string();
                s.chat.borrow_mut().draft = text;
            }
            p.refresh(&c);
        });
    }

    // Polling ringan selama panel terbuka: delta streaming tiba lewat channel
    // dari thread klien HTTP, lalu di-drain ke state di main loop GTK.
    {
        let c = ctx.clone();
        let p = panel.clone();
        glib::timeout_add_local(Duration::from_millis(80), move || {
            if p.root.is_visible() {
                p.refresh(&c);
            }
            glib::ControlFlow::Continue
        });
    }

    panel
}
