use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

use crate::{NotFound, Store, check_key, lock, memoize};

pub(crate) fn system(dir: &Path) -> Option<Arc<dyn Store>> {
    if dir.as_os_str().is_empty() {
        return None;
    }
    // DPAPI seals alike plaintexts differently: memo is what spares the file
    // a write on every settings save.
    Some(Arc::new(memoize(Vault::new(dir))))
}

/// Keeps each secret sealed by DPAPI for the current Windows user, as
/// "dpapi:<base64>" in a JSON file beside the settings: only that user on
/// this machine can open them.
struct Vault {
    file: PathBuf,
    m: Mutex<Option<BTreeMap<String, String>>>,
}

#[derive(Clone, Copy)]
enum Seal {
    Protect,
    Unprotect,
}

fn dpapi(op: Seal, input: &[u8]) -> Result<Vec<u8>> {
    let blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(input.len())?,
        pbData: if input.is_empty() { std::ptr::null_mut() } else { input.as_ptr().cast_mut() },
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `blob` points at `input`, which outlives the call and is only
    // read; `out` is filled by the API, copied, then freed with LocalFree.
    unsafe {
        match op {
            Seal::Protect => CryptProtectData(&blob, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out),
            Seal::Unprotect => CryptUnprotectData(&blob, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out),
        }?;
        let bytes = if out.pbData.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec()
        };
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(bytes)
    }
}

impl Vault {
    fn new(dir: &Path) -> Self {
        Self { file: dir.join("credentials.json"), m: Mutex::new(None) }
    }

    /// Runs `f` on the file's entries, read once; an unreadable file stays
    /// unloaded so that it is never written over.
    fn with<T>(&self, f: impl FnOnce(&mut BTreeMap<String, String>) -> Result<T>) -> Result<T> {
        let mut guard = lock(&self.m);
        if guard.is_none() {
            *guard = Some(match std::fs::read(&self.file) {
                Ok(data) => serde_json::from_slice::<Option<_>>(&data)?.unwrap_or_default(),
                Err(e) if e.kind() == ErrorKind::NotFound => BTreeMap::new(),
                Err(e) => return Err(e.into()),
            });
        }
        f(guard.get_or_insert_default())
    }

    fn save(&self, m: &BTreeMap<String, String>) -> Result<()> {
        let data = serde_json::to_vec_pretty(m)?;
        let mut tmp = self.file.clone().into_os_string();
        tmp.push(".tmp");
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, &self.file)?;
        Ok(())
    }
}

impl Store for Vault {
    fn get(&self, key: &str) -> Result<String> {
        self.with(|m| {
            let Some(sealed) = m.get(key).and_then(|v| v.strip_prefix("dpapi:")) else {
                return Err(NotFound.into());
            };
            let plain = dpapi(Seal::Unprotect, &STANDARD.decode(sealed)?)?;
            Ok(String::from_utf8_lossy(&plain).into_owned())
        })
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        check_key(key)?;
        self.with(|m| {
            let sealed = dpapi(Seal::Protect, value.as_bytes())?;
            m.insert(key.into(), format!("dpapi:{}", STANDARD.encode(sealed)));
            self.save(m)
        })
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.with(|m| if m.remove(key).is_none() { Ok(()) } else { self.save(m) })
    }

    fn backend_name(&self) -> &'static str {
        "dpapi"
    }

    fn is_os_protected(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::is_not_found;

    #[test]
    fn seals_in_a_file_and_reads_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let v = Vault::new(dir.path());
        assert!(is_not_found(&v.get("k").unwrap_err()));
        v.set("k", "s3cret é \"x\"").unwrap();
        // DPAPI takes no empty blob, as under the Go code.
        assert!(v.set("empty", "").is_err());
        let text = std::fs::read_to_string(&v.file).unwrap();
        assert!(text.contains("\"k\": \"dpapi:") && !text.contains("s3cret"), "{text}");
        let again = Vault::new(dir.path());
        assert_eq!(again.get("k").unwrap(), "s3cret é \"x\"");
        assert!(is_not_found(&again.get("empty").unwrap_err()));
        again.delete("k").unwrap();
        again.delete("k").unwrap();
        assert!(is_not_found(&Vault::new(dir.path()).get("k").unwrap_err()));
    }

    #[test]
    fn a_damaged_file_is_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("credentials.json"), "{broken").unwrap();
        let v = Vault::new(dir.path());
        assert!(v.set("k", "v").is_err());
        assert_eq!(std::fs::read_to_string(&v.file).unwrap(), "{broken");
        assert!(system(Path::new("")).is_none());
    }
}
