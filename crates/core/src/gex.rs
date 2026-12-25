//! gex.go: dealers' gamma exposure from Deribit's options. Owner: order flow.

use rb_market::deribit::DeribitOption;

pub const GEX_0DTE: usize = 0;
pub const GEX_1DTE: usize = 1;
pub const GEX_WEEK: usize = 2;
pub const GEX_MONTH: usize = 3;
pub const GEX_QUARTER: usize = 4;
pub const GEX_LATER: usize = 5;
pub const GEX_BUCKETS: usize = 6;
pub const GEX_NEAR: f64 = 0.15;
pub const GEX_BUCKET_NAMES: [&str; GEX_BUCKETS] = ["0DTE", "1DTE", "2-7DTE", "8-30", "31-90", "90+"];

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GexStrike {
    pub strike: f64,
    pub call: f64,
    pub put: f64,
    pub by: [f64; GEX_BUCKETS],
    pub net: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GexLevelKind {
    #[default]
    CallRes,
    PutSup,
    Magnet,
    /// GEX 1..4, rank says which.
    Rank,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GexLevel {
    pub kind: GexLevelKind,
    pub rank: i32,
    pub price: f64,
    pub gex: f64,
}

#[derive(Debug, Clone, Default)]
pub struct GexReport {
    pub currency: String,
    pub spot: f64,
    pub strikes: Vec<GexStrike>,
    pub levels: Vec<GexLevel>,
    pub at_price: f64,
    pub flip: f64,
    /// Unix ms.
    pub at: i64,
}

const DAY_MS: i64 = 24 * 3_600_000;

pub fn gex_bucket_of(left_ms: i64) -> usize {
    match left_ms {
        l if l < DAY_MS => GEX_0DTE,
        l if l < 2 * DAY_MS => GEX_1DTE,
        l if l <= 7 * DAY_MS => GEX_WEEK,
        l if l <= 30 * DAY_MS => GEX_MONTH,
        l if l <= 90 * DAY_MS => GEX_QUARTER,
        _ => GEX_LATER,
    }
}

/// Black–Scholes gamma with no interest: φ(d1) / (S σ √T).
pub fn bs_gamma(s: f64, k: f64, sigma: f64, t: f64) -> f64 {
    if s <= 0.0 || k <= 0.0 || sigma <= 0.0 || t <= 0.0 {
        return 0.0;
    }
    let v = sigma * t.sqrt();
    let d1 = ((s / k).ln() + v * v / 2.0) / v;
    (-d1 * d1 / 2.0).exp() / (2.0 * std::f64::consts::PI).sqrt() / (s * v)
}

/// The time until expiry in years, at least an hour.
fn years_left(o: &DeribitOption, now: i64) -> f64 {
    (o.expiry.timestamp_millis() - now).max(3_600_000) as f64 / 3_600_000.0 / (365.0 * 24.0)
}

/// The dollars dealers trade per 1% move of the price `s` to stay hedged on
/// `o`, assuming they are long the calls and short the puts: calls count
/// positive, puts negative.
pub fn option_gex(o: &DeribitOption, s: f64, now: i64) -> f64 {
    let g = bs_gamma(s, o.strike, o.iv, years_left(o, now)) * o.oi * s * s * 0.01;
    if o.call { g } else { -g }
}

/// Every option's GEX were the price at `s`.
pub fn total_gex_at(opts: &[DeribitOption], s: f64, now: i64) -> f64 {
    opts.iter().map(|o| option_gex(o, s, now)).sum()
}

/// The coin's index price as Deribit reports it, else the nearest expiry's
/// underlying.
fn gex_spot(opts: &[DeribitOption]) -> f64 {
    if let Some(o) = opts.iter().find(|o| o.index > 0.0) {
        return o.index;
    }
    let mut near: Option<&DeribitOption> = None;
    for o in opts {
        if near.is_none_or(|n| n.underlying == 0.0 || o.expiry < n.expiry) {
            near = Some(o);
        }
    }
    near.map_or(0.0, |o| o.underlying)
}

/// Sums `opts` by strike and expiry group, each at its own underlying's price,
/// and picks the levels.
pub fn build_gex(currency: &str, opts: &[DeribitOption], now: i64) -> GexReport {
    let mut r = GexReport { currency: currency.into(), spot: gex_spot(opts), at: now, ..Default::default() };
    let mut by_strike = std::collections::HashMap::new();
    for o in opts {
        let i = *by_strike.entry(o.strike.to_bits()).or_insert_with(|| {
            r.strikes.push(GexStrike { strike: o.strike, ..Default::default() });
            r.strikes.len() - 1
        });
        let st = &mut r.strikes[i];
        let g = option_gex(o, o.underlying, now);
        if o.call {
            st.call += g;
        } else {
            st.put += g;
        }
        st.by[gex_bucket_of(o.expiry.timestamp_millis() - now)] += g;
        st.net += g;
    }
    r.strikes.sort_by(|a, b| a.strike.total_cmp(&b.strike));
    r.levels = gex_levels(&r.strikes, r.spot);
    if r.spot > 0.0 {
        r.at_price = total_gex_at(opts, r.spot, now);
        r.flip = gex_flip(opts, r.spot, now);
    }
    r
}

/// Picks the call resistance (the largest call GEX above spot), the put support
/// (the largest put GEX below), the magnet (the largest positive net) and GEX
/// 1..4 (the largest net either way, not already picked).
fn gex_levels(strikes: &[GexStrike], spot: f64) -> Vec<GexLevel> {
    // A level far from the price says nothing of where it goes next: today's
    // largest positive strike may be 40% away.
    let near: Vec<GexStrike> = strikes.iter().copied().filter(|st| !((st.strike / spot - 1.0).abs() > GEX_NEAR)).collect();
    let mut out: Vec<GexLevel> = Vec::new();
    let mut taken: Vec<f64> = Vec::new();
    let mut pick = |kind, score: &dyn Fn(&GexStrike) -> f64, val: &dyn Fn(&GexStrike) -> f64| {
        let (mut best, mut best_score) = (None, 0.0);
        for st in &near {
            let sc = score(st);
            if sc > best_score {
                (best, best_score) = (Some(st), sc);
            }
        }
        if let Some(st) = best {
            out.push(GexLevel { kind, rank: 0, price: st.strike, gex: val(st) });
            taken.push(st.strike);
        }
    };
    pick(GexLevelKind::CallRes, &|st| if st.strike <= spot { 0.0 } else { st.call }, &|st| st.call);
    pick(GexLevelKind::PutSup, &|st| if st.strike >= spot { 0.0 } else { -st.put }, &|st| st.put);
    pick(GexLevelKind::Magnet, &|st| st.net, &|st| st.net);
    let mut rest: Vec<GexStrike> = near.iter().copied().filter(|st| !taken.contains(&st.strike) && st.net != 0.0).collect();
    rest.sort_by(|a, b| b.net.abs().total_cmp(&a.net.abs()));
    for (i, st) in rest.iter().take(4).enumerate() {
        out.push(GexLevel { kind: GexLevelKind::Rank, rank: i as i32 + 1, price: st.strike, gex: st.net });
    }
    out
}

/// The price within ±30% of spot nearest to it where the total GEX turns from
/// positive above to negative below, linearly between steps of 0.25%; 0 where
/// it does not.
fn gex_flip(opts: &[DeribitOption], spot: f64, now: i64) -> f64 {
    const STEPS: i32 = 240;
    const REACH: f64 = 0.30;
    let (mut prev_p, mut prev_g, mut best) = (0.0, 0.0, 0.0_f64);
    for i in 0..=STEPS {
        let p = spot * (1.0 - REACH + 2.0 * REACH * f64::from(i) / f64::from(STEPS));
        let g = total_gex_at(opts, p, now);
        if i > 0 && prev_g < 0.0 && g >= 0.0 {
            let x = prev_p + (p - prev_p) * -prev_g / (g - prev_g);
            if best == 0.0 || (x - spot).abs() < (best - spot).abs() {
                best = x;
            }
        }
        (prev_p, prev_g) = (p, g);
    }
    best
}
