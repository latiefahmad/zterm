//! Antrean simpan arsip chat di memori.
//!
//! Satu percakapan hanya punya satu snapshot terbaru di antrean. Snapshot
//! diunggah ke Google Drive lalu indeks perangkat diperbarui oleh core. Bila
//! gagal, Zterm mencoba lagi tiap 30 detik selama app masih terbuka.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::glib;
use zterm_core::ChatConversation;

use crate::ctx::Ctx;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveStatus {
    Saving,
    Failed(String),
}

struct Pending {
    conversation: ChatConversation,
    file_id: Option<String>,
}

struct Inner {
    pending: Vec<Pending>,
    status: HashMap<String, SaveStatus>,
    /// Percakapan yang arsipnya sudah dihapus; jangan simpan lagi.
    forgotten: HashSet<String>,
    running: bool,
    retry: Option<glib::SourceId>,
    generation: u64,
}

pub struct ChatSaves {
    inner: RefCell<Inner>,
}

impl ChatSaves {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            inner: RefCell::new(Inner {
                pending: Vec::new(),
                status: HashMap::new(),
                forgotten: HashSet::new(),
                running: false,
                retry: None,
                generation: 0,
            }),
        })
    }

    /// Antrekan snapshot terbaru; snapshot lama untuk percakapan yang sama diganti.
    pub fn enqueue(
        self: &Rc<Self>,
        ctx: &Ctx,
        conversation: ChatConversation,
        file_id: Option<String>,
    ) {
        let id = conversation.id.clone();
        {
            let mut inner = self.inner.borrow_mut();
            if inner.forgotten.contains(&id) {
                return;
            }
            let known = inner
                .pending
                .iter()
                .find(|p| p.conversation.id == id)
                .and_then(|p| p.file_id.clone())
                .or(file_id);
            match inner.pending.iter().position(|p| p.conversation.id == id) {
                Some(i) => {
                    inner.pending[i] = Pending {
                        conversation,
                        file_id: known,
                    }
                }
                None => inner.pending.push(Pending {
                    conversation,
                    file_id: known,
                }),
            }
            inner.status.insert(id, SaveStatus::Saving);
            if let Some(retry) = inner.retry.take() {
                retry.remove();
            }
        }
        self.start(ctx);
        ctx.changed();
    }

    pub fn status(&self, conversation_id: Option<&str>) -> Option<SaveStatus> {
        let id = conversation_id?;
        self.inner.borrow().status.get(id).cloned()
    }

    /// Arsip dihapus: buang snapshot yang menunggu dan tolak simpan berikutnya
    /// untuk ID tersebut. Simpan yang sedang berjalan akan berhenti sendiri
    /// lewat `ChatSaveResult.deleted` dari core.
    pub fn forget(&self, ctx: &Ctx, conversation_id: &str) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.forgotten.insert(conversation_id.to_string());
            inner
                .pending
                .retain(|p| p.conversation.id != conversation_id);
            inner.status.remove(conversation_id);
            if inner.pending.is_empty() {
                if let Some(retry) = inner.retry.take() {
                    retry.remove();
                }
            }
        }
        ctx.changed();
    }

    /// Masih ada snapshot yang belum selesai diunggah (atau sedang diunggah).
    pub fn any_unsaved(&self) -> bool {
        let inner = self.inner.borrow();
        inner.running || !inner.pending.is_empty()
    }

    /// Coba lagi sekarang, mis. setelah login Google berhasil.
    pub fn retry_now(self: &Rc<Self>, ctx: &Ctx) {
        {
            let mut inner = self.inner.borrow_mut();
            if inner.pending.is_empty() {
                return;
            }
            if let Some(retry) = inner.retry.take() {
                retry.remove();
            }
        }
        self.start(ctx);
    }

    /// Vault terkunci: hentikan antrean dan lupakan snapshot (kunci vault sudah hilang).
    pub fn shutdown(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.generation += 1;
        inner.pending.clear();
        inner.status.clear();
        inner.forgotten.clear();
        inner.running = false;
        if let Some(retry) = inner.retry.take() {
            retry.remove();
        }
    }

    /// Tunggu antrean selesai, maksimal `timeout`. Dipakai sebelum app ditutup.
    pub async fn flush(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while self.any_unsaved() && Instant::now() < deadline {
            glib::timeout_future(Duration::from_millis(120)).await;
        }
    }

    fn stale(&self, generation: u64) -> bool {
        self.inner.borrow().generation != generation
    }

    fn start(self: &Rc<Self>, ctx: &Ctx) {
        let generation = {
            let mut inner = self.inner.borrow_mut();
            if inner.running || inner.pending.is_empty() {
                return;
            }
            inner.running = true;
            inner.generation
        };
        let this = self.clone();
        let ctx = ctx.clone();
        glib::MainContext::default().spawn_local(async move {
            this.run(ctx, generation).await;
        });
    }

    async fn run(self: Rc<Self>, ctx: Ctx, generation: u64) {
        loop {
            let item = {
                let mut inner = self.inner.borrow_mut();
                if inner.generation != generation {
                    return;
                }
                if inner.pending.is_empty() {
                    inner.running = false;
                    return;
                }
                inner.pending.remove(0)
            };

            let Some(archive) = ctx.chats() else {
                self.stop(generation);
                return;
            };
            let Some(google) = ctx.google() else {
                self.fail(
                    &ctx,
                    generation,
                    item,
                    tr!("Masuk Google untuk menyimpan riwayat chat."),
                );
                return;
            };

            let token = match google.access_token().await {
                Ok(token) => token,
                Err(e) => {
                    if self.stale(generation) {
                        return;
                    }
                    if self
                        .inner
                        .borrow()
                        .forgotten
                        .contains(&item.conversation.id)
                    {
                        continue;
                    }
                    self.fail(&ctx, generation, item, crate::i18n::msg(&e.to_string()));
                    return;
                }
            };
            if self.stale(generation) {
                return;
            }

            match archive
                .save(token, item.conversation.clone(), item.file_id.clone())
                .await
            {
                Ok(result) if result.deleted => {
                    if self.stale(generation) {
                        return;
                    }
                    let id = result.entry.id.clone();
                    {
                        let mut inner = self.inner.borrow_mut();
                        inner.forgotten.insert(id.clone());
                        inner.pending.retain(|p| p.conversation.id != id);
                        inner.status.remove(&id);
                        if inner.pending.is_empty() {
                            if let Some(retry) = inner.retry.take() {
                                retry.remove();
                            }
                        }
                    }
                    ctx.changed();
                    continue;
                }
                Ok(result) => {
                    if self.stale(generation) {
                        return;
                    }
                    let index_error = result.index_error.clone();
                    let result_file_id = result.entry.file_id.clone();
                    let result_id = result.entry.id.clone();
                    {
                        let mut inner = self.inner.borrow_mut();
                        for pending in inner
                            .pending
                            .iter_mut()
                            .filter(|p| p.conversation.id == result_id)
                        {
                            pending.file_id = Some(result_file_id.clone());
                        }
                        if index_error.is_none()
                            && !inner
                                .pending
                                .iter()
                                .any(|p| p.conversation.id == result_id)
                        {
                            inner.status.remove(&result_id);
                        }
                    }

                    if let Some(err) = index_error {
                        self.requeue(
                            &ctx,
                            generation,
                            Pending {
                                conversation: item.conversation,
                                file_id: Some(result_file_id),
                            },
                            Some(crate::i18n::msg(&err)),
                        );
                        return;
                    }
                    ctx.changed();
                }
                Err(e) => {
                    if self.stale(generation) {
                        return;
                    }
                    if self
                        .inner
                        .borrow()
                        .forgotten
                        .contains(&item.conversation.id)
                    {
                        continue;
                    }
                    self.fail(&ctx, generation, item, crate::i18n::msg(&e.to_string()));
                    return;
                }
            }
        }
    }

    fn stop(&self, generation: u64) {
        let mut inner = self.inner.borrow_mut();
        if inner.generation == generation {
            inner.running = false;
        }
    }

    fn fail(self: &Rc<Self>, ctx: &Ctx, generation: u64, item: Pending, message: String) {
        self.requeue(ctx, generation, item, Some(message));
    }

    fn requeue(
        self: &Rc<Self>,
        ctx: &Ctx,
        generation: u64,
        item: Pending,
        message: Option<String>,
    ) {
        let forgotten = self
            .inner
            .borrow()
            .forgotten
            .contains(&item.conversation.id);
        if forgotten {
            let mut inner = self.inner.borrow_mut();
            if inner.generation != generation {
                return;
            }
            inner.running = false;
            if inner.pending.is_empty() {
                if let Some(retry) = inner.retry.take() {
                    retry.remove();
                }
            }
            drop(inner);
            self.start(ctx);
            ctx.changed();
            return;
        }
        let newer = {
            let mut inner = self.inner.borrow_mut();
            if inner.generation != generation {
                return;
            }
            inner.running = false;
            let newer = inner
                .pending
                .iter()
                .any(|p| p.conversation.id == item.conversation.id);
            if !newer {
                if let Some(message) = message {
                    inner
                        .status
                        .insert(item.conversation.id.clone(), SaveStatus::Failed(message));
                }
                inner.pending.insert(0, item);
            }
            newer
        };
        if newer {
            // Snapshot yang lebih baru sudah menunggu; simpan sekarang, bukan
            // mengulang snapshot lama setelah 30 detik.
            if let Some(retry) = self.inner.borrow_mut().retry.take() {
                retry.remove();
            }
            self.start(ctx);
        } else {
            self.postpone(ctx, generation);
        }
        ctx.changed();
    }

    fn postpone(self: &Rc<Self>, ctx: &Ctx, generation: u64) {
        let mut inner = self.inner.borrow_mut();
        inner.running = false;
        if inner.pending.is_empty() || inner.generation != generation {
            return;
        }
        if let Some(retry) = inner.retry.take() {
            retry.remove();
        }
        let this = self.clone();
        let ctx = ctx.clone();
        inner.retry = Some(glib::timeout_add_seconds_local_once(30, move || {
            {
                let mut inner = this.inner.borrow_mut();
                if inner.generation != generation {
                    return;
                }
                inner.retry = None;
            }
            this.start(&ctx);
        }));
    }
}
