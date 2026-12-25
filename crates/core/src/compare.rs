//! compare.go: comparison symbols overlaid on a chart. Owner: chart math.

use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use rb_market as market;
use rb_market::Bar;
use serde::{Deserialize, Serialize};

use crate::{
    app::{err_text, exchange_tag, post_stream, shorten, suffix},
    cell::{Cell, CellId},
    charttypes::BarStamp,
    chart::{Prices, merge},
    model::Model,
    post::Post,
    spawn::Task,
    style::{Color, HexColor},
};

pub const COMPARE_COLORS: [&str; 6] = ["#ff9800", "#ab47bc", "#00bcd4", "#ec407a", "#66bb6a", "#ffca28"];

/// A comparison symbol as settings.json keeps it on a chart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CompareSpec {
    pub symbol: String,
    pub color: HexColor,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// A comparison symbol live on a cell, with its fetched bars, backfill status,
/// and live stream.
#[derive(Default)]
pub struct CompareSeries {
    pub symbol: String,
    pub color: HexColor,
    pub hidden: bool,
    pub bars: Vec<Bar>,
    pub loading: bool,
    pub older: bool,
    pub at_start: bool,
    pub older_failed: i64,
    pub err: String,
    pub interval: String,
    /// Tells its answers from an earlier request's, 0 when stopped.
    pub ctx: u64,
    /// Its requests and stream; cleared to stop them.
    pub tasks: Vec<Task>,
    pub projection: CompareProjection,
}

impl CompareSeries {
    pub fn color(&self) -> Color {
        self.color.or(Color::hex(COMPARE_COLORS[0]))
    }
}

#[derive(Debug, Clone, Default)]
pub struct CompareProjection {
    pub base: BarStamp,
    pub comp: BarStamp,
    pub from: i64,
    pub to: i64,
    pub percent: bool,
    pub valid: bool,
    pub prices: Vec<f64>,
    pub changes: Vec<f64>,
}

/// Drops invalid, self-referential, or duplicate entries and gives any entry
/// missing a color one from [`COMPARE_COLORS`].
pub fn fix_compares(list: &[CompareSpec], main_sym: &str) -> Vec<CompareSpec> {
    let mut out: Vec<CompareSpec> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::from([main_sym]);
    for sp in list {
        if sp.symbol.is_empty() || !seen.insert(&sp.symbol) {
            continue;
        }
        let mut sp = sp.clone();
        if !sp.color.is_set() {
            sp.color = Color::hex(COMPARE_COLORS[out.len() % COMPARE_COLORS.len()]).into();
        }
        out.push(sp);
    }
    out
}

const PAGE: usize = 1000;

/// What a comparison's closes make over the window shown: prices on the
/// chart's axis, the moves in percent, and the bar both count from.
#[derive(Debug, Clone, Default)]
pub struct Projected {
    pub prices: Vec<f64>,
    pub changes: Vec<f64>,
    pub reference: Option<usize>,
}

impl Projected {
    pub fn ok(&self) -> bool {
        self.reference.is_some()
    }
}

/// Aligns `comp`'s closes onto `base` over [from, to] and a bar past each
/// edge, and counts them from the first bar in sight where both have a close.
/// On a percent scale they hang from `base[from]`, so that the move reads the
/// same on the axis though `comp` starts mid-window; else from the reference
/// bar, where the line meets the candle. NaN outside and before `comp` starts.
pub fn project_compare(base: &[Bar], comp: &[Bar], from: usize, to: usize, percent: bool) -> Projected {
    let n = base.len();
    if n == 0 {
        return Projected::default();
    }
    let mut out = Projected { prices: vec![f64::NAN; n], changes: vec![f64::NAN; n], reference: None };
    let last = to.min(n - 1);
    if comp.is_empty() || from >= n || from > last {
        return out;
    }
    let (lo, hi) = (from.saturating_sub(1), (last + 1).min(n - 1));
    let mut matched = vec![f64::NAN; hi - lo + 1];
    // j: the comparison's bars opened by then
    let mut j = comp.partition_point(|b| b.t <= base[lo].t);
    for i in lo..=hi {
        let t = base[i].t;
        if j > 0 && comp[j - 1].t > t {
            j = comp.partition_point(|b| b.t <= t);
        }
        while j < comp.len() && comp[j].t <= t {
            j += 1;
        }
        if j > 0 && comp[j - 1].c > 0.0 {
            matched[i - lo] = comp[j - 1].c;
        }
    }
    let Some(reference) = (from..=last).find(|&i| base[i].c > 0.0 && matched[i - lo] > 0.0) else { return out };
    let ref_base = if percent && base[from].c > 0.0 { base[from].c } else { base[reference].c };
    let ref_comp = matched[reference - lo];
    for i in lo..=hi {
        let c = matched[i - lo];
        if c.is_nan() || c <= 0.0 {
            continue;
        }
        let ratio = c / ref_comp;
        out.changes[i] = (ratio - 1.0) * 100.0;
        out.prices[i] = ref_base * ratio;
    }
    out.reference = Some(reference);
    out
}

/// The series `sym`'s answer asked as `ctx` is for, if it still wants it.
fn wanted<'a>(m: &'a mut Model, cell: CellId, sym: &str, ctx: u64, iv: &str) -> Option<&'a mut CompareSeries> {
    let c: &mut Cell = m.cell_mut(cell)?;
    if c.interval != iv {
        return None;
    }
    c.compares.iter_mut().find(|cs| cs.symbol == sym && cs.ctx == ctx)
}

/// The first page, then the stream, with the latest page asked for again after
/// every break.
async fn follow(post: Post, feed: Arc<dyn market::Feed>, cell: CellId, sym: String, iv: String, ctx: u64) {
    let got = feed.klines(&sym, &iv, 0, PAGE).await;
    let failed = got.is_err();
    {
        let (s, v) = (sym.clone(), iv.clone());
        post_stream(&post, "", Some(cell), move |m| {
            let Some(cs) = wanted(m, cell, &s, ctx, &v) else { return };
            cs.loading = false;
            match got {
                Err(e) => {
                    cs.err = shorten(&err_text(&e), 120);
                    cs.ctx = 0;
                    cs.tasks.clear();
                }
                Ok(bars) => {
                    let short = bars.len() < PAGE;
                    if cs.bars.is_empty() || bars.is_empty() || bars[0].t > cs.bars[cs.bars.len() - 1].t {
                        cs.bars = bars;
                        cs.at_start = short;
                    } else {
                        merge(&mut cs.bars, &bars);
                        if short && bars[0].t <= cs.bars[0].t {
                            cs.at_start = true;
                        }
                    }
                    cs.err.clear();
                }
            }
            if let Some(c) = m.cell_mut(cell) {
                c.legend_revision += 1;
            }
        });
    }
    if failed {
        return;
    }
    let mut pause = Duration::from_secs(1);
    loop {
        let mut heard = false;
        {
            let mut on_bar = |bar: Bar, _closed: bool, _event: i64| {
                heard = true;
                let (s, v) = (sym.clone(), iv.clone());
                post_stream(&post, "", Some(cell), move |m| {
                    if let Some(cs) = wanted(m, cell, &s, ctx, &v) {
                        merge(&mut cs.bars, &[bar]);
                    }
                });
            };
            // a stream only ends with an error: it is followed again
            let _ = feed.stream(&sym, &iv, &mut on_bar).await;
        }
        if heard {
            pause = Duration::from_secs(1);
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_secs(30));
        if let Ok(got) = feed.klines(&sym, &iv, 0, PAGE).await
            && !got.is_empty()
        {
            let (s, v) = (sym.clone(), iv.clone());
            post_stream(&post, "", Some(cell), move |m| {
                let Some(cs) = wanted(m, cell, &s, ctx, &v) else { return };
                if cs.bars.is_empty() || got[0].t > cs.bars[cs.bars.len() - 1].t {
                    cs.at_start = got.len() < PAGE;
                    cs.bars = got;
                } else {
                    merge(&mut cs.bars, &got);
                }
            });
        }
    }
}

fn next_ctx() -> u64 {
    static CTX: AtomicU64 = AtomicU64::new(1);
    CTX.fetch_add(1, Ordering::Relaxed)
}

impl Model {
    pub fn has_compare(&self, sym: &str) -> bool {
        self.c().is_some_and(|c| c.compares.iter().any(|cs| cs.symbol == sym))
    }

    fn next_compare_color(&self) -> Color {
        let Some(c) = self.c() else { return Color::hex(COMPARE_COLORS[0]) };
        COMPARE_COLORS
            .iter()
            .map(|h| Color::hex(h))
            .find(|&color| !c.compares.iter().any(|cs| cs.color() == color))
            .unwrap_or_else(|| Color::hex(COMPARE_COLORS[c.compares.len() % COMPARE_COLORS.len()]))
    }

    fn compare_bar_feed(&mut self, sym: &str) -> Arc<dyn market::Feed> {
        match &self.compare_feed {
            Some(f) => f(sym),
            None => self.bar_feed(sym),
        }
    }

    /// Overlays `sym` on the chart, a linear scale switched to percent so that
    /// the moves compare.
    pub fn add_compare(&mut self, sym: &str) {
        if sym.is_empty() || self.has_compare(sym) || self.c().is_none_or(|c| c.symbol == sym) {
            return;
        }
        let color = self.next_compare_color();
        let percent = self.set.chart.scale.is_empty();
        if percent {
            self.set.chart.scale = "percent".into();
        }
        let Some(c) = self.c_mut() else { return };
        c.compares.push(CompareSeries { symbol: sym.into(), color: color.into(), ..Default::default() });
        if percent {
            c.compare_auto_pct = true;
            c.scale = Prices::default();
        }
        self.fetch_compare(sym);
        self.save();
        self.publish_ui();
    }

    pub fn remove_compare(&mut self, sym: &str) {
        let Some(c) = self.c_mut() else { return };
        let before = c.compares.len();
        c.compares.retain(|cs| cs.symbol != sym);
        if c.compares.len() == before {
            return;
        }
        self.restore_compare_scale();
        self.save();
        self.publish_ui();
    }

    /// Hides or shows `sym` on the chart.
    pub fn toggle_compare(&mut self, sym: &str) {
        let Some(cs) = self.c_mut().and_then(|c| c.compares.iter_mut().find(|cs| cs.symbol == sym)) else { return };
        cs.hidden = !cs.hidden;
        self.save();
        self.publish_ui();
    }

    pub fn stop_compares(&mut self) {
        if let Some(c) = self.c_mut() {
            for cs in &mut c.compares {
                cs.tasks.clear();
                (cs.ctx, cs.loading, cs.older) = (0, false, false);
            }
        }
    }

    /// Asks for the comparisons not loaded for the chart's bar size, or whose
    /// stream is stopped.
    pub fn load_compares(&mut self) {
        let Some(c) = self.c_mut() else { return };
        let iv = c.interval.clone();
        let mut want = Vec::new();
        for cs in &mut c.compares {
            if cs.interval != iv {
                cs.bars.clear();
                (cs.at_start, cs.older, cs.older_failed) = (false, false, 0);
            }
            if cs.bars.is_empty() || cs.interval != iv || cs.ctx == 0 {
                want.push(cs.symbol.clone());
            }
        }
        for sym in want {
            self.fetch_compare(&sym);
        }
    }

    fn fetch_compare(&mut self, sym: &str) {
        let Some(c) = self.c() else { return };
        let (cell, iv) = (c.id, c.interval.clone());
        let feed = self.compare_bar_feed(sym);
        if !self.infos.contains_key(sym) {
            self.lookup(vec![sym.to_string()]).detach();
        }
        let ctx = next_ctx();
        let task = self.spawn(follow(self.post(), feed, cell, sym.to_string(), iv.clone(), ctx));
        let Some(cs) = self.c_mut().and_then(|c| c.compares.iter_mut().find(|cs| cs.symbol == sym)) else { return };
        if cs.interval != iv {
            (cs.at_start, cs.older_failed) = (false, 0);
        }
        cs.ctx = ctx;
        cs.loading = cs.bars.is_empty();
        cs.older = false;
        cs.err.clear();
        cs.interval = iv;
        cs.tasks = vec![task];
    }

    /// Asks for earlier bars of the comparisons that start after the chart's.
    pub fn load_older_compares(&mut self) {
        let now = self.now();
        let Some(c) = self.c() else { return };
        let Some(first) = c.bars.first().map(|b| b.t) else { return };
        let (cell, iv) = (c.id, c.interval.clone());
        let want: Vec<(String, i64, u64)> = c
            .compares
            .iter()
            .filter(|cs| {
                !cs.loading
                    && !cs.older
                    && !cs.at_start
                    && cs.bars.first().is_some_and(|b| first < b.t)
                    && (cs.interval.is_empty() || cs.interval == iv)
                    && (cs.older_failed == 0 || now - cs.older_failed >= 15_000)
            })
            .map(|cs| (cs.symbol.clone(), cs.bars[0].t - 1, cs.ctx))
            .collect();
        for (sym, end, mut ctx) in want {
            if ctx == 0 {
                ctx = next_ctx();
            }
            let feed = self.compare_bar_feed(&sym);
            let post = self.post();
            let (s, v) = (sym.clone(), iv.clone());
            let task = self.spawn(async move {
                let got = feed.klines(&s, &v, end, PAGE).await;
                let sym = s.clone();
                post_stream(&post, "", Some(cell), move |m| {
                    let now = m.now();
                    let Some(cs) = wanted(m, cell, &sym, ctx, &v) else { return };
                    cs.older = false;
                    match got {
                        Err(_) => cs.older_failed = now,
                        Ok(got) if got.is_empty() => cs.at_start = true,
                        Ok(got) => {
                            let prev = cs.bars.first().map_or(i64::MAX, |b| b.t);
                            let short = got.len() < PAGE;
                            let mut all = got;
                            merge(&mut all, &cs.bars);
                            cs.bars = all;
                            if short || cs.bars.first().is_some_and(|b| b.t >= prev) {
                                cs.at_start = true;
                            }
                        }
                    }
                });
            });
            if let Some(cs) = self.c_mut().and_then(|c| c.compares.iter_mut().find(|cs| cs.symbol == sym)) {
                cs.ctx = ctx;
                cs.older = true;
                cs.tasks.push(task);
            }
        }
    }

    /// Turns the percent scale a comparison brought back to linear once no
    /// chart shown compares any more.
    pub fn restore_compare_scale(&mut self) {
        if self.c().is_none_or(|c| !c.compares.is_empty() || !c.compare_auto_pct) || self.set.chart.scale != "percent" {
            return;
        }
        // Keep percent while another pane shown still compares, the flag
        // handed to it.
        let shown = self.shown_cells();
        let other = self.cells().iter().take(shown).find(|c| !c.compares.is_empty()).map(|c| c.id);
        if let Some(c) = self.c_mut() {
            c.compare_auto_pct = false;
        }
        if let Some(id) = other {
            if let Some(c) = self.cell_mut(id) {
                c.compare_auto_pct = true;
            }
            return;
        }
        self.set.chart.scale.clear();
        for c in self.cells_mut() {
            c.scale = Prices::default();
            c.scale_mode.clear();
        }
    }

    /// The name the legend shows for a compared market.
    pub fn compare_display_name(&self, sym: &str) -> String {
        let (base, quote) = self.names(sym);
        let mut name = base + &suffix(&quote);
        let tag = exchange_tag(sym);
        if !tag.is_empty() {
            name = name + " · " + tag;
        }
        if market::is_perp(sym) {
            name = name + " " + &self.perp_kind(sym);
        }
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closes(t0: i64, c: &[f64]) -> Vec<Bar> {
        c.iter().enumerate().map(|(i, &c)| Bar { t: t0 + i as i64 * 10, c, ..Default::default() }).collect()
    }

    #[test]
    fn comparisons_count_from_the_first_bar_in_sight() {
        let base = closes(0, &[100.0, 110.0, 120.0, 130.0]);
        let comp = closes(10, &[50.0, 55.0, 45.0]);
        let got = project_compare(&base, &comp, 0, 3, true);
        assert_eq!(got.reference, Some(1));
        assert!(got.changes[0].is_nan());
        assert_eq!(got.changes[1], 0.0);
        assert!((got.changes[2] - 10.0).abs() < 1e-9 && (got.changes[3] + 10.0).abs() < 1e-9);
        assert_eq!(got.prices[1], 100.0); // hung from the first bar in sight
        assert_eq!(project_compare(&base, &comp, 0, 3, false).prices[1], 110.0);
        assert!(!project_compare(&base, &[], 0, 3, true).ok());
    }

    #[test]
    fn comparing_switches_to_percent_and_back() {
        let mut m = Model::test();
        m.add_compare("ETHUSDT");
        assert_eq!(m.set.chart.scale, "percent");
        m.add_compare("ETHUSDT");
        m.add_compare("BTCUSDT");
        assert_eq!(m.c().map(|c| c.compares.len()), Some(1));
        m.toggle_compare("ETHUSDT");
        assert!(m.c().is_some_and(|c| c.compares[0].hidden));
        m.remove_compare("ETHUSDT");
        assert_eq!(m.set.chart.scale, "");
    }
}
