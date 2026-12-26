//! Keeps credentials out of OpenBar's JSON files: in the macOS Keychain,
//! sealed with Windows DPAPI, or in Linux's Secret Service. Every backend is
//! the Windows API or an OS tool fed through stdin, so no secret ever appears
//! in a process's arguments.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::{Result, bail};

#[cfg(windows)]
mod dpapi;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
mod exec;
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod keychain;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod secrettool;

/// [`Store::get`]'s error for a key the store does not hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotFound;

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("credential not found")
    }
}

impl std::error::Error for NotFound {}

/// Whether `err` says the store does not hold the key.
pub fn is_not_found(err: &anyhow::Error) -> bool {
    err.downcast_ref::<NotFound>().is_some()
}

/// Holds secrets by key. No store (`None`) means no protected store is
/// available: callers then keep the secret in their own 0600 file.
pub trait Store: Send + Sync {
    fn get(&self, key: &str) -> Result<String>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
    /// The store's kind as the files record it: "keychain", "dpapi",
    /// "secret-service" or "memory".
    fn backend_name(&self) -> &'static str;
    /// Whether the operating system guards the secrets.
    fn is_os_protected(&self) -> bool;
}

/// The service every OS store files the secrets under. Not OpenBar's name: its
/// keys are the same, and one program would overwrite and delete the other's.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
const SERVICE: &str = "RustBar";

fn check_key(key: &str) -> Result<()> {
    let ok = (1..=200).contains(&key.len())
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b":._-".contains(&b));
    if !ok {
        bail!("invalid credential key");
    }
    Ok(())
}

/// The operating system's store, its DPAPI file kept in `dir` on Windows;
/// `None` when none works on this machine.
pub fn system(dir: &Path) -> Option<Arc<dyn Store>> {
    #[cfg(windows)]
    {
        dpapi::system(dir)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = dir;
        keychain::system()
    }
    #[cfg(target_os = "linux")]
    {
        let _ = dir;
        secrettool::system()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = dir;
        None
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Spares a store that runs a process per call the calls whose answer it
/// already knows: settings are saved on every change, the password rarely.
struct Memo<S> {
    inner: S,
    /// A `None` value is a key known to be absent.
    known: Mutex<HashMap<String, Option<String>>>,
}

fn memoize<S: Store>(inner: S) -> Memo<S> {
    Memo { inner, known: Mutex::default() }
}

impl<S: Store> Store for Memo<S> {
    fn get(&self, key: &str) -> Result<String> {
        let mut known = lock(&self.known);
        if let Some(v) = known.get(key) {
            return v.clone().ok_or_else(|| NotFound.into());
        }
        let got = self.inner.get(key);
        match &got {
            Ok(v) => {
                known.insert(key.into(), Some(v.clone()));
            }
            Err(e) if is_not_found(e) => {
                known.insert(key.into(), None);
            }
            Err(_) => {}
        }
        got
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let mut known = lock(&self.known);
        if known.get(key).and_then(Option::as_deref) == Some(value) {
            return Ok(());
        }
        if let Err(e) = self.inner.set(key, value) {
            known.remove(key);
            return Err(e);
        }
        known.insert(key.into(), Some(value.into()));
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        let mut known = lock(&self.known);
        if matches!(known.get(key), Some(None)) {
            return Ok(());
        }
        match self.inner.delete(key) {
            Err(e) if !is_not_found(&e) => {
                known.remove(key);
                Err(e)
            }
            _ => {
                known.insert(key.into(), None);
                Ok(())
            }
        }
    }

    fn backend_name(&self) -> &'static str {
        self.inner.backend_name()
    }

    fn is_os_protected(&self) -> bool {
        self.inner.is_os_protected()
    }
}

/// A [`Store`] in memory standing in for the OS one in tests.
#[derive(Default)]
pub struct Memory {
    m: Mutex<BTreeMap<String, String>>,
}

impl Memory {
    pub fn new() -> Self {
        Self::default()
    }

    /// The keys held, for tests to see what is left.
    pub fn keys(&self) -> Vec<String> {
        lock(&self.m).keys().cloned().collect()
    }
}

impl Store for Memory {
    fn get(&self, key: &str) -> Result<String> {
        lock(&self.m).get(key).cloned().ok_or_else(|| NotFound.into())
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        check_key(key)?;
        lock(&self.m).insert(key.into(), value.into());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        lock(&self.m).remove(key);
        Ok(())
    }

    fn backend_name(&self) -> &'static str {
        "memory"
    }

    fn is_os_protected(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn openbars_secrets_are_filed_under_another_name() {
        assert_ne!(SERVICE, "OpenBar");
    }

    #[derive(Default)]
    struct Counted {
        inner: Memory,
        calls: AtomicUsize,
        fail: AtomicBool,
    }

    impl Counted {
        fn call(&self) -> Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                bail!("locked");
            }
            Ok(())
        }
    }

    impl Store for Counted {
        fn get(&self, key: &str) -> Result<String> {
            self.call()?;
            self.inner.get(key)
        }
        fn set(&self, key: &str, value: &str) -> Result<()> {
            self.call()?;
            self.inner.set(key, value)
        }
        fn delete(&self, key: &str) -> Result<()> {
            self.call()?;
            self.inner.delete(key)
        }
        fn backend_name(&self) -> &'static str {
            "counted"
        }
        fn is_os_protected(&self) -> bool {
            false
        }
    }

    #[test]
    fn memo_asks_only_what_it_does_not_know() {
        let m = memoize(Counted::default());
        let calls = || m.inner.calls.load(Ordering::SeqCst);
        assert!(is_not_found(&m.get("a").unwrap_err()));
        assert!(is_not_found(&m.get("a").unwrap_err()));
        m.delete("a").unwrap();
        assert_eq!(calls(), 1);
        m.set("a", "1").unwrap();
        m.set("a", "1").unwrap();
        assert_eq!(m.get("a").unwrap(), "1");
        assert_eq!(calls(), 2);
        // A failed write forgets what was known.
        m.inner.fail.store(true, Ordering::SeqCst);
        assert!(m.set("a", "2").is_err());
        assert!(m.get("a").is_err_and(|e| !is_not_found(&e)));
        assert!(m.delete("a").is_err());
        m.inner.fail.store(false, Ordering::SeqCst);
        assert_eq!(m.get("a").unwrap(), "1");
        m.delete("a").unwrap();
        assert!(is_not_found(&m.get("a").unwrap_err()));
        assert_eq!(calls(), 7);
    }

    #[test]
    fn memory_checks_keys() {
        let m = Memory::new();
        for bad in ["", "a b", "a\n", "é", &"a".repeat(201)] {
            assert!(m.set(bad, "v").is_err(), "{bad:?}");
        }
        m.set(&"a".repeat(200), "v").unwrap();
        m.set("trade:binance.1_x-y", "v").unwrap();
        assert_eq!(m.keys().len(), 2);
    }
}
