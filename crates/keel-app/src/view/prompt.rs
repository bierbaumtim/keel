//! The dialog for SSH key passphrases. Questions from several repositories wait
//! in line; an answer goes to ssh and is kept nowhere.

use super::style::overlay;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use keel_git::{Asker, Question};
use rust_i18n::t;

use super::Keel;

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

    pub(super) fn passphrase_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let question = self.prompts.queue.front()?.question.clone();
        if self.prompts.input.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).masked(true));
            input.update(cx, |input, cx| input.focus(window, cx));
            let enter = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                }
            });
            self.prompts.input = Some((input, enter));
        }
        let (input, _) = self.prompts.input.as_ref()?;
        let others = self.prompts.queue.len() - 1;

        let panel = v_flex()
            .w(px(560.))
            .p_4()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_lg()
            .child(t!("passphrase_title").to_string())
            .child(
                v_flex()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(question.repo.display().to_string())
                    .child(question.prompt),
            )
            .child(Input::new(input))
            .children((others > 0).then(|| {
                div()
                    .text_sm()
                    .child(t!("passphrase_more", n = others).to_string())
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("passphrase-ok")
                            .cursor_pointer()
                            .primary()
                            .label("OK")
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    )
                    .child(
                        Button::new("passphrase-skip")
                            .cursor_pointer()
                            .label(t!("skip").to_string())
                            .on_click(cx.listener(|this, _, _, cx| this.answer(None, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("passphrase-abort")
                            .cursor_pointer()
                            .label(t!("cancel_all").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel();
                                cx.notify();
                            })),
                    ),
            );
        Some(overlay(panel, cx).capture_key_down(cx.listener(
            |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.answer(None, cx);
                }
            },
        )))
    }
}
