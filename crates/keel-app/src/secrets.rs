//! Secrets of plugins in the system keychain. Keel names every entry itself,
//! below a random id it keeps for each plugin, so that a plugin cannot name
//! another one's. This does not protect them from other programs of the user.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

use uuid::Uuid;

/// In bytes of UTF-16: what the Windows credential manager holds.
pub const MAX_SECRET: usize = 2560;
const MAX_KEY: usize = 128;

pub trait Vault: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, String>;
    fn set(&self, account: &str, value: &str) -> Result<(), String>;
    /// One that is missing is no error.
    fn delete(&self, account: &str) -> Result<(), String>;
}

/// The keychain of the system.
pub struct SystemVault;

impl SystemVault {
    fn entry(account: &str) -> Result<keyring_core::Entry, String> {
        #[cfg(any(windows, target_os = "macos"))]
        {
            #[cfg(target_os = "macos")]
            use apple_native_keyring_store::keychain::Store;
            use keyring_core::api::CredentialStoreApi as _;
            #[cfg(windows)]
            use windows_native_keyring_store::Store;

            let store = Store::new().map_err(|error| error.to_string())?;
            store
                .build("keel", account, None)
                .map_err(|error| error.to_string())
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = account;
            Err("this system has no keychain Keel knows".into())
        }
    }
}

impl Vault for SystemVault {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        match Self::entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), String> {
        let entry = Self::entry(account)?;
        entry.set_password(value).map_err(|error| error.to_string())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        match Self::entry(account)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Keeps the secrets of each plugin apart in a [`Vault`].
pub struct Secrets {
    vault: Arc<dyn Vault>,
    /// What waits for the keychain, in the order it was asked for.
    queue: Mutex<VecDeque<Job>>,
    /// Held by whoever works the queue off.
    working: Mutex<()>,
    /// So that two first requests of a plugin make one id.
    lock: Mutex<()>,
}

impl Secrets {
    pub fn new(vault: Arc<dyn Vault>) -> Self {
        Self {
            vault,
            queue: Mutex::default(),
            working: Mutex::default(),
            lock: Mutex::default(),
        }
    }

    /// Lines up `work`; its result comes once [`Self::run_queued`] has run it.
    pub fn queue<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> async_channel::Receiver<T> {
        let (done, result) = async_channel::bounded(1);
        let job: Job = Box::new(move |secrets| {
            // Nobody may be waiting for it any more.
            let _ = done.try_send(work(secrets));
        });
        lock(&self.queue).push_back(job);
        result
    }

    /// Works off the queue unless somebody is at it already, without waiting
    /// for them: the keychain may be asking the user.
    pub fn work_off(&self) {
        // Looked at again after each round, for what came in as one ended.
        while !lock(&self.queue).is_empty() {
            let working = match self.working.try_lock() {
                Ok(working) => working,
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            self.drain(&working);
        }
    }

    /// Works off the queue, also waiting for who is at it: when it returns,
    /// all that was lined up before is done.
    pub fn run_queued(&self) {
        self.drain(&lock(&self.working));
        self.work_off();
    }

    fn drain(&self, _working: &MutexGuard<'_, ()>) {
        loop {
            let next = lock(&self.queue).pop_front();
            let Some(job) = next else { break };
            job(self);
        }
    }

    pub fn get(&self, plugin: &str, key: &str) -> Result<Option<String>, String> {
        check_key(key)?;
        let _guard = self.guard();
        match self.vault.get(&owner(plugin))? {
            Some(id) => self.vault.get(&account(&id, key)),
            None => Ok(None),
        }
    }

    /// Those of `keys` that are stored.
    pub fn get_many(
        &self,
        plugin: &str,
        keys: &[String],
    ) -> Result<BTreeMap<String, String>, String> {
        keys.iter().try_for_each(|key| check_key(key))?;
        let _guard = self.guard();
        let mut found = BTreeMap::new();
        if let Some(id) = self.vault.get(&owner(plugin))? {
            for key in keys {
                if let Some(value) = self.vault.get(&account(&id, key))? {
                    found.insert(key.clone(), value);
                }
            }
        }
        Ok(found)
    }

    pub fn set(&self, plugin: &str, key: &str, value: &str) -> Result<(), String> {
        check(key, value)?;
        let _guard = self.guard();
        let id = match self.vault.get(&owner(plugin))? {
            Some(id) => id,
            None => {
                let id = Uuid::new_v4().to_string();
                self.vault.set(&owner(plugin), &id)?;
                id
            }
        };
        self.vault.set(&account(&id, key), value)
    }

    pub fn delete(&self, plugin: &str, key: &str) -> Result<(), String> {
        check_key(key)?;
        let _guard = self.guard();
        match self.vault.get(&owner(plugin))? {
            Some(id) => self.vault.delete(&account(&id, key)),
            None => Ok(()),
        }
    }

    /// Deletes the secrets `keys` of a plugin and then its id, so that a failure
    /// can be tried again.
    pub fn forget(&self, plugin: &str, keys: &[String]) -> Result<(), String> {
        let _guard = self.guard();
        let Some(id) = self.vault.get(&owner(plugin))? else {
            return Ok(());
        };
        for key in keys {
            self.vault.delete(&account(&id, key))?;
        }
        self.vault.delete(&owner(plugin))
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        lock(&self.lock)
    }
}

type Job = Box<dyn FnOnce(&Secrets) + Send>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn owner(plugin: &str) -> String {
    format!("plugin:{plugin}")
}

/// Windows ignores case in these names, so a capital is written as `~` and its
/// small letter; no key holds a `~`.
fn account(id: &str, key: &str) -> String {
    let mut account = format!("{id}/");
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            account.push('~');
        }
        account.push(c.to_ascii_lowercase());
    }
    account
}

/// Whether a secret may be stored under `key`.
pub fn check(key: &str, value: &str) -> Result<(), String> {
    check_key(key)?;
    if value.encode_utf16().count() * 2 > MAX_SECRET {
        return Err(format!("a secret is at most {MAX_SECRET} bytes"));
    }
    Ok(())
}

fn check_key(key: &str) -> Result<(), String> {
    let fine = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if (1..=MAX_KEY).contains(&key.len()) && key.chars().all(fine) {
        Ok(())
    } else {
        Err(format!(
            "a key is 1 to {MAX_KEY} letters, digits, '-', '_' or '.'"
        ))
    }
}

/// A keychain in memory.
#[cfg(test)]
#[derive(Default)]
pub struct MemoryVault {
    pub entries: Mutex<std::collections::BTreeMap<String, String>>,
    pub refuses_delete: std::sync::atomic::AtomicBool,
}

#[cfg(test)]
impl Vault for MemoryVault {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        Ok(self.entries.lock().unwrap().get(account).cloned())
    }

    fn set(&self, account: &str, value: &str) -> Result<(), String> {
        let mut entries = self.entries.lock().unwrap();
        entries.insert(account.into(), value.into());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        if self
            .refuses_delete
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err("locked".into());
        }
        self.entries.lock().unwrap().remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    fn secrets() -> (Arc<MemoryVault>, Secrets) {
        let vault = Arc::new(MemoryVault::default());
        (vault.clone(), Secrets::new(vault))
    }

    fn accounts(vault: &MemoryVault) -> Vec<String> {
        vault.entries.lock().unwrap().keys().cloned().collect()
    }

    /// Else every request would hold a thread while the keychain asks the user.
    #[test]
    fn a_second_worker_leaves_the_queue_to_the_first() {
        let secrets = Arc::new(Secrets::new(Arc::new(MemoryVault::default())));
        let (started, has_started) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        secrets.queue(move |_| {
            started.send(()).unwrap();
            released.recv().unwrap();
        });
        let worker = std::thread::spawn({
            let secrets = secrets.clone();
            move || secrets.work_off()
        });
        has_started.recv().unwrap();
        let second = secrets.queue(|_| ());
        secrets.work_off();
        assert!(second.is_empty(), "the first worker is still busy");
        release.send(()).unwrap();
        worker.join().unwrap();
        assert_eq!(second.try_recv(), Ok(()));
    }

    #[test]
    fn keeps_plugins_apart_and_forgets_all_of_one() {
        let (vault, secrets) = secrets();
        secrets.set("a", "token", "first").unwrap();
        secrets.set("b", "token", "second").unwrap();
        assert_eq!(secrets.get("a", "token").unwrap().as_deref(), Some("first"));
        assert_eq!(
            secrets.get("b", "token").unwrap().as_deref(),
            Some("second")
        );
        assert_eq!(secrets.get("c", "token").unwrap(), None);
        let id = vault.get("plugin:a").unwrap().unwrap();
        secrets
            .forget("a", &["token".into(), "gone".into()])
            .unwrap();
        assert!(!accounts(&vault).iter().any(|a| a.contains(&id)));
        assert_eq!(accounts(&vault).len(), 2, "only those of b stay");
        secrets.set("a", "other", "x").unwrap();
        assert_ne!(vault.get("plugin:a").unwrap().unwrap(), id);
        assert_eq!(secrets.get("a", "token").unwrap(), None);
    }

    #[test]
    fn refuses_keys_and_values_that_do_not_fit_without_repeating_them() {
        let (vault, secrets) = secrets();
        for key in ["", "a/b", "a\n", &"k".repeat(129)] {
            assert!(secrets.set("a", key, "v").is_err(), "{key:?}");
            assert!(secrets.get("a", key).is_err(), "{key:?}");
        }
        assert!(accounts(&vault).is_empty());
        secrets
            .set("a", &"k".repeat(128), &"v".repeat(1280))
            .unwrap();
        let error = secrets.set("a", "k", &"s".repeat(1281)).unwrap_err();
        assert!(!error.contains("sss"), "{error}");
    }

    #[test]
    fn makes_one_id_for_requests_at_once() {
        let (vault, secrets) = secrets();
        thread::scope(|scope| {
            for i in 0..8 {
                let secrets = &secrets;
                scope.spawn(move || secrets.set("a", &i.to_string(), "v").unwrap());
            }
        });
        assert_eq!(accounts(&vault).len(), 9);
    }

    #[test]
    #[ignore = "writes to the system's keychain"]
    fn the_system_vault_round_trips() {
        let account = format!("keel-test-{}", Uuid::new_v4());
        assert_eq!(SystemVault.get(&account).unwrap(), None);
        SystemVault.set(&account, "säcret").unwrap();
        assert_eq!(
            SystemVault.get(&account).unwrap().as_deref(),
            Some("säcret")
        );
        SystemVault.delete(&account).unwrap();
        SystemVault.delete(&account).unwrap();
        assert_eq!(SystemVault.get(&account).unwrap(), None);
        let secrets = Secrets::new(Arc::new(SystemVault));
        secrets.set(&account, "Token", "upper").unwrap();
        secrets.set(&account, "token", "lower").unwrap();
        let read = secrets.get(&account, "Token");
        secrets
            .forget(&account, &["Token".into(), "token".into()])
            .unwrap();
        assert_eq!(read.unwrap().as_deref(), Some("upper"));
    }

    #[test]
    fn keys_that_differ_only_in_case_stay_apart_everywhere() {
        let (vault, secrets) = secrets();
        secrets.set("p", "Token", "upper").unwrap();
        secrets.set("p", "token", "lower").unwrap();
        // Windows does not tell names of credentials apart by their case.
        let names: Vec<String> = vault.entries.lock().unwrap().keys().cloned().collect();
        let folded: std::collections::BTreeSet<_> =
            names.iter().map(|name| name.to_lowercase()).collect();
        assert_eq!(folded.len(), names.len(), "{names:?}");
        assert_eq!(secrets.get("p", "Token").unwrap().as_deref(), Some("upper"));
    }
}
