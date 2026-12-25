//! Older A-share bars from TDX (tdx_history.go).

use std::time::Duration;

use anyhow::Context as _;
use chrono::{NaiveTime, TimeDelta};

use crate::{
    eastmoney::Eastmoney,
    instrument::Instrument,
    interval::{local, local_ms, parse_interval},
    market::Bar,
    tdx::dial_tdx,
};

#[derive(Clone, Copy)]
pub(crate) struct TdxPeriod {
    /// Zero for days, weeks and months.
    pub step: Duration,
    pub klt: u32,
    pub lot: f64,
}

pub(crate) fn tdx_period(category: u16) -> Option<TdxPeriod> {
    let minutes = |m: u64| TdxPeriod { step: Duration::from_secs(m * 60), klt: 0, lot: 0.0 };
    let days = |klt| TdxPeriod { step: Duration::ZERO, klt, lot: 100.0 };
    Some(match category {
        8 => minutes(1),
        0 => minutes(5),
        1 => minutes(15),
        2 => minutes(30),
        3 => minutes(60),
        9 => days(101),
        5 => days(102),
        6 => days(103),
        _ => return None,
    })
}

/// The bars of `category`, `n` of its `step` made into one (`n` 0, as they
/// are).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TdxPlan {
    pub category: u16,
    pub step: Duration,
    pub n: usize,
}

pub(crate) fn tdx_plan_of(interval: &str) -> Option<TdxPlan> {
    let plan = |category, minutes: u64, n| Some(TdxPlan { category, step: Duration::from_secs(minutes * 60), n });
    match interval {
        "1m" => plan(8, 0, 0),
        "5m" => plan(0, 0, 0),
        "15m" => plan(1, 0, 0),
        "30m" => plan(2, 0, 0),
        "1h" => plan(3, 0, 0),
        "1d" => plan(9, 0, 0),
        "1w" => plan(5, 0, 0),
        "1M" => plan(6, 0, 0),
        "3m" => plan(8, 1, 3),
        "2h" => plan(3, 60, 2),
        "4h" => plan(3, 60, 4),
        "12h" => plan(3, 60, 12),
        _ => {
            let iv = parse_interval(interval).filter(|iv| iv.intraday() && iv.unit != 's')?;
            let step = Duration::from_millis(iv.ms() as u64);
            [3, 2, 1, 0, 8]
                .into_iter()
                .find(|&c| tdx_period(c).is_some_and(|p| step.as_nanos().is_multiple_of(p.step.as_nanos())))
                .map(|category| TdxPlan { category, step, n: 1 })
        }
    }
}

pub(crate) const TDX_HISTORY_SERVERS: [&str; 3] = ["110.41.147.114:7709", "124.70.199.56:7709", "180.153.18.170:7709"];

impl Eastmoney {
    pub(crate) fn has_tdx(&self) -> bool {
        !self.tdx.is_empty() || self.minute_history && self.his.is_empty() && self.push.is_empty()
    }

    pub(crate) fn tdx_servers(&self) -> Vec<&str> {
        // A test names every server it dials: none is a real one.
        #[cfg(test)]
        if self.tdx.is_empty() {
            return TEST_SERVERS.with_borrow(|s| s.iter().map(|a| &**a).collect());
        }
        if self.tdx.is_empty() { TDX_HISTORY_SERVERS.to_vec() } else { vec![&self.tdx] }
    }

    pub(crate) async fn tdx_period_klines(&self, in_: &Instrument, interval: &str, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
        let p = tdx_plan_of(interval).with_context(|| format!("tdx: no {interval} bars"))?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut last = None;
        let mut best = Vec::new();
        for address in self.tdx_servers() {
            match tdx_period_history(address, in_, p, end, limit).await {
                Err(e) => last = Some(e),
                Ok(bars) if bars.len() >= limit => return Ok(bars),
                Ok(bars) => {
                    if bars.len() > best.len() {
                        best = bars;
                    }
                }
            }
        }
        last.map_or(Ok(best), Err)
    }
}

async fn tdx_period_history(address: &str, in_: &Instrument, p: TdxPlan, end: i64, limit: usize) -> anyhow::Result<Vec<Bar>> {
    let mut c = dial_tdx(address).await?;
    let period = tdx_period(p.category).context("tdx: no period")?;
    let (mut rows, mut before) = (limit, end);
    let mut starts = Vec::new();
    if p.n > 0 {
        starts = in_.starts(p.step, p.n);
        let step = period.step.as_secs();
        let per = (p.step.as_secs() * p.n as u64 / step).min(u64::from(in_.minutes()) / (step / 60));
        rows = limit.saturating_add(1).saturating_mul(per.max(1) as usize);
        if let (true, Some(&first)) = (end > 0, starts.first()) {
            let loc = in_.clock();
            let day = local(loc, end).date_naive();
            let midnight = local_ms(loc, day.and_time(NaiveTime::MIN));
            let next = local_ms(loc, (day + TimeDelta::days(1)).and_time(NaiveTime::MIN));
            before = next + first.as_millis() as i64 - 1;
            if let Some(at) = starts.iter().map(|s| midnight + s.as_millis() as i64).find(|&at| at > end) {
                before = at - 1;
            }
        }
    }
    let mut bars = c.history(in_, p.category, before, rows).await?;
    if p.n > 0 {
        bars = in_.group(&bars, &starts);
    }
    if end > 0 {
        bars.retain(|b| b.t <= end);
    }
    if in_.index {
        // TDX's index volume is turnover divided by 100, not shares.
        bars.iter_mut().for_each(|b| b.v = 0.0);
    } else if period.lot > 0.0 {
        // Calendar volumes are lots; intraday volumes already are shares.
        bars.iter_mut().for_each(|b| b.v *= period.lot);
    }
    bars.drain(..bars.len().saturating_sub(limit));
    Ok(bars)
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_SERVERS: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
}
