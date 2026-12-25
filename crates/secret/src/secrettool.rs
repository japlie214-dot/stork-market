//! The Secret Service (GNOME Keyring, KWallet) through secret-tool(1), which
//! reads the secret to store from stdin.

use std::sync::Arc;

use anyhow::{Result, anyhow};

use crate::exec::{Ran, decode, encode, run};
use crate::{NotFound, SERVICE, Store, check_key, memoize};

/// exec.LookPath: the first executable file of that name on PATH.
fn look_path(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| executable(p))
        .and_then(|p| p.into_os_string().into_string().ok())
}

fn executable(p: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

pub(crate) fn system() -> Option<Arc<dyn Store>> {
    let path = look_path("secret-tool")?;
    // A lookup that finds nothing exits 1 quietly; one with no Secret Service
    // to ask (a headless box) says why on stderr.
    let probe = run(&path, "", &["lookup", "service", SERVICE, "key", "probe"]).ok()?;
    let quiet_miss = probe.code == 1 && probe.failed.as_deref() == Some("");
    if probe.code != 0 && !quiet_miss {
        return None;
    }
    Some(Arc::new(memoize(SecretTool { path })))
}

struct SecretTool {
    path: String,
}

impl SecretTool {
    fn run(&self, stdin: &str, args: &[&str]) -> Result<Ran> {
        run(&self.path, stdin, args).map_err(|e| anyhow!("secret-tool: {e}"))
    }
}

impl Store for SecretTool {
    fn get(&self, key: &str) -> Result<String> {
        check_key(key)?;
        let ran = self.run("", &["lookup", "service", SERVICE, "key", key])?;
        if ran.code == 1 && ran.stdout.is_empty() {
            return Err(NotFound.into());
        }
        match ran.failed {
            Some(why) => Err(anyhow!("secret-tool: {why}")),
            None => decode(&ran.stdout),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        check_key(key)?;
        let label = format!("--label={SERVICE} {key}");
        let ran = self.run(&encode(value), &["store", &label, "service", SERVICE, "key", key])?;
        match ran.failed {
            Some(why) => Err(anyhow!("secret-tool: {why}")),
            None => Ok(()),
        }
    }

    fn delete(&self, key: &str) -> Result<()> {
        check_key(key)?;
        let ran = self.run("", &["clear", "service", SERVICE, "key", key])?;
        // clear exits 1 when nothing matched: deleted already.
        match ran.failed {
            Some(why) if ran.code != 1 => Err(anyhow!("secret-tool: {why}")),
            _ => Ok(()),
        }
    }

    fn backend_name(&self) -> &'static str {
        "secret-service"
    }

    fn is_os_protected(&self) -> bool {
        true
    }
}
