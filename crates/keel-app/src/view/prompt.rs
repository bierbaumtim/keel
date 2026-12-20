//! The dialog for SSH and GPG key passphrases. Questions from several repositories wait
//! in line; an answer goes to ssh or gpg and is kept nowhere.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;
use keel_git::{Asker, Question};
use rust_i18n::t;

use super::Keel;
use super::modal::{action, frame};

/// A waiting question. Dropping `reply` skips it.
struct Ask {
    question: Question,
    over: Arc<AtomicBool>,
    reply: mpsc::Sender<Option<String>>,
}

pub struct Prompts {
    sender: async_channel::Sender<Ask>,
    queue: VecDeque<Ask>,
    /// A fresh field per question, so that no earlier input survives in it.
    input: Option<(Entity<InputState>, Subscription)>,
}

impl Prompts {
    pub fn new(window: &mut Window, cx: &mut Context<Keel>) -> Self {
        let (sender, receiver) = async_channel::unbounded::<Ask>();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(ask) = receiver.recv().await {
                this.update(cx, |this, cx| {
                    // Arrived after "cancel": nobody is going to answer it.
                    if !ask.over.load(Ordering::Relaxed) {
                        this.prompts.queue.push_back(ask);
                        cx.notify();
                    }
                })?;
            }
            gpui_kit::private::anyhow::Ok(())
        })
        .detach();
        Self {
            sender,
            queue: VecDeque::new(),
            input: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// What the git runner calls, on one of its threads, and waits for.
    /// `over` is set once the action it belongs to has ended or was cancelled.
    pub fn asker(&self, over: Arc<AtomicBool>) -> Asker {
        let sender = self.sender.clone();
        Arc::new(move |question| {
            let (reply, answer) = mpsc::channel();
            let over = over.clone();
            sender
                .send_blocking(Ask {
                    question,
                    reply,
                    over,
                })
                .ok()?;
            answer.recv().ok().flatten()
        })
    }

    /// Drops every question; each waiting git command gets no answer.
    pub fn clear(&mut self) {
        self.queue.clear();
        self.input = None;
    }

    /// Drops the questions of one action; those of others stay.
    pub fn end(&mut self, over: &Arc<AtomicBool>) {
        over.store(true, Ordering::Relaxed);
        let first = |queue: &VecDeque<Ask>| queue.front().map(|ask| ask.question.clone());
        let before = first(&self.queue);
        self.queue.retain(|ask| !ask.over.load(Ordering::Relaxed));
        if first(&self.queue) != before {
            self.input = None;
        }
    }

    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        self.queue.len()
    }

    #[cfg(test)]
    pub fn field(&self) -> Option<Entity<InputState>> {
        self.input.as_ref().map(|(input, _)| input.clone())
    }
}

impl Keel {
    /// Whether a passphrase is asked for right now.
    pub(super) fn asking(&self) -> bool {
        !self.prompts.is_empty()
    }

    /// Answers the first waiting question; `None` skips it.
    pub(super) fn answer(&mut self, secret: Option<String>, cx: &mut Context<Self>) {
        if let Some(ask) = self.prompts.queue.pop_front() {
            let _ = ask.reply.send(secret);
        }
        self.prompts.input = None;
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if let Some((input, _)) = &self.prompts.input {
            let secret = input.read(cx).value().to_string();
            self.answer(Some(secret), cx);
        }
    }

    /// A field for the first waiting question. `focus` is for a dialog that is
    /// open already; one that opens focuses its first field itself.
    pub(super) fn ensure_passphrase_field(
        &mut self,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.asking() || self.prompts.input.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        if focus {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let enter = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(cx);
            }
        });
        self.prompts.input = Some((input, enter));
    }

    pub(super) fn passphrase_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Dialog {
        let (Some(ask), Some((input, _))) = (self.prompts.queue.front(), &self.prompts.input)
        else {
            return dialog;
        };
        let question = ask.question.clone();
        let text = shown(&question.prompt);
        let others = self.prompts.queue.len() - 1;
        let body = v_flex()
            .gap_3()
            .child(
                v_flex()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(question.repo.display().to_string())
                    .child(text),
            )
            .child(Input::new(input))
            .children((others > 0).then(|| {
                div()
                    .text_sm()
                    .child(t!("passphrase_more", n = others).to_string())
            }));
        let actions = vec![
            action(
                Button::new("passphrase-abort").label(t!("cancel_all").to_string()),
                false,
                |this: &mut Self, _, cx| {
                    this.cancel();
                    cx.notify();
                },
                cx,
            ),
            action(
                Button::new("passphrase-skip").label(t!("skip").to_string()),
                false,
                |this: &mut Self, _, cx| this.answer(None, cx),
                cx,
            ),
            action(
                Button::new("passphrase-ok").primary().label("OK"),
                false,
                |this: &mut Self, _, cx| this.submit(cx),
                cx,
            ),
        ];
        let skip = |this: &mut Self, cx: &mut Context<Self>| this.answer(None, cx);
        frame(
            dialog,
            t!("passphrase_title").into(),
            body,
            actions,
            skip,
            cx,
        )
        .w(px(560.))
    }
}

/// ssh's prompt as it is; the one for gpg is ours, so it is translated.
fn shown(prompt: &str) -> String {
    let key = |start: &str| {
        let rest = prompt.strip_prefix(start)?;
        Some(rest.trim_end().trim_end_matches(':').to_owned())
    };
    if let Some(key) = key("Enter passphrase for GPG key ") {
        t!("gpg_prompt", key = key).into()
    } else if let Some(key) = key("Enter passphrase again for GPG key ") {
        t!("gpg_prompt_again", key = key).into()
    } else {
        prompt.to_owned()
    }
}
