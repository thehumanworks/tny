//! Tiny owns both the terminal and the unsent composer. Each block has
//! one live session. No review state is recovered from the journal.
use super::{App, Key, Stream, WorkerId, history::Entry};
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicU64, Ordering},
};
use tny_kernel::journal::Message;
use tny_ui::{document, driver, single, ui};

#[derive(Default)]
pub(super) struct Reviews {
    pub ready: VecDeque<ui::Session>,
    pub active: Option<ui::Session>,
    pub returning: bool,
    saved: bool,
}

impl Reviews {
    pub fn new(saved: bool) -> Self {
        Self {
            saved,
            ..Self::default()
        }
    }

    pub fn receive(&mut self, session: &str, worker: WorkerId, docs: Vec<document::Document>) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let message = NEXT.fetch_add(1, Ordering::Relaxed);
        *self = Self::default();
        for (block, doc) in docs.into_iter().enumerate() {
            let instance = format!("{session}-{}-{message}-{block}", worker.0);
            let review = ui::Session::new(doc, &instance, 1);
            if review.interactive() {
                self.ready.push_back(review);
            }
        }
    }
}

impl App {
    pub(super) fn review_key(&mut self, key: &Key) {
        // The keyboard belongs to this form until completion. Absolute
        // terminal mouse coordinates are not relative to this inline frame.
        if matches!(key, Key::Pointer(..)) {
            return;
        }
        let worker = &mut self.work[self.active];
        let Some(review) = &mut worker.reviews.active else {
            return;
        };
        let Some(event) = driver::event(key) else {
            return;
        };
        match review.handle(event) {
            Ok(Some(_)) => {
                let draft = review.draft();
                worker.reviews.active = None;
                worker.reviews.returning = true;
                if let Some(text) = draft
                    && !worker.editor.stage(&text)
                {
                    self.alert = Some("Draft too large · earlier text kept".into());
                }
            }
            Ok(None) => {}
            Err(error) => self.alert = Some(single(&error)),
        }
    }

    /// A resumed worker may display its last marked answer on request.
    /// Rendering a copy cannot restore any input target or write the session.
    pub(super) fn replay_review(&mut self) -> bool {
        let width = self.screen.dims.0 - 1;
        let worker = &mut self.work[self.active];
        if !worker.reviews.saved {
            return false;
        }
        let Some(Message::Assistant { text, .. }) =
            worker.session.as_ref().and_then(|s| s.messages().last())
        else {
            return false;
        };
        if !text.contains("tny-ui") && !text.contains("tny-md") {
            return false;
        }
        let mut reply = Stream::with_copy();
        let (rows, _) = reply.finish_marked(Some(text), width);
        let mut layout = tny_ui::Layout {
            rows,
            copies: reply.take_copies(),
            ..Default::default()
        };
        layout.append(reply.card.chat_copyable(width, usize::MAX, 0));
        worker.reviews.saved = false;
        self.screen.print(" Saved answer · read-only");
        self.screen.entry(Entry {
            text: layout.rows.join("\n"),
            copies: layout.copies,
            section: None,
        });
        true
    }
}
