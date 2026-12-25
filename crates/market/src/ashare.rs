//! The provider of mainland stocks and indices (ashare.go).

use serde::{Deserialize, Serialize};

use crate::{instrument::instrument_of, listed::{SHANGHAI, is_eastmoney}};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum AShareSource {
    #[default]
    Auto,
    Eastmoney,
    Tencent,
    Tdx,
}

impl AShareSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "",
            Self::Eastmoney => "eastmoney",
            Self::Tencent => "tencent",
            Self::Tdx => "tdx",
        }
    }

    /// A translation key for the source picker.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Eastmoney => "东方财富",
            Self::Tencent => "腾讯行情",
            Self::Tdx => "通达信",
        }
    }
}

/// Anything unknown is [`AShareSource::Auto`].
impl From<&str> for AShareSource {
    fn from(s: &str) -> Self {
        match s {
            "eastmoney" => Self::Eastmoney,
            "tencent" => Self::Tencent,
            "tdx" => Self::Tdx,
            _ => Self::Auto,
        }
    }
}

impl From<String> for AShareSource {
    fn from(s: String) -> Self {
        s.as_str().into()
    }
}

impl From<AShareSource> for String {
    fn from(s: AShareSource) -> Self {
        s.as_str().into()
    }
}

pub fn is_a_share(id: &str) -> bool {
    is_eastmoney(id) && instrument_of(id).is_some_and(|i| i.loc == Some(SHANGHAI))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_contract() {
        for (from, normal, label) in [
            ("", AShareSource::Auto, "自动"),
            ("eastmoney", AShareSource::Eastmoney, "东方财富"),
            ("tencent", AShareSource::Tencent, "腾讯行情"),
            ("tdx", AShareSource::Tdx, "通达信"),
            ("bad", AShareSource::Auto, "自动"),
            ("TDX", AShareSource::Auto, "自动"),
        ] {
            let got = AShareSource::from(from);
            assert_eq!((got, got.label()), (normal, label), "{from}");
        }
        for id in ["SSE:600795", "SZSE:000001", "SSE:000001", "SZSE:399001"] {
            assert!(is_a_share(id), "not recognized: {id}");
        }
        for id in ["HKEX:00700", "HKEX:HSI", "US:AAPL", "SSE:60079x", "SZSE:", "SZSE:900001", "CFFEX:IF"] {
            assert!(!is_a_share(id), "unsupported A-share recognized: {id}");
        }
    }
}

#[cfg(test)]
#[path = "ashare_tests.rs"]
mod provider_tests;
