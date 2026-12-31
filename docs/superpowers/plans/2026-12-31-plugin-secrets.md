# Plugin Secrets Implementation Plan (phase 4 of 4)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A plugin can keep secrets in the system keychain, apart from other plugins.

**Architecture:** `keel-app/src/secrets.rs` owns a UUID per plugin and prefixes every entry with it, behind a `Vault` trait. A plugin asks by key with a request number and gets one answer. It never sees the UUID.

**Tech Stack:** `keyring-core` 1.1, `windows-native-keyring-store` 1.1, `apple-native-keyring-store` 1.0 (feature `keychain`), `uuid` 1 (feature `v4`). Run `cargo info` for each before adding.

**Spec:** `docs/superpowers/specs/2026-12-31-plugin-protocol-0.2-design.md`. Needs phase 2.

## Global Constraints

- Every secret is stored under the plugin's UUID and the key; Keel picks the UUID from its own plugin entry, never from the message.
- A value is at most 2,560 bytes in UTF-16 (checked on all systems).
- Values never appear in logs, errors or `Debug` output. Keychain calls run off the UI thread.
- Removing a plugin deletes its secrets and UUID; if that fails it stays listed and Keel says why.
- Same git URL and package name keeps the UUID; a replacement matched only by file name gets a new one and the old secrets are deleted.
- UI strings in `app.yml` with `en` and `de`. Commits `<type>(<target>): <text>`; never stage `Cargo.lock`.

## Review Focus

- A locked or denied keychain: the plugin gets an error, Keel stays usable.
- Two requests at once on a plugin with no UUID yet: one UUID, both succeed.
- A key containing `/` or control characters: cannot reach another entry; refused.
- A secret already gone when removing: not an error.
- Keel quitting with a request open: no hang.

---

### Task 1: The store

**Files:** Create `crates/keel-app/src/secrets.rs`; modify `crates/keel-app/src/main.rs`, `Cargo.toml`

**Interfaces — Produces:**
```rust
pub trait Vault: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, String>;
    fn set(&self, account: &str, value: &str) -> Result<(), String>;
    fn delete(&self, account: &str) -> Result<(), String>;   // missing is Ok
}
pub struct SystemVault;                    // service "keel"
pub struct Secrets { vault: Arc<dyn Vault>, lock: Mutex<()> }
impl Secrets {
    pub fn get(&self, plugin: &str, key: &str) -> Result<Option<String>, String>;
    pub fn set(&self, plugin: &str, key: &str, value: &str) -> Result<(), String>;
    pub fn delete(&self, plugin: &str, key: &str) -> Result<(), String>;
    pub fn forget(&self, plugin: &str, keys: &[String]) -> Result<(), String>; // UUID too, last
}
// accounts: "plugin:{id}" holds the UUID; "{uuid}/{key}" a secret
pub const MAX_SECRET: usize = 2560;
```
A key is 1 to 128 characters of ASCII letters, digits, `-`, `_` and `.`.

- [ ] **Step 1: Failing tests** with an in-memory `Vault`: two plugins with the same key read their own value; `forget` then `set` gives a new UUID and `get` of the old key is `None`; `key` `""`, `"a/b"`, 129 characters are errors; a value of 1,280 ASCII characters is stored, 1,281 refused and the error does not contain the value; eight threads setting at once make one UUID.
- [ ] **Step 2:** `cargo test -p keel-app secrets` — FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5:** `#[ignore] the_system_vault_round_trips` against the real keychain with a throwaway account that it deletes; run it once on Windows.
- [ ] **Step 6:** Commit `feat(keel): a place for secrets in the system keychain`.

### Task 2: Messages and SDK

**Files:** Modify protocol `lib.rs`, SDK `lib.rs` and `runtime.rs`

**Interfaces — Produces:**
```rust
/// Serialized as its string; `Debug` shows `Secret(…)`.
pub struct Secret(pub String);
pub enum SecretOp { Get, Set, Delete }
// FromPlugin::Secret { request: u64, op: SecretOp, key: String, value: Option<Secret> }
// ToPlugin::SecretResult { request: u64, value: Option<Secret>, error: Option<String> }
impl<M> Context<M> {
    pub fn secret_get(&mut self, key: impl Into<String>, done: impl FnOnce(Result<Option<String>, String>) -> M + 'static);
    pub fn secret_set(&mut self, key: impl Into<String>, value: impl Into<String>, done: impl FnOnce(Result<(), String>) -> M + 'static);
    pub fn secret_delete(&mut self, key: impl Into<String>, done: impl FnOnce(Result<(), String>) -> M + 'static);
}
```

- [ ] **Step 1: Failing tests:** `format!("{:?}", message)` of both messages does not contain the value; the SDK calls each `done` once with the matching answer, out of order too; an unknown `request` is ignored.
- [ ] **Step 2:** FAIL. **Step 3:** The runtime keeps `BTreeMap<u64, Box<dyn FnOnce(..)>>`. **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(sdk): ask Keel to keep secrets`.

### Task 3: Keel answers, and cleans up

**Files:** Modify `crates/keel-app/src/config.rs`, `view.rs` (`Setup`), `view/plugins.rs`, `view/plugins/tests.rs`, `locales/app.yml`

**Interfaces — Consumes:** `Secrets`. **Produces:** `Setup { secrets: Arc<Secrets> }`; `PluginEntry { secrets: Vec<String> }` (`#[serde(default, skip_serializing_if = "Vec::is_empty")]`, key names only).

- [ ] **Step 1: Failing tests** with the in-memory vault: `set` then `get` through messages answers with the value and records the key in the config before writing it; `delete` removes the name; `remove_plugin` empties the vault; with a vault whose `delete` fails the plugin stays listed with an error; `add_built_plugin` with the same URL and name keeps the secret, a match by file name only (old program gone) deletes it.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3:** Run vault calls with `cx.background_executor().spawn` and send the result from the UI thread. `Config::replaced_by` returns whether the match was by source, so the caller knows. Remove waits for `forget` before dropping the entry. String `plugin_secrets_failed` "Its secrets could not be deleted: %{error}" / "Seine Geheimnisse konnten nicht gelöscht werden: %{error}".
- [ ] **Step 4:** `cargo test`, `cargo clippy --all-targets` — PASS.
- [ ] **Step 5:** Commit `feat(keel): plugins can keep secrets`.

### Task 4: Rules and docs

**Files:** Modify `CLAUDE.md`, `docs/PLUGINS.md` (sections 3, 7), `README.md`, the skill's `SKILL.md`, the doc comment of `Context::save`

- [ ] **Step 1:** Replace "Keel stores no credentials" with: "Keel stores credentials only for plugins and only in the system keychain, apart for each plugin. An SSH passphrase is passed through, never stored or logged." Say in the docs what this does not protect against: other programs of the same user.
- [ ] **Step 2:** Commit `docs(keel): plugins keep secrets through Keel`.
