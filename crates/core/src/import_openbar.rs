//! Copying OpenBar's settings on the first run (not its API keys); RustBar
//! never writes to OpenBar's folder (`folders::openbar_config_dir`). Owner:
//! settings.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// What never comes over: keys, passwords and tokens, what trades or posts on
/// its own, and the sync folder, which RustBar would otherwise write into.
const LEFT_BEHIND: [&str; 10] =
    ["TqPass", "TqPassIn", "Oanda", "LocalAPI", "LocalAPIKey", "AIScripts", "SyncDir", "SyncAt", "AutoTrade", "TradeNotify"];

/// OpenBar's settings at `dir`, when a first run can offer them: `own`, the
/// file RustBar keeps its in, is not there yet.
pub fn offer(own: &Path, dir: Option<PathBuf>) -> Option<PathBuf> {
    let dir = dir?;
    (!own.as_os_str().is_empty() && !own.exists() && dir.join("settings.json").is_file()).then_some(dir)
}

/// OpenBar's settings file without what stays behind.
pub fn sanitize(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut v: Value = serde_json::from_slice(data)?;
    let Some(map) = v.as_object_mut() else { anyhow::bail!("settings.json is not an object") };
    for key in LEFT_BEHIND {
        map.remove(key);
    }
    if let Some(twelve) = map.get_mut("TwelveData").and_then(Value::as_object_mut) {
        twelve.remove("Key");
    }
    Ok(serde_json::to_vec_pretty(&v)?)
}

/// Writes OpenBar's settings, sanitized, as `own`, and copies its Pine
/// scripts beside them. Nothing in `dir` is touched.
pub fn copy(dir: &Path, own: &Path) -> anyhow::Result<()> {
    let data = sanitize(&std::fs::read(dir.join("settings.json"))?)?;
    let home = own.parent().ok_or_else(|| anyhow::anyhow!("no settings folder"))?;
    std::fs::create_dir_all(home)?;
    if let Ok(scripts) = std::fs::read_dir(dir.join("indicators")) {
        let to = home.join("indicators");
        std::fs::create_dir_all(&to)?;
        for e in scripts.flatten() {
            let path = e.path();
            if path.is_file() && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("pine")) && !to.join(e.file_name()).exists() {
                std::fs::copy(&path, to.join(e.file_name()))?;
            }
        }
    }
    std::fs::write(own, data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openbar_settings_come_over_without_keys() {
        let dir = tempfile::tempdir().unwrap();
        let (from, home) = (dir.path().join("OpenBar"), dir.path().join("RustBar"));
        std::fs::create_dir_all(from.join("indicators")).unwrap();
        std::fs::write(from.join("indicators/a.pine"), "//@version=5").unwrap();
        let src = r#"{"Watch":["ETHUSDT"],"TqUser":"u","TqPass":"p","Oanda":{"Token":"t"},"TwelveData":{"Key":"k"},"LocalAPIKey":"x","SyncDir":"d","AutoTrade":{"Enabled":true}}"#;
        std::fs::write(from.join("settings.json"), src).unwrap();
        let own = home.join("settings.json");
        assert_eq!(offer(&own, Some(from.clone())), Some(from.clone()));
        copy(&from, &own).unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(&own).unwrap()).unwrap();
        assert_eq!(v["Watch"][0], "ETHUSDT");
        for key in LEFT_BEHIND {
            assert!(v.get(key).is_none(), "{key}");
        }
        assert!(v["TwelveData"].get("Key").is_none());
        assert!(home.join("indicators/a.pine").is_file());
        assert_eq!(std::fs::read_to_string(from.join("settings.json")).unwrap(), src);
        assert_eq!(offer(&own, Some(from)), None, "offered on the first run only");
    }
}
