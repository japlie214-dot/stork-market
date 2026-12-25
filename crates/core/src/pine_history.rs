//! pine_history.go: the older bars a script needs when it indexes past an
//! array that more history fills.

use std::sync::Arc;

use rb_market::Bar;

use crate::{
    app::{FULL_PAGE_BARS, post_stream},
    cell::Cell,
    model::Model,
};

pub const MAX_PINE_HISTORY_PAGES: i32 = 20;

impl Cell {
    pub fn reset_pine_history(&mut self) {
        (self.pine_history_from, self.pine_history_pages, self.pine_history_stopped) = (0, 0, false);
    }
}

impl Model {
    /// First uses covered local history, then asks the feed for older bars
    /// when the cache cannot supply them.
    pub fn recover_pine_history(&mut self) {
        let renko = self.set.chart.kind == "renko";
        let Some(c) = self.c_mut() else { return };
        if c.replay.active || renko || c.loading || c.older || c.pine_history_stopped {
            return;
        }
        let Some(before) = c.bars.first().map(|b| b.t) else { return };
        if c.pine_history_from == before {
            return;
        }
        (c.pine_history_from, c.older) = (before, true);
        let (cell, generation, sym, iv) = (c.id, c.r#gen, c.symbol.clone(), c.interval.clone());
        let allow_network = c.pine_history_pages < MAX_PINE_HISTORY_PAGES;
        let feed = self.bar_feed(&sym);
        let post = self.post();
        let task = self.spawn(async move {
            let cached = feed.cached_history_before(&sym, &iv, before).await;
            let network = cached.is_empty() && allow_network;
            let got = if network { feed.klines(&sym, &iv, before - 1, FULL_PAGE_BARS).await } else { Ok(cached) };
            post_stream(&post, &sym, Some(cell), move |m| {
                if m.cell(cell).is_none_or(|c| c.r#gen != generation) {
                    return;
                }
                m.on(cell, |m| m.pine_history_came(before, network, got));
            });
        });
        if let Some(c) = self.c_mut() {
            c.older_task = task;
        }
    }

    fn pine_history_came(&mut self, before: i64, network: bool, got: anyhow::Result<Vec<Bar>>) {
        let renko = self.set.chart.kind == "renko";
        let Some(c) = self.c_mut() else { return };
        c.older = false;
        if network {
            c.pine_history_pages += 1;
        }
        if c.replay.active || renko || c.bars.first().is_none_or(|b| b.t != before) {
            return;
        }
        if network && got.as_ref().map_or(true, |g| g.len() < FULL_PAGE_BARS) {
            c.pine_history_stopped = true;
        }
        let Ok(got) = got else { return };
        if got.is_empty() {
            c.pine_history_stopped = true;
            return;
        }
        self.older_came(Ok(got));
        let Some(c) = self.c_mut() else { return };
        if c.bars.first().is_some_and(|b| b.t == before) {
            c.pine_history_stopped = true;
            return;
        }
        c.repaint_data();
    }

    /// Asks for more history when the script's last run stopped on an index
    /// past an array that older bars would fill.
    pub(crate) fn want_pine_history(&mut self, script: Option<&Arc<rb_pine::Script>>, id: i64, bars: usize) {
        if script.is_none_or(|s| s.is_strategy) {
            return;
        }
        let short = self.c().and_then(|c| c.series.get(&id)).and_then(|s| s.vm.as_ref()).and_then(|v| v.err.as_ref()).is_some_and(|e| e.array_index_out_of_bounds && e.bar + 1 == bars);
        if short {
            self.recover_pine_history();
        }
    }
}
