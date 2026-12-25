//! The login Keychain, driven by security(1) in its interactive mode: the
//! command, with the secret, goes in on stdin.

use std::sync::Arc;

use anyhow::{Result, anyhow};

use crate::exec::{decode, encode, run};
use crate::{NotFound, SERVICE, Store, check_key, memoize};

const SECURITY_TOOL: &str = "/usr/bin/security";

/// security's exit status for errSecItemNotFound.
const ITEM_NOT_FOUND: i32 = 44;

pub(crate) fn system() -> Option<Arc<dyn Store>> {
    std::fs::metadata(SECURITY_TOOL).ok()?;
    Some(Arc::new(memoize(Keychain)))
}

struct Keychain;

fn run_command(command: &str) -> Result<String> {
    let ran = run(SECURITY_TOOL, &format!("{command}\n"), &["-i"]).map_err(|e| anyhow!("keychain: {e}"))?;
    if ran.code == ITEM_NOT_FOUND {
        return Err(NotFound.into());
    }
    match ran.failed {
        Some(why) => Err(anyhow!("keychain: {why}")),
        None => Ok(ran.stdout),
    }
}

impl Store for Keychain {
    fn get(&self, key: &str) -> Result<String> {
        check_key(key)?;
        decode(&run_command(&format!("find-generic-password -s {SERVICE} -a {key} -w"))?)
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        check_key(key)?;
        run_command(&format!(
            "add-generic-password -U -s {SERVICE} -a {key} -l {SERVICE} -w {}",
            encode(value)
        ))?;
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        check_key(key)?;
        run_command(&format!("delete-generic-password -s {SERVICE} -a {key}"))?;
        Ok(())
    }

    fn backend_name(&self) -> &'static str {
        "keychain"
    }

    fn is_os_protected(&self) -> bool {
        true
    }
}
