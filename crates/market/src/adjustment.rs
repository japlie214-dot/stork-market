//! How daily and longer stock prices reflect splits and dividends
//! (adjustment.go).

use serde::{Deserialize, Serialize};

use crate::{
    ashare::{AShareSource, is_a_share},
    eastmoney::Eastmoney,
    instrument::instrument_of,
    interval::Interval,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum PriceAdjustment {
    /// 前复权, persisted as "".
    #[default]
    Forward,
    /// 后复权, "hfq".
    Backward,
    /// 不复权, "raw".
    None,
}

impl PriceAdjustment {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Forward => "",
            Self::Backward => "hfq",
            Self::None => "raw",
        }
    }

    /// A translation key for the adjustment picker.
    pub fn label(self) -> &'static str {
        match self {
            Self::Forward => "前复权",
            Self::Backward => "后复权",
            Self::None => "不复权",
        }
    }
}

/// Anything unknown is [`PriceAdjustment::Forward`].
impl From<&str> for PriceAdjustment {
    fn from(s: &str) -> Self {
        match s {
            "hfq" => Self::Backward,
            "raw" => Self::None,
            _ => Self::Forward,
        }
    }
}

impl From<String> for PriceAdjustment {
    fn from(s: String) -> Self {
        s.as_str().into()
    }
}

impl From<PriceAdjustment> for String {
    fn from(a: PriceAdjustment) -> Self {
        a.as_str().into()
    }
}

impl Eastmoney {
    /// The mode supported by the selected feed and interval.
    pub fn effective_adjustment(&self, sym: &str, interval: Interval) -> PriceAdjustment {
        let index = instrument_of(sym).is_some_and(|i| i.index);
        if interval.intraday() || index || self.a_share_source == AShareSource::Tdx && is_a_share(sym) {
            return PriceAdjustment::None;
        }
        self.adjustment
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interval::parse_interval;

    #[test]
    fn price_adjustment_contract() {
        for (from, label) in [("", "前复权"), ("hfq", "后复权"), ("raw", "不复权"), ("qfq", "前复权"), ("HFQ", "前复权"), ("bad", "前复权")] {
            assert_eq!(PriceAdjustment::from(from).label(), label, "{from}");
        }
        assert_eq!(PriceAdjustment::Forward.as_str(), "");
        assert_eq!(PriceAdjustment::Backward.as_str(), "hfq");
        assert_eq!(PriceAdjustment::None.as_str(), "raw");
    }

    #[test]
    fn effective_adjustment() {
        for source in ["", "eastmoney", "tencent", "tdx", "unknown"] {
            for mode in ["", "hfq", "raw", "unknown"] {
                for sym in ["SSE:600795", "SZSE:000001", "HKEX:00700", "SSE:000001", "SZSE:399006", "HKEX:HSI"] {
                    for key in ["1s", "1m", "5m", "1h", "4h", "1d", "1w", "1M", "2d", "2w", "3M"] {
                        let e = Eastmoney { a_share_source: source.into(), adjustment: mode.into(), ..Default::default() };
                        let mut want = PriceAdjustment::from(mode);
                        if matches!(sym, "SSE:000001" | "SZSE:399006" | "HKEX:HSI")
                            || source == "tdx" && matches!(sym, "SSE:600795" | "SZSE:000001")
                            || matches!(key, "1s" | "1m" | "5m" | "1h" | "4h")
                        {
                            want = PriceAdjustment::None;
                        }
                        let got = e.effective_adjustment(sym, parse_interval(key).unwrap());
                        assert_eq!(got, want, "{source}/{mode}/{sym}/{key}");
                    }
                }
            }
        }
    }
}
