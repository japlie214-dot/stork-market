//! watchlist.go: the watchlist by market, the user's own lists and flags.
//! Owner: markets and alerts.
//!
//! Ported by the lead: the types and tables, `section_of`, `clone_groups`,
//! `deck`, `watched_symbols`, `watched`, `folded_list_mut`, `quoted_symbols`
//! (alerts.go).

use serde::{Deserialize, Serialize};

use rb_market as market;

use crate::{model::Model, style::Color};

/// A section of the watchlist: its key and its Chinese name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchSection {
    pub key: String,
    pub label: String,
}

/// The markets the watchlist parts, in their first order: (key, label).
pub const SECTIONS: [(&str, &str); 16] = [
    ("crypto", "加密货币"), ("perp", "永续合约"), ("futures", "期货"), ("fx", "外汇"), ("us", "美股"),
    ("cn", "A股"), ("hk", "港股"), ("kr", "韩股"), ("jp", "日股"), ("in", "印股"), ("br", "巴西股"), ("uk", "英股"), ("eu", "欧股"),
    ("pk", "巴基斯坦股"), ("ru", "俄股"), ("sa", "沙特股"),
];
/// The sections of the indices named on TradingView's TVC: their markets'.
pub const INDEX_SECTIONS: [(&str, &str); 6] = [("TVC:NI225", "jp"), ("TVC:SPX", "us"), ("TVC:IXIC", "us"), ("TVC:DJI", "us"), ("TVC:DXY", "fx"), ("TVC:UKX", "uk")];
/// The data sources that are no asset class of their own: a market of theirs
/// goes into a section of the source, which shows while one of its markets is
/// watched.
pub const VENUE_SECTIONS: [(&str, &str); 4] = [("oanda", "Oanda"), ("bq", "Biquote"), ("exness", "Exness"), ("mt5", "MT5")];

fn none<T>(v: &[T]) -> bool {
    v.is_empty()
}

/// A watchlist of the user's own, as TradingView's lists: sections named as
/// they like, any market in any of them, in the order dragged. `folded` are
/// the sections folded away, by name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct WatchDeck {
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<WatchGroup>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folded: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct WatchGroup {
    pub name: String,
    #[serde(skip_serializing_if = "none")]
    pub symbols: Vec<String>,
}

pub fn clone_groups(gs: &[WatchGroup]) -> Vec<WatchGroup> {
    gs.to_vec()
}

/// A flag a market on the watchlist can wear, as TradingView's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlagColor {
    pub key: &'static str,
    pub label: &'static str,
    pub color: Color,
}

pub const FLAG_COLORS: [FlagColor; 5] = [
    FlagColor { key: "red", label: "红旗", color: Color::rgb(0xf2, 0x36, 0x45) },
    FlagColor { key: "blue", label: "蓝旗", color: Color::rgb(0x29, 0x62, 0xff) },
    FlagColor { key: "green", label: "绿旗", color: Color::rgb(0x08, 0x99, 0x81) },
    FlagColor { key: "orange", label: "橙旗", color: Color::rgb(0xff, 0x98, 0x00) },
    FlagColor { key: "purple", label: "紫旗", color: Color::rgb(0x9c, 0x27, 0xb0) },
];

pub fn flag_color_of(key: &str) -> Option<FlagColor> {
    FLAG_COLORS.iter().copied().find(|f| f.key == key)
}

/// A row of the watchlist: a heading (`sym` "") or a market.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WatchRow {
    pub sec: WatchSection,
    pub sym: String,
    pub n: usize,
}

/// A list's or a section's name being typed.
#[derive(Debug, Clone, Default)]
pub struct Naming {
    pub what: String,
    pub old: String,
    pub text: String,
}

pub const NAMINGS: [(&str, &str); 4] = [("deck", "新列表的名称"), ("deck-rename", "列表的新名称"), ("group", "新分区的名称"), ("group-rename", "分区的新名称")];
pub const WATCH_BAR_H: f32 = 36.0;

/// The section a market goes in.
pub fn section_of(sym: &str) -> &'static str {
    if let Some(&(_, sec)) = INDEX_SECTIONS.iter().find(|s| s.0 == sym) {
        return sec;
    }
    let has = |p: &str| sym.starts_with(p);
    if has("CME:") || market::is_cn_future(sym) {
        "futures"
    } else if has("FX:") {
        "fx"
    } else if has("US:") || has("CBOE:") {
        "us"
    } else if has("SSE:") || has("SZSE:") {
        "cn"
    } else if has("HKEX:") {
        "hk"
    } else if has("KRX:") {
        "kr"
    } else if has("TSE:") {
        "jp"
    } else if has("NSE:") || has("BSE:") {
        "in"
    } else {
        section_of_rest(sym)
    }
}

fn section_of_rest(sym: &str) -> &'static str {
    if sym.starts_with("BMFBOVESPA:") {
        "br"
    } else if market::is_psx(sym) {
        "pk"
    } else if market::is_moex(sym) {
        "ru"
    } else if market::is_tadawul(sym) {
        "sa"
    } else if market::is_europe(sym) {
        market::europe_section(sym)
    } else if market::is_oanda(sym) {
        "oanda"
    } else if market::is_exness(sym) {
        "exness"
    } else if market::is_mt5(sym) {
        "mt5"
    } else if market::is_biquote(sym) {
        "bq"
    } else if market::is_perp(sym) {
        "perp"
    } else {
        "crypto"
    }
}

/// `name`, or with a number after it when `names` has it.
fn unique_name(name: &str, names: &[String]) -> String {
    let mut out = name.to_string();
    let mut i = 2;
    while names.contains(&out) {
        out = format!("{name} {i}");
        i += 1;
    }
    out
}

#[derive(Default)]
pub struct WatchState {
    pub naming: Naming,
    /// The market the watchlist scrolls to, stepped to by the keys.
    pub reveal: String,
}

impl Model {
    /// The user's own watchlist shown, `None` for the one by market.
    pub fn deck(&self) -> Option<&WatchDeck> {
        if self.set.active_deck.is_empty() {
            return None;
        }
        self.set.watch_decks.iter().find(|d| d.name == self.set.active_deck)
    }

    pub fn deck_mut(&mut self) -> Option<&mut WatchDeck> {
        if self.set.active_deck.is_empty() {
            return None;
        }
        let name = &self.set.active_deck;
        self.set.watch_decks.iter_mut().find(|d| d.name == *name)
    }

    /// The markets of the watchlist shown, each once: those whose quotes and
    /// day's opens come.
    pub fn watched_symbols(&self) -> Vec<String> {
        let Some(d) = self.deck() else { return self.set.watch.clone() };
        let mut out: Vec<String> = Vec::new();
        for s in d.groups.iter().flat_map(|g| &g.symbols) {
            if !out.contains(s) {
                out.push(s.clone());
            }
        }
        out
    }

    pub fn watched(&self, sym: &str) -> bool {
        self.watched_symbols().iter().any(|s| s == sym)
    }

    /// Where the watchlist shown keeps its sections folded away.
    pub fn folded_list_mut(&mut self) -> &mut Vec<String> {
        let at = (!self.set.active_deck.is_empty()).then(|| self.set.watch_decks.iter().position(|d| d.name == self.set.active_deck)).flatten();
        match at {
            Some(i) => &mut self.set.watch_decks[i].folded,
            None => &mut self.set.folded,
        }
    }

    /// The markets whose prices are followed: the watchlist's, those an alert
    /// watches, the tabs' — the ones not shown too, whose strips keep up with
    /// the stream — and those the paper account holds, for its stops and
    /// orders.
    pub fn quoted_symbols(&self) -> Vec<String> {
        let mut list = self.watched_symbols();
        let more = [self.active_alert_symbols(), self.tab_symbols(), self.set.paper.acct.markets()].concat();
        for s in more {
            if !list.contains(&s) {
                list.push(s);
            }
        }
        list
    }

    /// The watchlist shows something new (Go's `refreshWatch`).
    pub fn refresh_watch(&mut self) {
        self.watch_revision += 1;
    }

    /// The sections in the order the settings keep. One they do not name (one
    /// added since) goes after the one it follows at first.
    pub fn section_order(&self) -> Vec<(&'static str, &'static str)> {
        let mut all = SECTIONS.to_vec();
        all.extend(VENUE_SECTIONS.iter().copied().filter(|v| self.set.watch.iter().any(|w| section_of(w) == v.0)));
        let mut out: Vec<(&str, &str)> = Vec::new();
        for k in &self.set.sections {
            if let Some(&s) = all.iter().find(|s| s.0 == k)
                && !out.contains(&s)
            {
                out.push(s);
            }
        }
        for (i, &s) in all.iter().enumerate() {
            if out.contains(&s) {
                continue;
            }
            let at = if i > 0 { out.iter().position(|x| *x == all[i - 1]).map_or(0, |p| p + 1) } else { 0 };
            out.insert(at, s);
        }
        out
    }

    pub fn set_flag(&mut self, sym: &str, key: &str) {
        if key.is_empty() {
            self.set.flags.remove(sym);
        } else {
            self.set.flags.insert(sym.into(), key.into());
        }
        self.save();
        self.refresh_watch();
    }

    /// Whether `sym` shows with the flag filter as chosen: "" all, "any" those
    /// with a flag, else those with that one.
    pub fn flag_shown(&self, sym: &str) -> bool {
        let f = self.set.flags.get(sym).map_or("", String::as_str);
        match self.set.flag_filter.as_str() {
            "" => true,
            "any" => !f.is_empty(),
            want => f == want,
        }
    }

    /// The watchlist's rows: each section with markets, its heading and,
    /// unless folded, its markets. A section of the user's own shows empty
    /// too, to drop markets in, unless the flag filter is on.
    pub fn watch_rows(&self) -> Vec<WatchRow> {
        let mut rows = Vec::new();
        let deck = self.deck();
        let folded = deck.map_or(&self.set.folded, |d| &d.folded);
        let mut add = |sec: WatchSection, mut syms: Vec<String>, keep_empty: bool| {
            syms.retain(|w| self.flag_shown(w));
            if syms.is_empty() && (!keep_empty || !self.set.flag_filter.is_empty()) {
                return;
            }
            self.sort_watch(&mut syms);
            rows.push(WatchRow { sec: sec.clone(), sym: String::new(), n: syms.len() });
            if !folded.contains(&sec.key) {
                rows.extend(syms.into_iter().map(|sym| WatchRow { sec: sec.clone(), sym, n: 0 }));
            }
        };
        if let Some(d) = deck {
            for g in &d.groups {
                add(WatchSection { key: g.name.clone(), label: g.name.clone() }, g.symbols.clone(), true);
            }
        } else {
            for (key, label) in self.section_order() {
                let syms = self.set.watch.iter().filter(|w| section_of(w) == key).cloned().collect();
                add(WatchSection { key: key.into(), label: label.into() }, syms, false);
            }
        }
        rows
    }

    /// Sorts a section's markets as a click on a column's name chose, those
    /// without the number last either way; unsorted, they stay as dragged.
    pub fn sort_watch(&self, syms: &mut [String]) {
        let col = self.set.watch_sort.col.as_str();
        if col.is_empty() {
            return;
        }
        let desc = self.set.watch_sort.desc;
        let value = |sym: &str| -> Option<f64> {
            if col == "ext" {
                return self.watch_ext.quotes.get(sym).filter(|e| e.base > 0.0).map(|e| e.change());
            }
            let q = self.quotes.get(sym)?;
            let chg = self.change(sym, q);
            match col {
                "last" => Some(q.last),
                "chg" => chg.map(|c| q.last - q.last / (1.0 + c)),
                "vol" => (q.quote_volume > 0.0).then_some(q.quote_volume),
                _ => chg,
            }
        };
        syms.sort_by(|x, y| {
            use std::cmp::Ordering;
            let r = if col == "sym" {
                self.names(x).0.cmp(&self.names(y).0)
            } else {
                match (value(x), value(y)) {
                    (Some(a), Some(b)) => a.total_cmp(&b),
                    (Some(_), None) => return Ordering::Less,
                    (None, Some(_)) => return Ordering::Greater,
                    (None, None) => Ordering::Equal,
                }
            };
            if desc { r.reverse() } else { r }
        });
    }

    /// Moves the market of row `from` to before row `to` (`rows.len()` for the
    /// end), keeping it in its section; in a list of the user's own it goes
    /// into the section it drops in.
    pub fn move_watch(&mut self, rows: &[WatchRow], from: usize, to: usize) {
        let to = to.min(rows.len());
        if from >= rows.len() || rows[from].sym.is_empty() {
            return;
        }
        let (sym, key) = (rows[from].sym.clone(), rows[from].sec.key.clone());
        if self.deck().is_some() {
            let group = rows[to.saturating_sub(1).min(rows.len() - 1)].sec.key.clone();
            self.move_to(&sym, &group, Some(&rows[..to]));
            return;
        }
        // the section's other markets above where it drops
        let at = rows[..to].iter().filter(|r| r.sec.key == key && !r.sym.is_empty() && r.sym != sym).count();
        let mut mine: Vec<String> = self.set.watch.iter().filter(|w| section_of(w) == key && **w != sym).cloned().collect();
        mine.insert(at.min(mine.len()), sym);
        let mut next = mine.into_iter();
        for w in &mut self.set.watch {
            if section_of(w) == key
                && let Some(n) = next.next()
            {
                *w = n;
            }
        }
        self.save();
    }

    /// Moves `sym`, in the user's own list, into its section `group`, after the
    /// section's markets among `above` (all of them for `None`).
    pub fn move_to(&mut self, sym: &str, group: &str, above: Option<&[WatchRow]>) {
        let at = above.map(|a| a.iter().filter(|r| r.sec.key == group && !r.sym.is_empty() && r.sym != sym).count());
        let Some(d) = self.deck_mut() else { return };
        let Some(g) = d.groups.iter().position(|x| x.name == group) else { return };
        let at = at.unwrap_or(d.groups[g].symbols.len());
        for x in &mut d.groups {
            x.symbols.retain(|s| s != sym);
        }
        let at = at.min(d.groups[g].symbols.len());
        d.groups[g].symbols.insert(at, sym.into());
        self.save();
    }

    /// Puts the section `key` where the section `to` is.
    pub fn move_section(&mut self, key: &str, to: &str) {
        if let Some(d) = self.deck_mut() {
            let (from, at) = (d.groups.iter().position(|g| g.name == key), d.groups.iter().position(|g| g.name == to));
            if let (Some(from), Some(at)) = (from, at)
                && from != at
            {
                let g = d.groups.remove(from);
                d.groups.insert(at, g);
                self.save();
            }
            return;
        }
        let mut order: Vec<String> = self.section_order().iter().map(|s| s.0.into()).collect();
        if let (Some(from), Some(at)) = (order.iter().position(|k| k == key), order.iter().position(|k| k == to))
            && from != at
        {
            order.remove(from);
            order.insert(at, key.into());
            self.set.sections = order;
            self.save();
        }
    }

    /// Folds the section `key` away, or opens it.
    pub fn fold(&mut self, key: &str) {
        let f = self.folded_list_mut();
        match f.iter().position(|s| s == key) {
            Some(i) => {
                f.remove(i);
            }
            None => f.push(key.into()),
        }
        self.save();
    }

    /// Shows the user's list `name`, "" for the one by market.
    pub fn show_deck(&mut self, name: &str) {
        self.set.active_deck = name.into();
        self.save();
        self.watch_quotes();
        self.refresh_watch();
    }

    fn deck_names(&self) -> Vec<String> {
        self.set.watch_decks.iter().map(|d| d.name.clone()).collect()
    }

    /// Keeps a list named `name`, with `groups`, and shows it.
    pub fn add_deck(&mut self, name: &str, groups: Vec<WatchGroup>, folded: Vec<String>) {
        let name = unique_name(name, &self.deck_names());
        self.set.watch_decks.push(WatchDeck { name: name.clone(), groups, folded });
        self.show_deck(&name);
    }

    /// Keeps the list shown as a list of the user's own, its sections named as
    /// they read, for regrouping and renaming.
    pub fn copy_deck(&mut self) {
        if let Some(d) = self.deck().cloned() {
            self.add_deck(&d.name, d.groups, d.folded);
            return;
        }
        let (mut groups, mut folded) = (Vec::new(), Vec::new());
        for (key, label) in self.section_order() {
            let symbols: Vec<String> = self.set.watch.iter().filter(|w| section_of(w) == key).cloned().collect();
            if symbols.is_empty() {
                continue;
            }
            let name = rb_lang::t(label);
            if self.set.folded.iter().any(|f| f == key) {
                folded.push(name.clone());
            }
            groups.push(WatchGroup { name, symbols });
        }
        self.add_deck(&rb_lang::t("我的自选"), groups, folded);
    }

    pub fn delete_deck(&mut self, name: &str) {
        self.set.watch_decks.retain(|d| d.name != name);
        if self.set.active_deck == name {
            self.set.active_deck.clear();
        }
        self.save();
        self.watch_quotes();
        self.refresh_watch();
    }

    /// Takes the section `name` out of the list shown, its markets going to the
    /// section above it, or below it for the first.
    pub fn delete_group(&mut self, name: &str) {
        let Some(d) = self.deck_mut() else { return };
        let Some(i) = d.groups.iter().position(|g| g.name == name) else { return };
        if d.groups.len() < 2 {
            return;
        }
        let gone = d.groups.remove(i);
        let to = i.saturating_sub(1);
        for s in gone.symbols {
            if !d.groups[to].symbols.contains(&s) {
                d.groups[to].symbols.push(s);
            }
        }
        d.folded.retain(|f| f != name);
        self.save();
    }

    pub fn start_naming(&mut self, what: &str, old: &str) {
        self.watch_ui.naming = Naming { what: what.into(), old: old.into(), text: old.into() };
    }

    /// Does what the name was typed for; an empty one does nothing. A name the
    /// list has already gets a number after it.
    pub fn commit_name(&mut self) {
        let n = std::mem::take(&mut self.watch_ui.naming);
        let name = n.text.trim().to_string();
        if name.is_empty() || name == n.old {
            return;
        }
        if n.what == "deck" {
            self.add_deck(&name, vec![WatchGroup { name: rb_lang::t("自选"), symbols: Vec::new() }], Vec::new());
            return;
        }
        let decks = self.deck_names();
        let Some(d) = self.deck_mut() else { return };
        let groups: Vec<String> = d.groups.iter().map(|g| g.name.clone()).collect();
        match n.what.as_str() {
            "deck-rename" => {
                d.name = unique_name(&name, &decks);
                self.set.active_deck = d.name.clone();
            }
            "group" => d.groups.push(WatchGroup { name: unique_name(&name, &groups), symbols: Vec::new() }),
            "group-rename" => {
                let Some(i) = d.groups.iter().position(|g| g.name == n.old) else { return };
                let name = unique_name(&name, &groups);
                d.groups[i].name = name.clone();
                if let Some(f) = d.folded.iter_mut().find(|f| **f == n.old) {
                    *f = name;
                }
            }
            _ => return,
        }
        self.save();
    }
}
