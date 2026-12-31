//! Secrets of plugins in the system keychain. Keel names every entry itself,
//! below a random id it keeps for each plugin, so that a plugin cannot name
//! another one's. This does not protect them from other programs of the user.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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
    /// So that two first requests of a plugin make one id.
    lock: Mutex<()>,
}

impl Secrets {
    pub fn new(vault: Arc<dyn Vault>) -> Self {
        let lock = Mutex::default();
        Self { vault, lock }
    }

    pub fn get(&self, plugin: &str, key: &str) -> Result<Option<String>, String> {
        check_key(key)?;
        let _guard = self.guard();
        match self.vault.get(&owner(plugin))? {
            Some(id) => self.vault.get(&account(&id, key)),
            None => Ok(None),
        }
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
        self.lock.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn owner(plugin: &str) -> String {
    format!("plugin:{plugin}")
}

fn account(id: &str, key: &str) -> String {
    format!("{id}/{key}")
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
    }
}
