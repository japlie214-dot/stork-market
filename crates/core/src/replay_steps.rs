//! replay_steps.go: stepping a replay by bars smaller than the chart's, the
//! chart's bar forming as they come. The paper account trades through them, so
//! an order can fill inside an hour.

use std::{sync::Arc, time::Duration};

use rb_lang::{t, tf};
use rb_market::{self as market, Bar};

use crate::{chart::interval_of, model::Model, replay::ReplayState};

pub const REPLAY_STEPS: [&str; 6] = ["1m", "5m", "15m", "1h", "4h", "1d"];
/// How many pages of a thousand smaller bars are asked for from the cut on.
pub const REPLAY_STEP_PAGES: usize = 5;

impl ReplayState {
    /// Whether it steps by bars smaller than the chart's.
    pub fn subbed(&self) -> bool {
        !self.sub.is_empty()
    }

    /// The chart's bar holding sub-bar `i`.
    pub fn bucket(&self, i: usize) -> usize {
        let at = self.sub[i].t;
        self.full.partition_point(|b| b.t <= at).saturating_sub(1)
    }

    /// The chart's bar `b` as made by its sub-bars up to `i`.
    pub fn developing(&self, b: usize, i: usize) -> Bar {
        let j = self.sub.partition_point(|s| s.t < self.full[b].t);
        let first = self.sub[j];
        let mut out = Bar { t: self.full[b].t, o: first.o, h: first.h, l: first.l, c: self.sub[i].c, ..Default::default() };
        for s in &self.sub[j..=i] {
            out.h = rb_lang::go::max(out.h, s.h);
            out.l = rb_lang::go::min(out.l, s.l);
            out.v += s.v;
        }
        out
    }

    /// The furthest back it may step: see [`ReplayState::first_sub`].
    pub fn first_cut(&self) -> usize {
        let lock = self.sim.locked_at();
        if lock == 0 {
            return 0;
        }
        self.full.partition_point(|b| b.t <= lock).saturating_sub(1)
    }

    /// The sub-bar the paper account last acted at.
    pub fn first_sub(&self) -> usize {
        let lock = self.sim.locked_at();
        self.sub.partition_point(|s| s.t <= lock).saturating_sub(1)
    }

    pub fn at_end(&self) -> bool {
        if self.subbed() { self.sub_cut + 1 >= self.sub.len() } else { self.cut + 1 >= self.full.len() }
    }

    pub fn at_start(&self) -> bool {
        if self.subbed() { self.sub_cut <= self.first_sub() } else { self.cut <= self.first_cut() }
    }
}

impl Model {
    /// The bar sizes the chart's replay may step by.
    pub fn step_options(&self) -> Vec<&'static str> {
        let ms = self.interval_ms();
        REPLAY_STEPS.into_iter().filter(|k| interval_of(k).is_some_and(|iv| iv.ms < ms)).collect()
    }

    /// Shows the chart's bars up to the one sub-bar `sub_cut` is in, that one
    /// as far as it has formed.
    pub(crate) fn show_sub(&mut self) {
        let Some(c) = self.c_mut() else { return };
        let r = &mut c.replay;
        let b = r.bucket(r.sub_cut);
        let dev = r.developing(b, r.sub_cut);
        if c.bars.len() == b + 1 && r.cut == b {
            Arc::make_mut(&mut c.bars)[b] = dev;
        } else {
            let mut bars = r.full[..b].to_vec();
            bars.push(dev);
            c.bars = Arc::new(bars);
        }
        r.cut = b;
    }

    /// Has the replay step by bars of `key`, "" for the chart's.
    pub fn set_replay_step(&mut self, key: &str) {
        let Some(c) = self.c_mut() else { return };
        let r = &mut c.replay;
        (r.step_menu, r.playing) = (false, false);
        if r.restoring() || key == r.step && (key.is_empty() || r.subbed() || r.stepping) {
            return;
        }
        self.leave_sub_steps();
        if let Some(c) = self.c_mut() {
            c.replay.step = key.into();
        }
        if !key.is_empty() {
            self.load_sub_steps();
        }
        self.sync_replays();
    }

    /// Steps by the chart's bars again, the one forming shown whole, the paper
    /// account trading through the rest of it first.
    fn leave_sub_steps(&mut self) {
        let Some(c) = self.c_mut() else { return };
        let r = &mut c.replay;
        r.step_gen += 1;
        r.stepping = false;
        if !r.subbed() {
            return;
        }
        let b = r.bucket(r.sub_cut);
        let mut i = r.sub_cut + 1;
        while i < r.sub.len() && r.bucket(i) == b {
            r.sim.on_bar("", &r.sub[i]);
            i += 1;
        }
        (r.sub, r.sub_cut, r.cut) = (Vec::new(), 0, b);
        c.bars = Arc::new(r.full[..=b].to_vec());
    }

    /// Asks for the step's bars from the cut's bar on.
    pub(crate) fn load_sub_steps(&mut self) {
        let chart_ms = self.interval_ms();
        let Some(c) = self.c_mut() else { return };
        let r = &mut c.replay;
        let Some(iv) = interval_of(&r.step) else { return };
        if !r.active {
            return;
        }
        r.step_gen += 1;
        r.stepping = true;
        let (step_gen, key) = (r.step_gen, r.step.clone());
        let from = r.full[r.cut].t;
        let until = r.full[r.full.len() - 1].t + chart_ms;
        let (cell, sym) = (c.id, c.symbol.clone());
        let feed = self.bar_feed(&sym);
        let post = self.post();
        self.spawn(async move {
            let sub = tokio::time::timeout(Duration::from_secs(60), step_bars(feed, &sym, &key, iv.ms, from, until)).await.unwrap_or_default();
            post.post(move |m| {
                m.on(cell, |m| {
                    if m.c().is_some_and(|c| c.replay.active && c.replay.step_gen == step_gen) {
                        m.start_sub_steps(sub, from);
                    }
                });
            });
        })
        .detach();
    }

    /// Steps the replay by `sub`, the bars asked for from the cut's bar, which
    /// opened at `from`. With none for that bar, it keeps to the chart's bars
    /// and says so.
    pub fn start_sub_steps(&mut self, sub: Vec<Bar>, from: i64) {
        let Some(c) = self.c_mut() else { return };
        let r = &mut c.replay;
        r.stepping = false;
        let at = r.cut;
        if r.full[at].t != from || sub.is_empty() || r.full.get(at + 1).is_some_and(|n| sub[0].t >= n.t) {
            let name = interval_of(&r.step).map(|iv| iv.name()).unwrap_or_default();
            r.step.clear();
            self.replay_notify(&tf!("取不到这段时间的%s K 线，仍按图表周期回放", name));
            return;
        }
        r.sub_cut = match r.full.get(at + 1) {
            Some(n) => sub.partition_point(|s| s.t < n.t).saturating_sub(1),
            None => sub.len() - 1,
        };
        r.sub = sub;
        self.show_sub();
        self.sync_replays();
    }

    /// What the step's button reads.
    pub fn replay_step_text(&self) -> String {
        let Some(r) = self.c().map(|c| &c.replay) else { return String::new() };
        if r.stepping {
            return "…".into();
        }
        interval_of(&r.step).map_or_else(|| t("逐根"), |iv| iv.name())
    }
}

/// `sym`'s bars of `key` opening in [from, until), paged forward.
pub async fn step_bars(feed: Arc<dyn market::Feed>, sym: &str, key: &str, ms: i64, from: i64, until: i64) -> Vec<Bar> {
    let mut out = Vec::new();
    let mut start = from;
    for _ in 0..REPLAY_STEP_PAGES {
        if start >= until {
            break;
        }
        let Ok(mut got) = feed.klines(sym, key, start + 1000 * ms - 1, 1000).await else { break };
        got.retain(|b| b.t >= start && b.t < until);
        let Some(last) = got.last().map(|b| b.t) else { break };
        out.append(&mut got);
        start = last + ms;
    }
    out
}
