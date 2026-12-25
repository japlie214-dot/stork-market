use anyhow::{Result, anyhow};

use crate::types::*;

/// Keeps old credential files addressable until their next save.
pub fn profile_id(c: &Config) -> String {
    if !c.id.is_empty() {
        return c.id.clone();
    }
    let mut mode = c.account_mode.as_str();
    if c.exchange == Exchange::Bitget && mode.is_empty() {
        mode = "classic";
    }
    format!("legacy-{}-{}-{mode}-{}", c.exchange, c.market, c.demo)
}

pub fn new_profile_id() -> Result<String> {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).map_err(|e| anyhow!("{e}"))?;
    Ok(format!("account-{}", hex::encode(b)))
}

/// Never guesses between multiple saved accounts.
pub fn default_config(configs: &[Config]) -> Option<Config> {
    let marked: Vec<&Config> = configs.iter().filter(|c| c.default).collect();
    match (marked.as_slice(), configs) {
        ([one], _) => Some((*one).clone()),
        ([], [only]) => Some(only.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{load_configs, save_configs};

    #[test]
    fn named_profiles_round_trip_with_default() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("accounts").join("keys.json");
        let first = Config {
            id: "personal".into(),
            name: "Personal".into(),
            exchange: Exchange::Binance,
            market: Market::Perpetual,
            api_key: "key1".into(),
            secret: "secret1".into(),
            ..Default::default()
        };
        let mut second = Config {
            id: "company".into(),
            name: "Company".into(),
            api_key: "key2".into(),
            default: true,
            ..first.clone()
        };
        save_configs(&file, &[first.clone(), second.clone()], None).unwrap();
        let got = load_configs(&file, None).unwrap();
        assert_eq!(got, [first.clone(), second.clone()]);
        let chosen = default_config(&got).unwrap();
        assert_eq!((chosen.id.as_str(), chosen.api_key.as_str()), ("company", "key2"));
        second.default = false;
        assert!(default_config(&[first.clone(), second.clone()]).is_none(), "guessed between two accounts");
        assert_eq!(default_config(std::slice::from_ref(&first)).unwrap().id, "personal");
        let first = Config { default: true, ..first };
        second.default = true;
        assert!(save_configs(&file, &[first, second], None).is_err(), "accepted multiple defaults");
        let stored = load_configs(&file, None).unwrap();
        assert!(stored.len() == 2 && stored[1].default && !stored[0].default, "invalid save changed the file");
    }

    #[test]
    fn legacy_profiles_keep_identity_and_can_become_default() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("keys.json");
        let old = r#"[{"Exchange":"bitget","Market":"perpetual","APIKey":"legacy-key","Secret":"legacy-secret","Passphrase":"legacy-pass"}]"#;
        std::fs::write(&file, old).unwrap();
        let mut profiles = load_configs(&file, None).unwrap();
        assert_eq!(profiles.len(), 1);
        let id = profile_id(&profiles[0]);
        assert_eq!(id, "legacy-bitget-perpetual-classic-false");
        assert_eq!(profiles[0].api_key, "legacy-key");
        profiles[0].default = true;
        save_configs(&file, &profiles, None).unwrap();
        let loaded = load_configs(&file, None).unwrap();
        assert!(profile_id(&loaded[0]) == id && loaded[0].default);
        let duplicate = Config { account_mode: "classic".into(), default: false, ..profiles[0].clone() };
        assert!(save_configs(&file, &[profiles[0].clone(), duplicate], None).is_err());
    }
}
