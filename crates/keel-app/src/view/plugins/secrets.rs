//! Answers what plugins ask of the keychain, one request after another, and
//! keeps the names of their secrets so that they can be deleted with them.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::*;
use keel_plugin_protocol::{Secret, SecretOp, ToPlugin};
use rust_i18n::t;

use crate::secrets::{Secrets, check};
use crate::view::Keel;

/// How many secrets one plugin may keep.
const MAX_SECRETS: usize = 100;
/// How many of its requests may wait for the keychain.
const PENDING: usize = 64;

/// What a plugin asked of the keychain.
pub(super) struct Asked {
    pub request: u64,
    pub op: SecretOp,
    pub key: String,
    pub keys: Vec<String>,
    pub value: Option<Secret>,
}

/// What a request has read.
#[derive(Default)]
struct Found {
    value: Option<String>,
    values: BTreeMap<String, String>,
}

type Answer = Result<Found, String>;

fn work_off(secrets: Arc<Secrets>, cx: &mut Context<Keel>) {
    let working = cx.background_executor().spawn(async move {
        secrets.work_off();
    });
    working.detach();
}

impl Keel {
    pub(super) fn plugin_secret(&mut self, id: &str, asked: Asked, cx: &mut Context<Self>) {
        let Asked {
            request,
            op,
            key,
            keys,
            value,
        } = asked;
        let value = value.map(|value| value.0).unwrap_or_default();
        let (Some(setup), Some(loaded)) = (&self.setup, self.host.loaded.get(id)) else {
            return;
        };
        let secrets = setup.secrets.clone();
        let readable = match op {
            SecretOp::GetMany if keys.len() > MAX_SECRETS => {
                Err(format!("at most {MAX_SECRETS} keys at once"))
            }
            SecretOp::GetMany => keys.iter().try_for_each(|key| check(key, "")),
            _ => check(&key, &value),
        };
        let waiting =
            (loaded.asking >= PENDING).then(|| "too many requests are waiting".to_owned());
        if let Some(error) = readable.err().or(waiting) {
            return self.answer_secret(id, request, Err(error), cx);
        }
        // Named before it is written, so that none is left without a name.
        if op == SecretOp::Set
            && let Err(error) = self.record_secret(id, &key)
        {
            return self.answer_secret(id, request, Err(error), cx);
        }
        let plugin = id.to_owned();
        if op == SecretOp::Set {
            self.host.writing.push((plugin.clone(), key.clone()));
        }
        let Some(loaded) = self.host.loaded.get_mut(id) else {
            return;
        };
        loaded.asking += 1;
        let run = loaded.run.clone();
        let (of, named) = (plugin.clone(), key.clone());
        let done = secrets.queue(move |secrets| {
            let none = |()| Found::default();
            match op {
                SecretOp::Get => secrets.get(&of, &named).map(|value| Found {
                    value,
                    ..Found::default()
                }),
                SecretOp::GetMany => secrets.get_many(&of, &keys).map(|values| Found {
                    values,
                    ..Found::default()
                }),
                SecretOp::Set => secrets.set(&of, &named, &value).map(none),
                SecretOp::Delete => secrets.delete(&of, &named).map(none),
            }
        });
        work_off(secrets, cx);
        // Kept by Keel, not by the run: what a plugin asked for is finished
        // also when it is stopped, and answers come in the order asked.
        let before = self.host.answering.remove(&plugin);
        let answering = cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let Ok(result) = done.recv().await else {
                return;
            };
            this.update(cx, |this, cx| {
                if op == SecretOp::Set {
                    let written = this
                        .host
                        .writing
                        .iter()
                        .position(|(p, k)| *p == plugin && *k == key);
                    if let Some(at) = written {
                        this.host.writing.swap_remove(at);
                    }
                }
                if op == SecretOp::Delete && result.is_ok() {
                    this.drop_secret_name(&plugin, &key);
                }
                // A later run counts its requests from the start: not for it.
                let asked = this.host.loaded.get_mut(&plugin);
                if let Some(loaded) = asked.filter(|loaded| Rc::ptr_eq(&loaded.run, &run)) {
                    loaded.asking -= 1;
                    this.answer_secret(&plugin, request, result, cx);
                }
            })
            .ok();
        });
        self.host.answering.insert(id.to_owned(), answering);
    }

    fn answer_secret(&mut self, id: &str, request: u64, result: Answer, cx: &mut Context<Self>) {
        let (found, error) = match result {
            Ok(found) => (found, None),
            Err(error) => (Found::default(), Some(error)),
        };
        let values = found.values.into_iter();
        let message = ToPlugin::SecretResult {
            request,
            value: found.value.map(Secret),
            values: values.map(|(key, value)| (key, Secret(value))).collect(),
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
        // A write of it is still on its way and needs the name.
        if self.host.writing.iter().any(|(p, k)| p == id && k == key) {
            return;
        }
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
        if self.host.forgetting.contains(id) {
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
        self.host.forgetting.insert(id.clone());
        self.stop_plugin(&id, cx);
        // After what is queued, whose names are all recorded already.
        let keys = self.secret_names(&id);
        let (plugin, names) = (id.clone(), keys.clone());
        let forgetting = secrets.queue(move |secrets| secrets.forget(&plugin, &names));
        work_off(secrets, cx);
        cx.spawn(async move |this, cx| {
            let Ok(forgotten) = forgetting.recv().await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.host.forgetting.remove(&id);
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
