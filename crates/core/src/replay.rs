//! replay.go: the bar replay: the chart cut at a bar of the past and stepped
//! on. Owner: replay and paper.
//!
//! The live bars keep coming meanwhile, kept behind the cut and not shown.

use std::sync::Arc;

use rb_lang::t;
use rb_market::Bar;

use crate::{
    app::{FULL_PAGE_BARS, post_stream},
    cell::{Cell, CellId, DRAG_NONE, new_page},
    chart::{Prices, interval_of},
    intraday_period::INTRADAY_KEY,
    model::Model,
    paper::{PaperAccount, new_paper_account},
};

pub const REPLAY_SPEEDS: [f64; 5] = [0.5, 1.0, 2.0, 5.0, 10.0];

/// A chart's replay. `picking` and `active` go together while a new bar is
/// picked during a replay, whose cut stays till one is.
#[derive(Debug, Clone, Default)]
pub struct ReplayState {
    /// The next click on the chart picks the bar to cut at.
    pub picking: bool,
    /// The chart shows `full` up to `cut`.
    pub active: bool,
    /// Stepping on by itself, at speed.
    pub playing: bool,
    /// Every bar: the live ones go on here.
    pub full: Arc<Vec<Bar>>,
    /// The newest bar shown, in full.
    pub cut: usize,
    /// When playing steps next, Unix ms.
    pub next: i64,
    /// The menu of speeds is open.
    pub menu: bool,
    /// Paper trading in the replay, at the prices it shows.
    pub sim: PaperAccount,
    /// The bar size it steps by, "" for the chart's; `sub` are those bars
    /// from the cut's on, once they came, `sub_cut` the newest shown.
    /// `stepping` while they are asked for; `step_gen` tells the answer for
    /// the asking now from an older one.
    pub step: String,
    pub sub: Vec<Bar>,
    pub sub_cut: usize,
    pub stepping: bool,
    pub step_gen: u64,
    pub step_menu: bool,
    /// While the bars of a timeframe switched to are on their way, where the
    /// replay had got to, to cut them there once they come.
    pub pending: Option<Arc<ReplayPending>>,
    /// The chart of the same market whose replay this one follows, `None` for
    /// a replay of its own (sync_replays); `blind`, following, that its bars
    /// do not reach back to the lead's time, so it shows none.
    pub lead: Option<CellId>,
    pub blind: bool,
}

/// A replay carried to another timeframe: the time it had got to, and the
/// bars it stepped by, to form the new bar that time falls inside of.
#[derive(Debug, Clone, Default)]
pub struct ReplayPending {
    /// The end of the newest bar shown, exclusive.
    pub at: i64,
    /// The bars it stepped by, those after `at` too.
    pub bars: Vec<Bar>,
    /// Their size.
    pub step: String,
}

impl ReplayState {
    /// Whether the replay waits for the bars of a timeframe switched to; it
    /// shows none and steps nowhere meanwhile.
    pub fn restoring(&self) -> bool {
        self.pending.is_some()
    }
}

/// Bars asked for behind a replay's cut.
pub const REPLAY_HISTORY_BARS: usize = 20 * crate::app::FULL_PAGE_BARS;

impl Cell {
    /// The cell's bars as the market has them: behind the cut in a replay.
    pub fn live(&self) -> &Arc<Vec<Bar>> {
        if self.replay.active { &self.replay.full } else { &self.bars }
    }
}

impl Model {
    /// The replay's bars a second, as last picked.
    pub fn replay_rate(&self) -> f64 {
        if self.set.replay_speed > 0.0 { self.set.replay_speed } else { 1.0 }
    }

    pub(crate) fn replay_notify(&mut self, text: &str) {
        self.say(text);
    }

    /// Shows every bar, a replay's too, for a click to pick the one to cut at.
    pub fn start_picking(&mut self) {
        self.draw.tool.clear();
        self.draw.text_menu = false;
        if let Some(c) = self.c_mut()
            && c.live().len() >= 2
            && !c.replay.restoring()
        {
            c.ruler = Default::default();
            c.draw.creating = None;
            (c.replay.picking, c.replay.playing, c.replay.menu) = (true, false, false);
            if c.replay.active {
                // the bars past the cut come back to pick from, those in sight staying
                c.view.offset -= (c.replay.full.len() - 1 - c.replay.cut) as f32;
                c.bars = c.replay.full.clone();
            }
            c.repaint_data();
        }
        self.publish_ui();
    }

    /// Goes back to the replay as it was, or to none.
    pub fn cancel_picking(&mut self) {
        let mut subbed = false;
        if let Some(c) = self.c_mut() {
            c.replay.picking = false;
            if c.replay.active {
                c.bars = Arc::new(c.replay.full[..=c.replay.cut].to_vec());
                c.view.offset += (c.replay.full.len() - 1 - c.replay.cut) as f32;
                subbed = c.replay.subbed();
            }
            c.repaint_data();
        }
        if subbed {
            self.show_sub();
        }
        self.publish_ui();
    }

    /// Starts the replay at bar `i` of those shown, a bar before the newest at
    /// most, so that there is one to step to.
    pub fn cut_at(&mut self, i: usize) {
        let (initial, leverage) = (self.set.paper.acct.initial, self.set.paper.acct.leverage);
        let home = self.home();
        let mut load = false;
        if let Some(c) = self.c_mut() {
            let starting = !c.replay.active;
            if starting {
                c.replay.full = c.bars.clone();
            }
            if c.replay.full.len() >= 2 {
                let r = &mut c.replay;
                if starting {
                    r.sim = new_paper_account(initial, leverage);
                }
                (r.sub, r.sub_cut, r.stepping) = (Vec::new(), 0, false);
                r.step_gen += 1;
                r.cut = i.min(r.full.len() - 2);
                (r.active, r.picking, r.playing) = (true, false, false);
                c.bars = Arc::new(r.full[..=r.cut].to_vec());
                c.feed_page = None;
                r.sim.mark("", r.full[r.cut].c);
                load = !r.step.is_empty();
                c.view.offset = home;
                c.scale = Prices::default();
                for pv in c.pane_views.values_mut() {
                    pv.scale = Prices::default();
                }
                c.draw.creating = None;
            }
        }
        if load {
            self.load_sub_steps();
        }
        self.sync_replays();
        if let Some(c) = self.c_mut() {
            c.repaint_data();
        }
        self.publish_ui();
    }

    /// The replay kept on switching to bars of `iv`: its paper account, its
    /// step while still smaller than `iv`, and where it had got to.
    pub fn carried_replay(&mut self, iv: &str) -> ReplayState {
        let p = self.replay_point();
        let Some(c) = self.c() else { return ReplayState::default() };
        let r = &c.replay;
        let step = match (interval_of(&r.step), interval_of(iv)) {
            (Some(s), Some(to)) if s.ms < to.ms => r.step.clone(),
            (Some(_), None) => r.step.clone(),
            _ => String::new(),
        };
        ReplayState { active: true, sim: r.sim.clone(), step, step_gen: r.step_gen + 1, pending: p, ..Default::default() }
    }

    /// Where the replay has got to, for another timeframe of its market to be
    /// cut at.
    pub fn replay_point(&self) -> Option<Arc<ReplayPending>> {
        let c = self.c()?;
        let r = &c.replay;
        if r.pending.is_some() {
            return r.pending.clone();
        }
        let mut p = ReplayPending { at: self.replay_end_at(), bars: r.full.to_vec(), step: c.interval.clone() };
        if r.subbed() {
            // the chart's bars up to the smaller ones
            let first = r.full.partition_point(|b| b.t < r.sub[0].t);
            p.bars = r.full[..first].iter().chain(&r.sub).copied().collect();
            p.step = r.step.clone();
        }
        if p.step == INTRADAY_KEY {
            p.step = "1m".into();
        }
        Some(Arc::new(p))
    }

    /// Has every chart of the layout showing the market of a chart replaying
    /// follow its replay; a chart no longer showing it, or whose lead has
    /// ended, goes back to its bars. Charts of other markets keep to
    /// themselves.
    pub fn sync_replays(&mut self) {
        let shown = self.visible_cells();
        let mut leads: Vec<(String, CellId)> = Vec::new();
        for &id in &shown {
            if let Some(c) = self.cell(id)
                && c.replay.active
                && c.replay.lead.is_none()
                && !leads.iter().any(|(s, _)| *s == c.symbol)
            {
                leads.push((c.symbol.clone(), id));
            }
        }
        let points: Vec<_> = leads.iter().map(|&(_, id)| self.on(id, |m| m.replay_point()).flatten()).collect();
        let cells: Vec<_> = self.all_cells().map(|c| (c.id, c.symbol.clone())).collect();
        for (id, sym) in cells {
            let found = leads.iter().position(|(s, _)| *s == sym).filter(|&i| leads[i].1 != id && shown.contains(&id));
            let Some(c) = self.cell(id) else { continue };
            if c.replay.lead.is_none() && (c.replay.active || c.replay.picking) {
                continue; // a replay of its own
            }
            let following = c.replay.lead.is_some();
            match found {
                Some(i) => {
                    let (lead, p) = (leads[i].1, points[i].clone());
                    self.on(id, |m| m.follow_replay(lead, p));
                }
                None if following => {
                    self.on(id, |m| m.leave_replay());
                }
                None => {}
            }
        }
    }

    /// Cuts the chart where `lead`'s replay has got to.
    fn follow_replay(&mut self, lead: CellId, p: Option<Arc<ReplayPending>>) {
        let Some(c) = self.c_mut() else { return };
        let fresh = c.replay.lead != Some(lead);
        if fresh {
            c.replay = ReplayState { active: true, full: c.bars.clone(), lead: Some(lead), ..Default::default() };
            c.feed_page = None;
            c.draw.creating = None;
            c.drag = DRAG_NONE;
        }
        let (v, sc) = (c.view, c.scale);
        c.replay.pending = p;
        self.restore_replay();
        if let Some(c) = self.c_mut() {
            if !fresh {
                (c.view, c.scale) = (v, sc);
            }
            c.repaint_data();
        }
    }

    /// Takes the bars just come for a timeframe switched to as the replay's.
    pub fn resume_replay(&mut self) {
        if let Some(c) = self.c_mut()
            && c.replay.restoring()
        {
            c.replay.full = std::mem::take(&mut c.bars);
            c.feed_page = None;
            self.restore_replay();
        }
    }

    /// Cuts the bars of a timeframe switched to where the replay had got to,
    /// once they reach back that far. A market whose bars do not reach back
    /// ends the replay and says so.
    pub fn restore_replay(&mut self) {
        let iv_ms = self.interval_ms();
        let home = self.home();
        let Some(c) = self.c() else { return };
        let r = &c.replay;
        let Some(p) = r.pending.clone() else { return };
        if r.full.is_empty() || c.older {
            return;
        }
        let mut i = r.full.partition_point(|b| b.t < p.at) as i64 - 1;
        let mut sub = Vec::new();
        let mut sub_cut = 0;
        if i >= 0 {
            let at = i as usize;
            let next = r.full.get(at + 1).map_or(i64::MAX, |b| b.t);
            let from = p.bars.partition_point(|b| b.t < r.full[at].t);
            let after = p.bars.partition_point(|b| b.t < p.at);
            let finer = interval_of(&p.step).is_some_and(|s| s.ms < iv_ms);
            if after == p.bars.len() || p.bars[after].t >= next {
                // bar i had ended
            } else if finer && after > from {
                sub = p.bars[from..].to_vec();
                sub_cut = after - 1 - from;
            } else {
                i -= 1;
            }
        }
        if i < 0 && !c.at_start && r.full.len() < REPLAY_HISTORY_BARS {
            self.replay_older();
            return;
        }
        let (short, lead, blind) = (r.full.len() < 2, r.lead, r.blind);
        if i < 0 || short {
            if lead.is_some() {
                // following, it shows none of its bars rather than those after
                // the replay's time
                if !blind {
                    self.replay_notify(&t("这个周期取不到回放到的那段 K 线，同步回放时不显示"));
                }
                if let Some(c) = self.c_mut() {
                    (c.replay.pending, c.replay.blind) = (None, true);
                    c.bars = Default::default();
                }
                return;
            }
            self.replay_notify(&t("这个周期取不到回放到的那段 K 线，已退出回放"));
            self.exit_replay();
            return;
        }
        let mut load = false;
        let subbed = !sub.is_empty();
        if let Some(c) = self.c_mut() {
            let r = &mut c.replay;
            r.pending = None;
            (r.cut, r.blind) = (i as usize, false);
            (r.sub, r.sub_cut) = (sub, sub_cut);
            c.bars = Arc::new(r.full[..=r.cut].to_vec());
            if subbed && r.lead.is_none() {
                // one following steps by nothing: its lead's steps cut it
                r.step = p.step.clone();
            }
        }
        if subbed {
            self.show_sub();
        }
        if let Some(c) = self.c_mut() {
            if let Some(last) = c.bars.last().map(|b| b.c) {
                c.replay.sim.mark("", last);
            }
            c.view.offset = home;
            c.scale = Prices::default();
            for pv in c.pane_views.values_mut() {
                pv.scale = Prices::default();
            }
            load = !c.replay.step.is_empty() && !subbed;
        }
        if load {
            self.load_sub_steps();
        }
        if lead.is_none() {
            // the charts following go along
            self.sync_replays();
        }
    }

    /// Asks for the page before the bars of a timeframe switched to, which do
    /// not reach back to where the replay had got to.
    fn replay_older(&mut self) {
        let Some(c) = self.c_mut() else { return };
        c.older = true;
        c.bars = Default::default();
        let (cell, generation, sym, iv, end) = (c.id, c.r#gen, c.symbol.clone(), c.interval.clone(), c.replay.full[0].t - 1);
        let feed = self.bar_feed(&sym);
        let post = self.post();
        let task = self.spawn(async move {
            let got = feed.klines(&sym, &iv, end, FULL_PAGE_BARS).await;
            post_stream(&post, &sym, Some(cell), move |m| {
                if m.cell(cell).is_none_or(|c| c.r#gen != generation) {
                    return;
                }
                m.on(cell, |m| m.replay_older_came(got));
            });
        });
        if let Some(c) = self.c_mut() {
            c.older_task = task;
        }
    }

    /// Puts the page before the bars in front of them.
    pub fn replay_older_came(&mut self, got: anyhow::Result<Vec<Bar>>) {
        let Some(c) = self.c_mut() else { return };
        c.older = false;
        if !c.replay.restoring() {
            return; // left meanwhile
        }
        let Ok(mut got) = got else {
            self.replay_notify(&t("这个周期取不到回放到的那段 K 线，已退出回放"));
            self.exit_replay();
            return;
        };
        c.at_start = got.len() < FULL_PAGE_BARS;
        let first = c.replay.full[0].t;
        got.truncate(got.partition_point(|b| b.t < first));
        if got.is_empty() {
            c.at_start = true;
        }
        got.extend_from_slice(&c.replay.full);
        c.replay.full = Arc::new(got);
        c.feed_page = Some(new_page(c.replay.full.clone()));
        self.restore_replay();
    }

    /// The time of the replay's price now: the newest bar's open, or the newest
    /// smaller one's.
    pub fn replay_at(&self) -> i64 {
        let Some(r) = self.c().map(|c| &c.replay) else { return 0 };
        if !r.active || r.cut >= r.full.len() {
            0
        } else if r.subbed() {
            r.sub[r.sub_cut].t
        } else {
            r.full[r.cut].t
        }
    }

    /// The exclusive end of the current replay bar.
    pub fn replay_end_at(&self) -> i64 {
        let Some(r) = self.c().map(|c| &c.replay) else { return 0 };
        if !r.active || r.cut >= r.full.len() {
            return 0;
        }
        let (bars, i) = if r.subbed() { (&r.sub[..], r.sub_cut) } else { (&r.full[..], r.cut) };
        match bars.get(i + 1) {
            Some(next) => next.t,
            None if i > 0 => bars[i].t + (bars[i].t - bars[i - 1].t),
            None => bars[i].t + 1,
        }
    }

    /// Shows `by` bars more, or fewer for a negative `by`; false where there
    /// are none. The paper account trades through each bar stepped to.
    pub fn replay_step(&mut self, by: i64) -> bool {
        if let Some(lead) = self.c().and_then(|c| c.replay.lead) {
            // a chart following steps the replay it follows
            return self
                .on(lead, |m| {
                    if let Some(c) = m.c_mut() {
                        c.replay.playing = false;
                    }
                    m.replay_step(by)
                })
                .unwrap_or(false);
        }
        let moved = self.step_one(by);
        self.sync_replays();
        if let Some(c) = self.c_mut() {
            c.repaint_data();
        }
        self.publish_ui();
        moved
    }

    fn step_one(&mut self, by: i64) -> bool {
        let Some(c) = self.c_mut() else { return false };
        let r = &mut c.replay;
        if !r.active || r.stepping || r.restoring() {
            return false;
        }
        if r.subbed() {
            let i = (r.sub_cut as i64 + by).max(r.first_sub() as i64).min(r.sub.len() as i64 - 1) as usize;
            if i == r.sub_cut {
                return false;
            }
            for k in (r.sub_cut + 1).min(i + 1)..=i {
                r.sim.on_bar("", &r.sub[k]);
            }
            r.sub_cut = i;
            self.show_sub();
            return true;
        }
        let cut = (r.cut as i64 + by).max(r.first_cut() as i64).min(r.full.len() as i64 - 1) as usize;
        if cut == r.cut {
            return false;
        }
        if cut > r.cut {
            for k in r.cut + 1..=cut {
                r.sim.on_bar("", &r.full[k]);
            }
            Arc::make_mut(&mut c.bars).extend_from_slice(&r.full[r.cut + 1..=cut]);
        } else {
            Arc::make_mut(&mut c.bars).truncate(cut + 1);
        }
        r.cut = cut;
        true
    }

    /// Shows the market as it is now, on the charts following the replay too.
    /// On one of those it leaves the replay it follows.
    pub fn exit_replay(&mut self) {
        if let Some(lead) = self.c().and_then(|c| c.replay.lead) {
            self.on(lead, |m| m.exit_replay());
            return;
        }
        self.leave_replay();
        self.sync_replays();
        self.publish_ui();
    }

    /// Ends the chart's replay, or its following one.
    pub fn leave_replay(&mut self) {
        let home = self.home();
        if let Some(c) = self.c_mut() {
            if c.replay.active {
                c.bars = c.replay.full.clone();
                c.view.offset = home;
                c.scale = Prices::default();
            }
            c.replay = ReplayState::default();
            c.repaint_data();
        }
    }

    /// Plays the replay, or pauses it.
    pub fn toggle_play(&mut self) {
        let now = self.now();
        let next = now + (1000.0 / self.replay_rate()) as i64;
        if let Some(c) = self.c_mut() {
            let r = &mut c.replay;
            if r.playing {
                r.playing = false;
            } else if !r.at_end() && !r.restoring() {
                (r.playing, r.next) = (true, next);
            }
            c.repaint_data();
        }
        self.publish_ui();
    }

    /// Steps a playing replay on when its time comes; how long till the next
    /// step, for the window to ask for a frame then.
    pub fn play_replay(&mut self) -> Option<i64> {
        let now = self.now();
        let every = (1000.0 / self.replay_rate()) as i64;
        let (playing, next) = self.c().map(|c| (c.replay.playing, c.replay.next))?;
        if !playing {
            return None;
        }
        if now < next {
            return Some(next - now);
        }
        if !self.replay_step(1) || self.c().is_some_and(|c| c.replay.at_end()) {
            if let Some(c) = self.c_mut() {
                c.replay.playing = false;
            }
            self.replay_notify(&t("已回放到最新 K 线"));
            return None;
        }
        if let Some(c) = self.c_mut() {
            c.replay.next = now + every;
        }
        Some(every)
    }

    /// Picks the speed; a playing replay takes its next step at it.
    pub fn set_replay_speed(&mut self, speed: f64) {
        let now = self.now();
        self.set.replay_speed = speed;
        self.save();
        let next = now + (1000.0 / self.replay_rate()) as i64;
        if let Some(c) = self.c_mut() {
            c.replay.menu = false;
            if c.replay.playing {
                c.replay.next = next;
            }
        }
    }
}
