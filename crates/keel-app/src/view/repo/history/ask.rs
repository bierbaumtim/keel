//! The dialog that asks for a name, and what is done with it.

use super::*;

/// What a name is being asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    Branch(String),
    Rename(String),
    Upstream(String),
    Tag(String),
    Stash,
    AddRemote,
    RenameRemote(String),
    /// Branch and folder of a new worktree.
    Worktree,
    /// New address of the remote.
    RemoteUrl(String),
}

pub struct Ask {
    pub purpose: Purpose,
    pub name: Entity<InputState>,
    /// Message of a tag, address of a new remote.
    pub note: Entity<InputState>,
    /// Switch to the new branch, or stash untracked files too.
    pub option: bool,
    _enter: Subscription,
}

impl RepoView {
    /// Asks for a name (and more) before doing what `purpose` says.
    pub(in crate::view::repo) fn ask(
        &mut self,
        purpose: Purpose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| InputState::new(window, cx));
        let note = cx.new(|cx| InputState::new(window, cx));
        // An address is not filled in: it may carry credentials.
        if let Purpose::Rename(old) | Purpose::RenameRemote(old) = &purpose {
            let old = old.clone();
            name.update(cx, |name, cx| name.set_value(old, window, cx));
        }
        // Beside the repository; the branch name is added by hand.
        if purpose == Purpose::Worktree {
            let beside = format!("{}-", self.path.display());
            note.update(cx, |note, cx| note.set_value(beside, window, cx));
        }
        name.update(cx, |name, cx| name.focus(window, cx));
        let enter = cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.answer(cx);
            }
        });
        // Switching to a new branch is usual; stashing new files is git's opt-in.
        let option = matches!(purpose, Purpose::Branch(_));
        self.history.ask = Some(Ask {
            purpose,
            name,
            note,
            option,
            _enter: enter,
        });
        cx.notify();
    }

    pub(in crate::view::repo) fn answer(&mut self, cx: &mut Context<Self>) {
        // `act` would drop what was typed; the dialog waits instead.
        if self.busy {
            return;
        }
        let Some(ask) = &self.history.ask else { return };
        let name = ask.name.read(cx).value().trim().to_owned();
        let note = ask.note.read(cx).value().trim().to_owned();
        // Only a stash may go without a name.
        if name.is_empty() && ask.purpose != Purpose::Stash
            || note.is_empty() && matches!(ask.purpose, Purpose::AddRemote | Purpose::Worktree)
        {
            return;
        }
        let option = ask.option;
        let purpose = ask.purpose.clone();
        self.history.ask = None;
        self.act(
            cx,
            move |git, repo| match &purpose {
                Purpose::Branch(start) => git.create_branch(repo, &name, start, option),
                Purpose::Rename(old) => git.rename_branch(repo, old, &name),
                Purpose::Upstream(branch) => git.set_upstream(repo, branch, &name),
                Purpose::Tag(rev) => git.create_tag(repo, &name, rev, &note),
                Purpose::Stash => git.stash_save(repo, &name, option),
                Purpose::AddRemote => git.add_remote(repo, &name, &note),
                Purpose::Worktree => git.add_worktree(repo, &note, &name, option),
                Purpose::RenameRemote(old) => git.rename_remote(repo, old, &name),
                Purpose::RemoteUrl(remote) => git.set_remote_url(repo, remote, &name),
            },
            |_, _, _| {},
        );
        cx.notify();
    }

    pub(in crate::view::repo) fn ask_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let ask = self.history.ask.as_ref()?;
        let (title, option) = match &ask.purpose {
            Purpose::Branch(_) => (t!("ask_branch"), Some(t!("switch_to_it"))),
            Purpose::Rename(_) => (t!("ask_rename"), None),
            Purpose::Upstream(_) => (t!("ask_upstream"), None),
            Purpose::Tag(_) => (t!("ask_tag"), None),
            Purpose::Stash => (t!("ask_stash"), Some(t!("with_untracked"))),
            Purpose::AddRemote => (t!("ask_remote_name"), None),
            Purpose::Worktree => (t!("ask_branch"), Some(t!("new_branch_option"))),
            Purpose::RenameRemote(_) => (t!("ask_remote_rename"), None),
            Purpose::RemoteUrl(_) => (t!("ask_remote_url"), None),
        };
        let panel = v_flex()
            .w(px(460.))
            .p_4()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_lg()
            .child(title.to_string())
            .child(Input::new(&ask.name))
            .children(
                match ask.purpose {
                    Purpose::Tag(_) => Some(t!("tag_message")),
                    Purpose::AddRemote => Some(t!("ask_remote_url")),
                    Purpose::Worktree => Some(t!("ask_folder")),
                    _ => None,
                }
                .map(|label| {
                    v_flex()
                        .gap_1()
                        .child(label.to_string())
                        .child(Input::new(&ask.note))
                }),
            )
            .children(option.map(|label| {
                Checkbox::new("ask-option")
                    .cursor_pointer()
                    .label(label.to_string())
                    .checked(ask.option)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        if let Some(ask) = &mut this.history.ask {
                            ask.option = *checked;
                        }
                        cx.notify();
                    }))
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("ask-no")
                            .cursor_pointer()
                            .label(t!("cancel").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.history.ask = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("ask-yes")
                            .cursor_pointer()
                            .primary()
                            .off_if(self.busy)
                            .label("OK")
                            .on_click(cx.listener(|this, _, _, cx| this.answer(cx))),
                    ),
            );
        Some(overlay(panel, cx))
    }
}
