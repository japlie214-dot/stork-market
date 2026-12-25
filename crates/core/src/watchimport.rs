//! watchimport.go: a list of markets imported, TradingView's export among
//! them. Owner: markets and alerts.

use rb_lang::{t, tf};
use rb_market as market;

use crate::{
    model::Model,
    watchlist::{WatchGroup, section_of},
};

/// TradingView's exchange prefixes and OpenBar's.
pub const TV_PREFIXES: [(&str, &str); 13] = [
    ("NASDAQ", "US:"), ("NYSE", "US:"), ("AMEX", "US:"), ("NYSEARCA", "US:"), ("ARCA", "US:"), ("BATS", "US:"), ("CBOE", "US:"), ("OTC", "US:"),
    ("OANDA", "FX:"), ("FX_IDC", "FX:"), ("FXCM", "FX:"), ("FOREXCOM", "FX:"), ("SAXO", "FX:"),
];

/// A section of a file of markets: its name, "" for the codes before any, and
/// its codes in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportedSection {
    pub name: String,
    pub codes: Vec<String>,
}

/// A file of markets as TradingView exports a watchlist: codes split by lines,
/// commas or spaces, a ###name before those of a section. Each code comes once.
pub fn parse_imported_list(text: &str) -> Vec<ImportedSection> {
    let mut out = vec![ImportedSection::default()];
    let mut seen = std::collections::HashSet::new();
    for piece in text.split(['\n', '\r', ',']) {
        let piece = piece.trim().trim_start_matches('\u{feff}');
        if let Some(name) = piece.strip_prefix("###") {
            out.push(ImportedSection { name: name.trim().into(), codes: Vec::new() });
            continue;
        }
        for code in piece.split(|c: char| c.is_whitespace() || c == ';').filter(|c| !c.is_empty()) {
            let code = code.to_uppercase();
            if seen.insert(code.clone()) {
                out.last_mut().unwrap().codes.push(code);
            }
        }
    }
    out.retain(|s| !s.codes.is_empty());
    out
}

fn digits(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit())
}

impl Model {
    /// The market known by `code`, written as here or as TradingView writes it:
    /// BTCUSDT, BINANCE:BTCUSDT.P, AAPL, NASDAQ:AAPL, 600519, SSE:600519, 00700.
    pub fn market_of(&mut self, code: &str) -> Option<String> {
        let (ex, mut bare) = code.split_once(':').unwrap_or(("", code));
        let padded;
        let mut code = code.to_string();
        if ex == "HKEX" && bare.len() < 5 && !bare.is_empty() && digits(bare, bare.len()) {
            padded = format!("{bare:0>5}"); // TradingView's HKEX:700
            bare = &padded;
            code = format!("{ex}:{bare}");
        }
        let mut ids = vec![code];
        if let Some((_, p)) = TV_PREFIXES.iter().find(|p| p.0 == ex) {
            ids.push(format!("{p}{bare}"));
        }
        for e in &market::EXCHANGES {
            if e.name.eq_ignore_ascii_case(ex) {
                ids.push(format!("{}{bare}", e.prefix));
            }
        }
        if digits(bare, 6) {
            ids.push(format!("{}:{bare}", if bare.starts_with(['5', '6', '9']) { "SSE" } else { "SZSE" }));
        } else if digits(bare, 5) {
            ids.push(format!("HKEX:{bare}"));
        }
        if let Some(id) = ids.into_iter().find(|id| self.known_market(id)) {
            return Some(id);
        }
        // By the search: a hit whose own code is this one, not one starting with it.
        let bare = bare.to_string();
        self.found_for(&bare).hits.iter().find_map(|h| {
            let c = market::code(&h.symbol);
            let c = c.rsplit(':').next().unwrap_or(c);
            c.replace('/', "").eq_ignore_ascii_case(&bare).then(|| h.symbol.clone())
        })
    }

    /// Whether `id` is a market there is: a crypto pair on its lists, or a
    /// future, a pair, an index or a stock named here; a US stock on Nasdaq's
    /// list once that is in.
    pub fn known_market(&self, id: &str) -> bool {
        let l = &self.lists;
        if [&l.all, &l.perps, &l.others].iter().any(|list| list.iter().any(|x| x.symbol == id)) {
            return true;
        }
        if [&l.oanda, &l.bq, &l.exness, &l.mt5].iter().any(|list| list.iter().any(|x| x.id == id)) {
            return true;
        }
        let Some(instrument) = market::instrument_of(id) else { return false };
        if id.starts_with("US:") && l.us.list.is_some() {
            return l.us.by_id.contains_key(id) || instrument.rank > 0;
        }
        true
    }

    /// Adds the markets of a file the user picks to the watchlist shown, and
    /// says how many it added.
    pub fn import_watch_file(&mut self) {
        match self.host.open_file(crate::host::FileKind::Tickers) {
            Ok(Some(data)) => self.import_watch(&String::from_utf8_lossy(&data)),
            Ok(None) => {}
            Err(e) => self.say(&tf!("导入失败：%s", e)),
        }
    }

    /// Adds the markets of a list to the watchlist shown, at the end of their
    /// sections: on a list of the user's own, each in the section the list
    /// names, made if missing, else the first; on the list by market, where its
    /// market goes.
    pub fn import_watch(&mut self, text: &str) {
        let list = parse_imported_list(text);
        let (mut added, mut had) = (0, 0);
        let mut unknown: Vec<String> = Vec::new();
        let own = self.deck().is_some();
        let mut groups = self.deck().map(|d| d.groups.clone()).unwrap_or_default();
        let mut watch = self.set.watch.clone();
        for s in &list {
            let mut g = 0;
            if own {
                let found = groups.iter().position(|x| x.name == s.name);
                g = match found {
                    Some(i) => i,
                    None if !s.name.is_empty() => {
                        groups.push(WatchGroup { name: s.name.clone(), symbols: Vec::new() });
                        groups.len() - 1
                    }
                    None => {
                        if groups.is_empty() {
                            groups.push(WatchGroup { name: t("自选"), symbols: Vec::new() });
                        }
                        0
                    }
                };
            }
            for code in &s.codes {
                match self.market_of(code) {
                    None => unknown.push(code.clone()),
                    Some(sym) if !own && watch.contains(&sym) => had += 1,
                    Some(sym) if own && groups.iter().any(|g| g.symbols.contains(&sym)) => had += 1,
                    Some(sym) => {
                        if own {
                            groups[g].symbols.push(sym);
                        } else {
                            watch.push(sym);
                        }
                        added += 1;
                    }
                }
            }
        }
        if added + had + unknown.len() == 0 {
            self.say(&t("文件里没有品种代码"));
            return;
        }
        if added > 0 {
            if let Some(d) = self.deck_mut() {
                d.groups = groups;
            } else {
                self.set.watch = watch;
            }
            self.save();
            self.watch_quotes();
            self.refresh_watch();
        }
        let mut said = tf!("已导入 %d 个品种", added);
        if had > 0 {
            said += &tf!("，%d 个已在列表里", had);
        }
        if !unknown.is_empty() {
            let shown = &unknown[..unknown.len().min(5)];
            said += &tf!("，%d 个没认出：%s", unknown.len(), shown.join(" "));
            if unknown.len() > shown.len() {
                said += " …";
            }
        }
        self.say(&said);
    }

    /// The watchlist shown as a file of markets that [`Model::import_watch`]
    /// and TradingView read: a ###name before each section's codes.
    pub fn export_watch_text(&self) -> String {
        let sections: Vec<(String, Vec<String>)> = match self.deck() {
            Some(d) => d.groups.iter().map(|g| (g.name.clone(), g.symbols.clone())).collect(),
            None => self
                .section_order()
                .into_iter()
                .map(|(key, label)| (t(label), self.set.watch.iter().filter(|w| section_of(w) == key).cloned().collect()))
                .collect(),
        };
        let mut out = String::new();
        for (name, syms) in sections.iter().filter(|s| !s.1.is_empty()) {
            out += &format!("###{name}\n{}\n", syms.join("\n"));
        }
        out
    }

    pub fn export_watch_file(&mut self) {
        let text = self.export_watch_text();
        let name = self.deck().map_or_else(|| "watchlist".to_string(), |d| d.name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_"));
        match self.host.save_file(crate::host::FileKind::Tickers, &format!("{name}.txt"), text.as_bytes()) {
            Ok(path) if !path.is_empty() => self.say(&tf!("已导出到 %s", path)),
            Ok(_) => {}
            Err(e) => self.say(&tf!("导出失败：%s", e)),
        }
    }
}
