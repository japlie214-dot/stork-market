//! Europe's exchanges, from Yahoo, each 15 minutes late (#135) (europe.go).
//! OpenBar names a share or a UCITS ETF by its exchange's prefix and its code,
//! Yahoo by the code and its exchange's suffix: XETR:SAP is SAP.DE, LSE:CSPX is
//! CSPX.L. Euronext's markets each keep a prefix of their own, Paris's
//! TradingView's EURONEXT and the others their MIC, so that a code listed on two
//! of them (IWDA in Amsterdam, IWDA in London) names one market only.

use std::{sync::LazyLock, time::Duration};

use chrono_tz::Tz;

use crate::{
    bvb::BVB_SHARES,
    instrument::Instrument,
    listed::{INDICES, LONDON, hm, is_alnum_upper},
};

pub(crate) struct EuExchange {
    pub prefix: &'static str, // "XETR"
    pub suffix: &'static str, // ".DE"
    pub venue: &'static str,
    pub section: &'static str, // the watchlist's: "eu", London's "uk"
    pub loc: Tz,
    pub opens: Duration,
    pub closes: Duration,
    pub currency: &'static str,
    pub mic: &'static str, // its ISO 10383 code, as Twelve Data names it
}

pub(crate) const EU_EXCHANGES: &[EuExchange] = &[
    EuExchange { prefix: "EURONEXT", suffix: ".PA", venue: "泛欧交易所巴黎", section: "eu", loc: chrono_tz::Europe::Paris, opens: hm(9, 0), closes: hm(17, 30), currency: "EUR", mic: "XPAR" },
    EuExchange { prefix: "XAMS", suffix: ".AS", venue: "泛欧交易所阿姆斯特丹", section: "eu", loc: chrono_tz::Europe::Amsterdam, opens: hm(9, 0), closes: hm(17, 30), currency: "EUR", mic: "XAMS" },
    EuExchange { prefix: "XBRU", suffix: ".BR", venue: "泛欧交易所布鲁塞尔", section: "eu", loc: chrono_tz::Europe::Brussels, opens: hm(9, 0), closes: hm(17, 30), currency: "EUR", mic: "XBRU" },
    EuExchange { prefix: "XLIS", suffix: ".LS", venue: "泛欧交易所里斯本", section: "eu", loc: chrono_tz::Europe::Lisbon, opens: hm(8, 0), closes: hm(16, 30), currency: "EUR", mic: "XLIS" },
    EuExchange { prefix: "XETR", suffix: ".DE", venue: "Xetra", section: "eu", loc: chrono_tz::Europe::Berlin, opens: hm(9, 0), closes: hm(17, 30), currency: "EUR", mic: "XETR" },
    EuExchange { prefix: "LSE", suffix: ".L", venue: "伦敦证券交易所", section: "uk", loc: LONDON, opens: hm(8, 0), closes: hm(16, 30), currency: "GBX", mic: "XLON" },
    EuExchange { prefix: "SIX", suffix: ".SW", venue: "瑞士证券交易所", section: "eu", loc: chrono_tz::Europe::Zurich, opens: hm(9, 0), closes: hm(17, 30), currency: "CHF", mic: "XSWX" },
    EuExchange { prefix: "MIL", suffix: ".MI", venue: "意大利证券交易所", section: "eu", loc: chrono_tz::Europe::Rome, opens: hm(9, 0), closes: hm(17, 30), currency: "EUR", mic: "XMIL" },
    EuExchange { prefix: "BME", suffix: ".MC", venue: "马德里证券交易所", section: "eu", loc: chrono_tz::Europe::Madrid, opens: hm(9, 0), closes: hm(17, 30), currency: "EUR", mic: "XMAD" },
    EuExchange { prefix: "BVB", suffix: ".RO", venue: "布加勒斯特证券交易所", section: "eu", loc: chrono_tz::Europe::Bucharest, opens: hm(10, 0), closes: hm(18, 0), currency: "RON", mic: "XBSE" },
];

/// How late Yahoo shows Europe's exchanges.
const EU_DELAY: Duration = hm(0, 15);

pub(crate) fn eu_by_prefix(prefix: &str) -> Option<&'static EuExchange> {
    EU_EXCHANGES.iter().find(|e| e.prefix == prefix)
}

/// Whether `code` can be a European share's on Yahoo: capitals and digits, a
/// class after a dash (BT-A), as long as twelve.
fn eu_code(code: &str) -> bool {
    let b = code.as_bytes();
    !b.is_empty() && b.len() <= 12 && is_alnum_upper(b[0]) && b[b.len() - 1] != b'-' && b.iter().all(|&c| is_alnum_upper(c) || c == b'-')
}

impl EuExchange {
    fn stock(&self, code: &str) -> Instrument {
        Instrument {
            id: format!("{}:{code}", self.prefix),
            code: code.into(),
            ticker: format!("{code}{}", self.suffix),
            tick: 0.01,
            loc: Some(self.loc),
            opens: self.opens,
            closes: self.closes,
            delay: EU_DELAY,
            venue: self.venue.into(),
            currency: self.currency.into(),
            ..Default::default()
        }
    }
}

/// The European market OpenBar names `id`: EURONEXT:MC, XETR:SAP.
pub(crate) fn eu_of(id: &str) -> Option<Instrument> {
    let (prefix, code) = id.split_once(':').unwrap_or((id, ""));
    let e = eu_by_prefix(prefix)?;
    if !eu_code(code) {
        return None;
    }
    let found = INDICES.iter().chain(EUROPE.iter()).find(|i| i.id == id);
    Some(found.cloned().unwrap_or_else(|| e.stock(code)))
}

/// The European market Yahoo names `ticker`: MC.PA, ASML.AS, and an index's with
/// its caret (^BET.RO), with or without the caret.
pub(crate) fn eu_of_ticker(ticker: &str) -> Option<Instrument> {
    for t in [ticker.to_owned(), format!("^{ticker}")] {
        // Go's strings.EqualFold.
        let t = t.to_lowercase();
        if let Some(i) = INDICES.iter().find(|i| i.ticker.to_lowercase() == t && is_europe(&i.id)) {
            return Some(i.clone());
        }
    }
    EU_EXCHANGES.iter().find_map(|e| {
        let code = ticker.strip_suffix(e.suffix).filter(|c| eu_code(c))?;
        eu_of(&format!("{}:{code}", e.prefix))
    })
}

/// Whether `id` is a market of Europe's exchanges.
pub fn is_europe(id: &str) -> bool {
    eu_by_prefix(id.split_once(':').map_or(id, |x| x.0)).is_some()
}

/// The watchlist's section `id` goes in: "uk" for London's, "eu" for the others;
/// "" for a market of no European exchange.
pub fn europe_section(id: &str) -> &'static str {
    eu_by_prefix(id.split_once(':').map_or(id, |x| x.0)).map_or("", |e| e.section)
}

/// One of Europe's exchanges as the search's filter shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EuropeVenue {
    pub prefix: &'static str,
    pub name: &'static str,
    pub section: &'static str,
}

/// The exchanges, in the order the table has them.
pub fn europe_venues() -> Vec<EuropeVenue> {
    EU_EXCHANGES.iter().map(|e| EuropeVenue { prefix: e.prefix, name: e.venue, section: e.section }).collect()
}

/// The European market a search for `q` names, written as Yahoo writes it
/// (sap.de, MC.PA) or as OpenBar does (XETR:SAP).
pub fn eu_share(q: &str) -> Option<Instrument> {
    let q = q.trim().to_uppercase();
    if q.contains(':') { eu_of(&q) } else { eu_of_ticker(&q) }
}

/// The European shares and UCITS ETFs the search finds without asking anyone:
/// the blue chips and the funds looked up most.
pub static EUROPE: LazyLock<Vec<Instrument>> = LazyLock::new(|| {
    CATALOG
        .iter()
        .map(|&(prefix, code, name, english, pinyin, currency)| eu_named(prefix, code, name, english, pinyin, currency))
        .chain(BVB_SHARES.iter().cloned())
        .collect()
});

/// Prefix, code, name, English name, pinyin and, where it is not its
/// exchange's, currency.
#[rustfmt::skip]
const CATALOG: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("EURONEXT", "MC", "路威酩轩", "LVMH Moet Hennessy Louis Vuitton", "lu wei ming xuan", ""),
    ("EURONEXT", "AIR", "空中客车", "Airbus", "kong zhong ke che", ""),
    ("EURONEXT", "OR", "欧莱雅", "L'Oreal", "ou lai ya", ""),
    ("EURONEXT", "TTE", "道达尔能源", "TotalEnergies", "dao da er neng yuan", ""),
    ("EURONEXT", "RMS", "爱马仕", "Hermes International", "ai ma shi", ""),
    ("XAMS", "ASML", "阿斯麦", "ASML Holding", "a si mai", ""),
    ("XAMS", "ADYEN", "Adyen", "Adyen", "", ""),
    ("XAMS", "IWDA", "iShares 核心 MSCI 世界 UCITS ETF", "iShares Core MSCI World UCITS ETF", "", ""),
    ("XBRU", "ABI", "百威英博", "Anheuser-Busch InBev", "bai wei ying bo", ""),
    ("XLIS", "EDP", "葡萄牙电力", "EDP Energias de Portugal", "pu tao ya dian li", ""),
    ("XETR", "SAP", "思爱普", "SAP SE", "si ai pu", ""),
    ("XETR", "SIE", "西门子", "Siemens", "xi men zi", ""),
    ("XETR", "ALV", "安联", "Allianz", "an lian", ""),
    ("XETR", "DTE", "德国电信", "Deutsche Telekom", "de guo dian xin", ""),
    ("XETR", "VWCE", "Vanguard 富时全球 UCITS ETF（累积）", "Vanguard FTSE All-World UCITS ETF Acc", "", ""),
    ("XETR", "EUNL", "iShares 核心 MSCI 世界 UCITS ETF", "iShares Core MSCI World UCITS ETF", "", ""),
    ("XETR", "SXR8", "iShares 核心标普500 UCITS ETF", "iShares Core S&P 500 UCITS ETF", "", ""),
    ("LSE", "AZN", "阿斯利康", "AstraZeneca", "a si li kang", ""),
    ("LSE", "SHEL", "壳牌", "Shell", "ke pai", ""),
    ("LSE", "HSBA", "汇丰控股", "HSBC Holdings", "hui feng kong gu", ""),
    ("LSE", "VWRL", "Vanguard 富时全球 UCITS ETF", "Vanguard FTSE All-World UCITS ETF", "", "GBP"),
    ("LSE", "CSPX", "iShares 核心标普500 UCITS ETF", "iShares Core S&P 500 UCITS ETF", "", "USD"),
    ("LSE", "VUAA", "Vanguard 标普500 UCITS ETF（累积）", "Vanguard S&P 500 UCITS ETF Acc", "", "USD"),
    ("SIX", "NESN", "雀巢", "Nestle", "que chao", ""),
    ("SIX", "NOVN", "诺华", "Novartis", "nuo hua", ""),
    ("SIX", "ROG", "罗氏", "Roche Holding", "luo shi", ""),
    ("SIX", "UBSG", "瑞银集团", "UBS Group", "rui yin", ""),
    ("MIL", "ENI", "埃尼集团", "Eni", "ai ni", ""),
    ("MIL", "ISP", "联合圣保罗银行", "Intesa Sanpaolo", "lian he sheng bao luo", ""),
    ("MIL", "UCG", "裕信银行", "UniCredit", "yu xin yin hang", ""),
    ("MIL", "RACE", "法拉利", "Ferrari", "fa la li", ""),
    ("MIL", "VWCE", "Vanguard 富时全球 UCITS ETF（累积）", "Vanguard FTSE All-World UCITS ETF Acc", "", ""),
    ("BME", "SAN", "桑坦德银行", "Banco Santander", "sang tan de yin hang", ""),
    ("BME", "ITX", "印第纺织", "Inditex", "yin di fang zhi", ""),
    ("BME", "BBVA", "西班牙对外银行", "BBVA Banco Bilbao Vizcaya Argentaria", "xi ban ya dui wai yin hang", ""),
    ("BME", "IBE", "伊维尔德罗拉", "Iberdrola", "yi wei er de luo la", ""),
    ("BVB", "TLV", "Banca Transilvania", "Banca Transilvania", "", ""),
    ("BVB", "SNP", "OMV Petrom", "OMV Petrom", "", ""),
    ("BVB", "H2O", "Hidroelectrica", "Hidroelectrica", "", ""),
    ("BVB", "BRD", "BRD - Groupe Societe Generale", "BRD - Groupe Societe Generale", "", ""),
    ("BVB", "BVB", "Bursa de Valori Bucuresti", "Bursa de Valori Bucuresti", "", ""),
    ("BVB", "FP", "Fondul Proprietatea", "Fondul Proprietatea", "", ""),
    ("BVB", "SNG", "Romgaz", "Romgaz", "", ""),
    ("BVB", "TGN", "Transgaz", "Transgaz", "", ""),
    ("BVB", "EL", "Electrica", "Electrica", "", ""),
    ("BVB", "DIGI", "Digi Communications", "Digi Communications", "", ""),
    ("BVB", "ATB", "Antibiotice", "Antibiotice", "", ""),
    ("BVB", "ONE", "One United Properties", "One United Properties", "", ""),
    ("BVB", "TVBETETF", "ETF BET Patria-Tradeville", "ETF BET Patria-Tradeville", "", ""),
];

/// A market of the catalog, found by its Chinese name, its pinyin and its
/// English name; `currency`, where it is not its exchange's. The prefix is one
/// of [`EU_EXCHANGES`].
pub(crate) fn eu_named(prefix: &str, code: &str, name: &str, english: &str, pinyin: &str, currency: &str) -> Instrument {
    let mut i = eu_by_prefix(prefix).map(|e| e.stock(code)).unwrap_or_default();
    (i.name, i.alias, i.pinyin) = (name.into(), english.into(), pinyin.into());
    if !currency.is_empty() {
        i.currency = currency.into();
    }
    i
}

#[cfg(test)]
#[path = "europe_tests.rs"]
mod tests;
