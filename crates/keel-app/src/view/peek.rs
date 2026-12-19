//! A hidden sidebar shown over what is beside it, once the pointer has rested on
//! its button.

use std::time::Duration;

use gpui_kit::*;

/// How long the pointer has to rest on the button.
const DELAY: Duration = Duration::from_millis(300);

#[derive(Default)]
pub struct Peek {
    open: bool,
    /// Dropped, and so called off, when the pointer leaves in time.
    pending: Option<Task<()>>,
}

impl Peek {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The pointer came onto or left the button.
    pub fn hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.pending = (hovered && !self.open).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DELAY).await;
                // Gone with its view: nothing to show.
                let _ = this.update(cx, |this, cx| {
                    this.open = true;
                    cx.notify();
                });
            })
        });
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        if std::mem::take(&mut self.open) {
            cx.notify();
        }
    }
}
