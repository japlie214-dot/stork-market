use std::{collections::HashSet, fs, io::Write, path::Path};

use anyhow::{Context, Result, anyhow, bail};
use rb_secret::Store;
use serde::{Deserialize, Serialize};

use crate::{profiles::profile_id, types::*};

/// An account as accounts.json keeps it. With `vault` set its keys are in that
/// credential store, under `vault_key`, and blank here; without it the keys
/// are here, in a file only its owner can read.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredConfig {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Default")]
    default: bool,
    #[serde(rename = "Exchange")]
    exchange: Exchange,
    #[serde(rename = "Market")]
    market: Market,
    #[serde(rename = "AccountMode")]
    account_mode: String,
    #[serde(rename = "APIKey", skip_serializing_if = "String::is_empty")]
    api_key: String,
    #[serde(rename = "Secret", skip_serializing_if = "String::is_empty")]
    secret: String,
    #[serde(rename = "Passphrase", skip_serializing_if = "String::is_empty")]
    passphrase: String,
    #[serde(rename = "Vault", skip_serializing_if = "String::is_empty")]
    vault: String,
    #[serde(rename = "Demo")]
    demo: bool,
    #[serde(rename = "Gateway", skip_serializing_if = "String::is_empty")]
    gateway: String,
    #[serde(rename = "AccountID", skip_serializing_if = "String::is_empty")]
    account_id: String,
}

impl StoredConfig {
    fn config(&self) -> Config {
        Config {
            id: self.id.clone(),
            name: self.name.clone(),
            default: self.default,
            exchange: self.exchange,
            market: self.market,
            account_mode: self.account_mode.clone(),
            api_key: self.api_key.clone(),
            secret: self.secret.clone(),
            passphrase: self.passphrase.clone(),
            demo: self.demo,
            gateway: self.gateway.clone(),
            account_id: self.account_id.clone(),
        }
    }
}

/// An account's keys as one credential store entry holds them.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Credentials {
    #[serde(rename = "APIKey", skip_serializing_if = "String::is_empty")]
    api_key: String,
    #[serde(rename = "Secret", skip_serializing_if = "String::is_empty")]
    secret: String,
    #[serde(rename = "Passphrase", skip_serializing_if = "String::is_empty")]
    passphrase: String,
}

fn vault_key(c: &Config) -> String {
    format!("trading:{}", profile_id(c))
}

fn read_records(path: &Path) -> Result<Vec<StoredConfig>> {
    let info = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other.map_err(|_| anyhow!("Cannot read exchange credentials"))?,
    };
    if !info.is_file() {
        bail!("Exchange credentials must be a regular file");
    }
    let b = fs::read(path).map_err(|_| anyhow!("Cannot read exchange credentials"))?;
    if b.len() > 1024 * 1024 {
        bail!("Exchange credentials file is too large");
    }
    // The parser's own message could quote a key, so it is dropped.
    let records: Option<Vec<StoredConfig>> =
        serde_json::from_slice(&b).map_err(|_| anyhow!("Invalid exchange credentials file"))?;
    Ok(records.unwrap_or_default())
}

/// The accounts, their keys from `vault` where the file says they are there.
/// Keys a file from an older version holds in the clear move into `vault`, and
/// out of the file, as they are read.
pub fn load_configs(path: &Path, vault: Option<&dyn Store>) -> Result<Vec<Config>> {
    let mut out = Vec::new();
    let mut inline = false;
    for r in read_records(path)? {
        let mut cfg = r.config();
        if !r.vault.is_empty() {
            let Some(vault) = vault else {
                bail!("Exchange credentials are in a system credential store this machine cannot open");
            };
            let c: Option<Credentials> =
                vault.get(&vault_key(&cfg)).ok().and_then(|raw| serde_json::from_str(&raw).ok());
            let c = c.context("Cannot read exchange credentials from the system credential store")?;
            (cfg.api_key, cfg.secret, cfg.passphrase) = (c.api_key, c.secret, c.passphrase);
        } else if !r.api_key.is_empty() || !r.secret.is_empty() || !r.passphrase.is_empty() {
            inline = true;
        }
        cfg.validate()?;
        out.push(cfg);
    }
    validate_profiles(&out)?;
    if inline && vault.is_some() {
        let _ = save_configs(path, &out, vault); // the migration; the file read stays usable if it fails
    }
    Ok(out)
}

fn validate_profiles(configs: &[Config]) -> Result<()> {
    let mut seen = HashSet::new();
    let mut defaults = 0;
    for c in configs {
        if !seen.insert(profile_id(c)) {
            bail!("Duplicate exchange account");
        }
        defaults += usize::from(c.default);
        if c.id.len() > 128 || c.name.len() > 120 {
            bail!("Exchange account name or ID is too long");
        }
    }
    if defaults > 1 {
        bail!("Only one default exchange account is allowed");
    }
    Ok(())
}

/// Atomically replaces a private credential file. Use a dedicated directory
/// outside settings sync. With a vault the keys go there and the file keeps
/// only where; an account no longer saved, or no longer kept in the vault, has
/// its keys deleted from it. A key the vault refuses stays in the file, which
/// only its owner can read.
pub fn save_configs(path: &Path, configs: &[Config], vault: Option<&dyn Store>) -> Result<()> {
    validate_profiles(configs)?;
    let previous = read_records(path).unwrap_or_default();
    // Nothing goes into the vault until every account is known to be valid.
    for c in configs {
        c.validate()?;
    }
    let mut records = Vec::new();
    let mut vaulted = HashSet::new();
    for c in configs {
        let mut r = StoredConfig {
            id: c.id.clone(),
            name: c.name.clone(),
            default: c.default,
            exchange: c.exchange,
            market: c.market,
            account_mode: c.account_mode.clone(),
            api_key: c.api_key.clone(),
            secret: c.secret.clone(),
            passphrase: c.passphrase.clone(),
            vault: String::new(),
            demo: c.demo,
            gateway: c.gateway.clone(),
            account_id: c.account_id.clone(),
        };
        if let Some(vault) = vault
            && !(c.api_key.is_empty() && c.secret.is_empty() && c.passphrase.is_empty())
        {
            let raw = serde_json::to_string(&Credentials {
                api_key: c.api_key.clone(),
                secret: c.secret.clone(),
                passphrase: c.passphrase.clone(),
            })?;
            if vault.set(&vault_key(c), &raw).is_ok() {
                (r.api_key, r.secret, r.passphrase) = Default::default();
                r.vault = vault.backend_name().to_string();
                vaulted.insert(vault_key(c));
            }
        }
        records.push(r);
    }
    write_private(path, serde_json::to_string_pretty(&records)?.as_bytes())?;
    if let Some(vault) = vault {
        for r in previous {
            let key = vault_key(&r.config());
            if !r.vault.is_empty() && !vaulted.contains(&key) {
                let _ = vault.delete(&key);
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn owner_only(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

// Windows has no mode bits: the files take the user profile's ACL.
#[cfg(not(unix))]
fn owner_only(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

/// Replaces `path` with `b`, readable by its owner only, in a directory only
/// its owner can open.
fn write_private(path: &Path, b: &[u8]) -> Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|_| anyhow!("Cannot create exchange credentials directory"))?;
    if !fs::symlink_metadata(dir).is_ok_and(|i| i.is_dir()) {
        bail!("Exchange credentials directory must be a real directory");
    }
    owner_only(dir, 0o700)?;
    if fs::symlink_metadata(path).is_ok_and(|i| !i.is_file()) {
        bail!("Exchange credentials must be a regular file");
    }
    // Removed on drop unless it is renamed into place.
    let mut tmp = tempfile::Builder::new().prefix(".accounts-").tempfile_in(dir)?;
    owner_only(tmp.path(), 0o600)
        .and_then(|()| tmp.write_all(b))
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|_| anyhow!("Cannot save exchange credentials"))?;
    tmp.persist(path).map_err(|_| anyhow!("Cannot replace exchange credentials"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, key: &str) -> Config {
        Config {
            id: id.into(),
            exchange: Exchange::Binance,
            market: Market::Spot,
            api_key: format!("{key}-key"),
            secret: format!("{key}-secret"),
            ..Default::default()
        }
    }

    #[test]
    fn credential_store_and_snapshot_isolation() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("trading").join("accounts.json");
        assert!(load_configs(&file, None).unwrap().is_empty());
        let bitget = |key: &str, mode: &str| Config {
            exchange: Exchange::Bitget,
            market: Market::Spot,
            api_key: format!("{key}-key"),
            secret: format!("{key}-secret"),
            passphrase: format!("{key}-pass"),
            account_mode: mode.into(),
            ..Default::default()
        };
        let mut cs = [bitget("my", "classic"), bitget("uta", "unified")];
        save_configs(&file, &cs, None).unwrap();
        assert_eq!(load_configs(&file, None).unwrap(), cs);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&file), 0o600);
            assert_eq!(mode(file.parent().unwrap()), 0o700);
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(load_configs(&link, None).is_err(), "symlink credentials accepted");
        }
        let snapshot = serde_json::to_string(&cs).unwrap();
        assert!(!snapshot.contains("my-"), "snapshot exposes credentials");
        cs[1] = cs[0].clone();
        cs[1].account_mode.clear();
        assert!(save_configs(&file, &cs, None).is_err(), "classic and empty mode duplicate accepted");
    }

    #[test]
    fn legacy_account_keys_move_into_vault() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("trading").join("accounts.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let legacy = r#"[{"ID":"account-1","Name":"Main","Exchange":"okx","Market":"spot","APIKey":"legacy-key","Secret":"legacy-secret","Passphrase":"legacy-pass","Demo":true}]"#;
        fs::write(&file, legacy).unwrap();
        let vault = rb_secret::Memory::new();
        let got = load_configs(&file, Some(&vault)).unwrap();
        assert_eq!(
            (got[0].api_key.as_str(), got[0].secret.as_str(), got[0].passphrase.as_str()),
            ("legacy-key", "legacy-secret", "legacy-pass")
        );
        let data = fs::read_to_string(&file).unwrap();
        assert!(!data.contains("legacy-"), "accounts.json still holds a key:\n{data}");
        assert!(data.contains(r#""Vault": "memory""#), "{data}");
        assert_eq!(load_configs(&file, Some(&vault)).unwrap()[0].secret, "legacy-secret");
        // A file whose keys are in a vault this machine cannot open is an
        // error, not accounts without keys a save would then drop.
        assert!(load_configs(&file, None).is_err(), "loaded vaulted accounts with no vault");
    }

    #[test]
    fn deleted_account_keys_leave_vault() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("trading").join("accounts.json");
        let vault = rb_secret::Memory::new();
        let (a, b) = (account("account-a", "a"), account("account-b", "b"));
        save_configs(&file, &[a, b.clone()], Some(&vault)).unwrap();
        assert_eq!(vault.keys().len(), 2);
        save_configs(&file, &[b], Some(&vault)).unwrap();
        assert_eq!(vault.keys(), ["trading:account-b"]);
        let got = load_configs(&file, Some(&vault)).unwrap();
        assert!(got.len() == 1 && got[0].api_key == "b-key");
    }
}
