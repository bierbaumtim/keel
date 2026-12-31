//! Answers what plugins ask of the keychain, one request after another, and
//! keeps the names of their secrets so that they can be deleted with them.

use gpui_kit::*;
use keel_plugin_protocol::{Secret, SecretOp, ToPlugin};
use rust_i18n::t;

use crate::secrets::check;
use crate::view::Keel;

/// How many secrets one plugin may keep.
const MAX_SECRETS: usize = 100;
/// How many of its requests may wait for the keychain.
const PENDING: usize = 64;

/// The value a `get` found, or why a request failed.
type Answer = Result<Option<String>, String>;

impl Keel {
    pub(super) fn plugin_secret(
        &mut self,
        id: &str,
        request: u64,
        op: SecretOp,
        key: String,
        value: Option<Secret>,
        cx: &mut Context<Self>,
    ) {
        let value = value.map(|value| value.0).unwrap_or_default();
        let (Some(setup), Some(loaded)) = (&self.setup, self.plugins.get_mut(id)) else {
            return;
        };
        let secrets = setup.secrets.clone();
        let refusal = check(&key, &value).err().or_else(|| {
            (loaded.asking >= PENDING).then(|| "too many requests are waiting".to_owned())
        });
        if let Some(error) = refusal {
            return self.answer_secret(id, request, Err(error), cx);
        }
        loaded.asking += 1;
        let before = loaded.keychain.take();
        let plugin = id.to_owned();
        loaded.keychain = Some(cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            // Named before it is written, so that none is left without a name.
            let recorded = this.update(cx, |this, _| match op {
                SecretOp::Set => this.record_secret(&plugin, &key),
                _ => Ok(()),
            });
            let Ok(recorded) = recorded else { return };
            let result = match recorded {
                Err(error) => Err(error),
                Ok(()) => {
                    let (plugin, key) = (plugin.clone(), key.clone());
                    let asked = cx.background_executor().spawn(async move {
                        match op {
                            SecretOp::Get => secrets.get(&plugin, &key),
                            SecretOp::Set => secrets.set(&plugin, &key, &value).map(|()| None),
                            SecretOp::Delete => secrets.delete(&plugin, &key).map(|()| None),
                        }
                    });
                    asked.await
                }
            };
            this.update(cx, |this, cx| {
                if let Some(loaded) = this.plugins.get_mut(&plugin) {
                    loaded.asking -= 1;
                }
                if op == SecretOp::Delete && result.is_ok() {
                    this.drop_secret_name(&plugin, &key);
                }
                this.answer_secret(&plugin, request, result, cx);
            })
            .ok();
        }));
    }

    fn answer_secret(&mut self, id: &str, request: u64, result: Answer, cx: &mut Context<Self>) {
        let (value, error) = match result {
            Ok(value) => (value.map(Secret), None),
            Err(error) => (None, Some(error)),
        };
        let message = ToPlugin::SecretResult {
            request,
            value,
            error,
        };
        self.plugin_send(id, message, cx);
    }

    fn record_secret(&mut self, id: &str, key: &str) -> Result<(), String> {
        let entry = self.config.plugins.iter_mut().find(|p| p.id == id);
        let Some(entry) = entry else {
            return Err("the plugin is not listed".into());
        };
        if entry.secrets.iter().any(|name| name == key) {
            return Ok(());
        }
        if entry.secrets.len() >= MAX_SECRETS {
            return Err(format!("at most {MAX_SECRETS} secrets"));
        }
        entry.secrets.push(key.to_owned());
        let saved = self.try_save();
        if saved.is_err()
            && let Some(entry) = self.config.plugins.iter_mut().find(|p| p.id == id)
        {
            // Else a retry would take it for recorded.
            entry.secrets.pop();
        }
        saved
    }

    fn drop_secret_name(&mut self, id: &str, key: &str) {
        if let Some(entry) = self.config.plugins.iter_mut().find(|p| p.id == id) {
            entry.secrets.retain(|name| name != key);
            self.save();
        }
    }

    fn secret_names(&self, id: &str) -> Vec<String> {
        let entry = self.config.plugins.iter().find(|p| p.id == id);
        entry.map(|entry| entry.secrets.clone()).unwrap_or_default()
    }

    /// Stops a plugin, deletes what the keychain holds for it, then calls
    /// `done`. If that fails while it has secrets, it is turned off and Keel
    /// says why.
    pub(super) fn forget_secrets(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        if self.forgetting.contains(id) {
            return;
        }
        let Some(setup) = &self.setup else {
            // Without names there is no secret to be left behind.
            if self.secret_names(id).is_empty() {
                self.stop_plugin(id, cx);
                return done(self, cx);
            }
            let text = t!("plugin_secrets_failed", error = t!("loading_env"));
            return self.plugin_error(id, text.into());
        };
        let secrets = setup.secrets.clone();
        let id = id.to_owned();
        self.forgetting.insert(id.clone());
        // A secret on its way to the keychain is written first, then deleted.
        let pending = self
            .plugins
            .get_mut(&id)
            .and_then(|loaded| loaded.keychain.take());
        self.stop_plugin(&id, cx);
        cx.spawn(async move |this, cx| {
            if let Some(pending) = pending {
                pending.await;
            }
            let Ok(keys) = this.update(cx, |this, _| this.secret_names(&id)) else {
                return;
            };
            let (plugin, names) = (id.clone(), keys.clone());
            let forgotten = cx
                .background_executor()
                .spawn(async move { secrets.forget(&plugin, &names) })
                .await;
            this.update(cx, |this, cx| {
                this.forgetting.remove(&id);
                match forgotten {
                    // Without names there is no secret to be left behind.
                    Err(error) if !keys.is_empty() => {
                        if let Some(entry) = this.config.plugins.iter_mut().find(|p| p.id == id) {
                            entry.enabled = false;
                        }
                        let text = t!("plugin_secrets_failed", error = error);
                        this.plugin_error(&id, text.into());
                        this.save();
                    }
                    _ => done(this, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
