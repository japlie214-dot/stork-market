//! indicator.go's built-in kinds and their calculations. Owner: indicators.

use rb_market::Bar;

use crate::indicator::*;

/// Bar `i`'s value as `key` picks it.
pub fn source<'a>(b: &'a [Bar], key: &str) -> impl Fn(usize) -> f64 + use<'a> {
    let pick: fn(&Bar) -> f64 = match key {
        "open" => |b| b.o,
        "high" => |b| b.h,
        "low" => |b| b.l,
        "hl2" => |b| (b.h + b.l) / 2.0,
        "hlc3" => |b| (b.h + b.l + b.c) / 3.0,
        "ohlc4" => |b| (b.o + b.h + b.l + b.c) / 4.0,
        _ => |b| b.c,
    };
    move |i| pick(&b[i])
}

pub(crate) fn pnum(name: &str, def: f64, lo: f64, hi: f64, step: f64) -> ParamDef {
    ParamDef { name: name.into(), def, lo, hi, step, ..Default::default() }
}
fn plevel(name: &str, def: f64, lo: f64, hi: f64, step: f64) -> ParamDef {
    ParamDef { kind: PARAM_LEVEL, ..pnum(name, def, lo, hi, step) }
}
pub(crate) fn line(name: &str, color: &str) -> PlotDef {
    PlotDef { name: name.into(), color: color.into(), ..Default::default() }
}
fn bar_plot(name: &str, style: i64) -> PlotDef {
    PlotDef { name: name.into(), color: BAR_UP.into(), down: BAR_DOWN.into(), style, ..Default::default() }
}

fn mark(name: &str, color: &str) -> PlotDef {
    PlotDef { style: PLOT_MARK, ..line(name, color) }
}
/// A line the price scale leaves out of its range.
fn band(name: &str, color: &str) -> PlotDef {
    PlotDef { free: true, ..line(name, color) }
}
/// Worked out only, for the app's painting.
fn hidden(name: &str) -> PlotDef {
    PlotDef { name: name.into(), hidden: true, ..Default::default() }
}
fn one_color(name: &str, color: &str) -> PlotDef {
    PlotDef { down: color.into(), style: PLOT_HIST, ..line(name, color) }
}

/// Each bar's volume as a z-score against the `p[0]` bars before it, their
/// sample standard deviation, once there are min(`p[0]`, 10) of them; `out[1]`
/// has it too where it reaches `p[1]`.
fn calc_vol_z(b: &[Bar], _: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    let w = iparam(p, 0);
    let least = w.min(10).max(2);
    for i in from..b.len() {
        (out[0][i], out[1][i]) = (f64::NAN, f64::NAN);
        let n = i.min(w);
        if n < least {
            continue;
        }
        let (mut sum, mut sq) = (0.0, 0.0);
        for x in &b[i - n..i] {
            (sum, sq) = (sum + x.v, sq + x.v * x.v);
        }
        let mean = sum / n as f64;
        let sd = rb_lang::go::max(0.0, (sq - n as f64 * mean * mean) / (n - 1) as f64).sqrt();
        let z = if sd > 0.0 { (b[i].v - mean) / sd } else { 0.0 };
        out[0][i] = z;
        if z >= p[1] {
            out[1][i] = z;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn kind(key: &str, short: &str, name: &str, alias: &str, category: &str, pane: bool, decimals: i64, params: Vec<ParamDef>, plots: Vec<PlotDef>, calc: Calc) -> IndKind {
    IndKind {
        key: key.into(), short: short.into(), name: name.into(), alias: alias.into(), category: category.into(), pane, decimals,
        params, plots, calc: Some(calc), ..Default::default()
    }
}

/// A choice keyed by place, the first the default.
fn choice(name: &str, labels: &[&str]) -> ParamDef {
    let opts = labels.iter().enumerate().map(|(i, l)| (i.to_string(), l.to_string())).collect();
    ParamDef { name: name.into(), kind: PARAM_CHOICE, opts, ..Default::default() }
}

/// An order flow kind, worked out from what streams in.
#[allow(clippy::too_many_arguments)]
fn live_kind(key: &str, short: &str, name: &str, alias: &str, pane: bool, decimals: i64, params: Vec<ParamDef>, plots: Vec<PlotDef>, live: &'static dyn LiveKind) -> IndKind {
    IndKind {
        key: key.into(), short: short.into(), name: name.into(), alias: alias.into(), category: "订单流".into(), pane, decimals,
        params, plots, live: Some(live), ..Default::default()
    }
}

pub(crate) fn native_kinds() -> Vec<IndKind> {
    let overbought = |hi: f64, lo: f64| [plevel("超买", hi, 0.0, 100.0, 1.0), plevel("超卖", lo, 0.0, 100.0, 1.0)];
    let mut rsi = vec![pnum("周期", 14.0, 1.0, 500.0, 1.0)];
    rsi.extend(overbought(70.0, 30.0));
    let mut kdj = vec![pnum("周期", 9.0, 1.0, 500.0, 1.0), pnum("K 平滑", 3.0, 1.0, 100.0, 1.0), pnum("D 平滑", 3.0, 1.0, 100.0, 1.0)];
    kdj.extend(overbought(80.0, 20.0));
    let volume = vec![pnum("均线周期", 20.0, 0.0, 500.0, 1.0)];
    vec![
        IndKind {
            source: true, offset: true, presets: vec![5.0, 10.0, 20.0, 30.0, 60.0, 120.0],
            ..kind("ma", "MA", "移动平均线", "均线 SMA", "均线", false, -1, vec![pnum("周期", 5.0, 1.0, 1000.0, 1.0)], vec![line("MA", "#f0b90b")], calc_ma)
        },
        IndKind {
            source: true, offset: true, presets: vec![12.0, 26.0, 50.0, 100.0, 200.0],
            ..kind("ema", "EMA", "指数移动平均线", "均线", "均线", false, -1, vec![pnum("周期", 12.0, 1.0, 1000.0, 1.0)], vec![line("EMA", "#f0b90b")], calc_ema)
        },
        IndKind {
            source: true, offset: true, fill: vec![1, 2],
            ..kind("boll", "BOLL", "布林带", "BB Bollinger", "通道", false, -1,
                vec![pnum("周期", 20.0, 1.0, 500.0, 1.0), pnum("倍数", 2.0, 0.1, 10.0, 0.1)],
                vec![line("中轨", "#ff6d00"), line("上轨", "#2962ff"), line("下轨", "#2962ff")], calc_boll)
        },
        IndKind {
            source: true, state: 2, levels: vec![0.0],
            ..kind("macd", "MACD", "指数平滑异同移动平均线", "", "震荡", true, -1,
                vec![pnum("快线", 12.0, 1.0, 500.0, 1.0), pnum("慢线", 26.0, 1.0, 500.0, 1.0), pnum("信号线", 9.0, 1.0, 500.0, 1.0)],
                vec![line("DIF", "#2962ff"), line("DEA", "#ff6d00"), bar_plot("柱", PLOT_HIST)], calc_macd)
        },
        IndKind {
            source: true, state: 2, levels: vec![70.0, 30.0], band: true,
            ..kind("rsi", "RSI", "相对强弱指数", "", "震荡", true, 2, rsi, vec![line("RSI", "#7e57c2")], calc_rsi)
        },
        IndKind {
            levels: vec![80.0, 20.0],
            ..kind("kdj", "KDJ", "随机指标", "Stochastic", "震荡", true, 2, kdj,
                vec![line("K", "#2962ff"), line("D", "#ff9800"), line("J", "#e040fb")], calc_kdj)
        },
        kind("vol", "VOL", "成交量", "Volume", "成交量", true, -2, volume.clone(), vec![bar_plot("成交量", PLOT_VOLUME), line("均线|线", "#2962ff")], calc_vol),
        kind("amo", "AMO", "成交额（估算）", "Turnover Amount 成交金额", "成交量", true, -2, volume, vec![bar_plot("成交额", PLOT_VOLUME), line("均线|线", "#2962ff")], calc_amo),
        kind("vpvr", "VPVR", "成交量分布", "Volume Profile POC VAH VAL 筹码分布", "成交量", false, -1,
            vec![
                pnum("行数", 24.0, 10.0, 120.0, 1.0),
                pnum("价值区 %", 70.0, 10.0, 100.0, 1.0),
                pnum("宽度 %", 30.0, 10.0, 60.0, 5.0),
                ParamDef { name: "显示价值区".into(), def: 1.0, kind: PARAM_BOOL, ..Default::default() },
            ],
            vec![bar_plot("成交量", PLOT_VOLUME), PlotDef { width: 2.0, ..line("POC", "#ff9800") }, line("价值区", "#2962ff")], calc_vpvr),
        live_kind("oi", "OI", "持仓量", "Open Interest 未平仓 持仓 衍生品 永续", true, -2,
            vec![choice("显示", &["持仓量", "持仓量变化"]), choice("单位", &["币", "USDT"])],
            vec![line("持仓量", "#f0b90b"), bar_plot("变化", PLOT_HIST)], &crate::derivs::OiKind),
        live_kind("liq", "LIQ", "爆仓", "Liquidations 强平 清算 衍生品 永续", true, -2,
            vec![pnum("气泡门槛 USDT", 100_000.0, 0.0, 1e9, 10_000.0)],
            vec![
                PlotDef { name: "空头爆仓".into(), color: BAR_UP.into(), down: BAR_UP.into(), style: PLOT_HIST, ..Default::default() },
                PlotDef { name: "多头爆仓".into(), color: BAR_DOWN.into(), down: BAR_DOWN.into(), style: PLOT_HIST, ..Default::default() },
            ],
            &crate::liqs::LiqKind),
        live_kind("liqmap", "LIQMAP", "爆仓价位热力图（估算）", "Liquidation heatmap levels 清算 强平 热力图 衍生品 永续", false, -1,
            vec![ParamDef { def: 1.0, ..choice("窗口", &["12h", "24h", "3d", "7d"]) }], Vec::new(), &crate::liqmap::LiqMapKind),
        live_kind("cvd", "CVD", "累计成交量差", "订单流 Cumulative Volume Delta 买卖差 背离 divergence", true, -2,
            vec![pnum("背离窗口", 60.0, 0.0, 1000.0, 1.0)],
            vec![line("CVD", "#2962ff"), mark("看涨背离", BAR_UP), mark("看跌背离", BAR_DOWN)], &crate::flow::CVD),
        kind("volz", "VolZ", "成交量异常", "订单流 Volume z-score Z 分数 放量", "订单流", true, 2,
            vec![pnum("周期", 20.0, 2.0, 500.0, 1.0), plevel("阈值", 3.0, 0.0, 20.0, 0.5)],
            vec![one_color("Z 分数", "#787b86"), one_color("异常", "#ff9800")], calc_vol_z),
        IndKind {
            fill: vec![1, 2],
            ..live_kind("svwap", "SVWAP", "会话成交量加权均价", "订单流 Session VWAP 标准差 σ", false, -1, Vec::new(),
                vec![line("VWAP", "#ff9800"), band("+1σ", "#2962ff"), band("-1σ", "#2962ff"), band("+2σ", "#7e57c2"), band("-2σ", "#7e57c2")],
                &crate::flow::SESSION_VWAP)
        },
        live_kind("bigtrades", "BigTrades", "大单成交", "订单流 Big trades 大单 气泡 巨鲸 whale", false, -1,
            vec![pnum("倍数", crate::flow::BIG_TRADE_RATIO, 1.0, 100.0, 0.5)],
            vec![line("买入", "#2962ff"), line("卖出", BAR_DOWN), hidden("买入金额"), hidden("卖出金额")], &crate::flow::BIG_TRADES),
        IndKind {
            levels: vec![0.0],
            ..live_kind("obi", "OBI", "盘口不平衡", "Order book imbalance 买卖盘 挂单", true, 3,
                Vec::new(), vec![bar_plot("OBI", PLOT_HIST)], &crate::book::ObiKind)
        },
        live_kind("micro", "Absorb", "吸收与冰山（实验）", "订单流 Absorption iceberg 冰山单 吸收 微观结构 实验", false, 0,
            vec![ParamDef { name: "警报".into(), kind: PARAM_BOOL, ..Default::default() }], Vec::new(), &crate::micro::MicroKind),
        live_kind("spcvd", "SpotPerp", "现货 vs 永续 CVD", "订单流 Spot perp CVD 现货 永续 合约 领先", true, -2,
            Vec::new(), vec![line("现货", "#f0b90b"), line("永续", "#2962ff")], &crate::spotperp::SpotPerpKind),
        IndKind {
            under: true,
            ..live_kind("heatmap", "Heatmap", "挂单热力图", "Liquidity heatmap Bookmap 挂单 深度", false, -1,
                Vec::new(), Vec::new(), &crate::book::HeatmapKind)
        },
    ]
}

fn iparam(p: &[f64], j: usize) -> usize {
    p[j].round().max(0.0) as usize
}

fn sma(src: &dyn Fn(usize) -> f64, i: usize, n: usize) -> f64 {
    if n < 1 || i + 1 < n {
        return f64::NAN;
    }
    (i + 1 - n..=i).map(src).sum::<f64>() / n as f64
}

fn smooth(out: &[f64], src: &dyn Fn(usize) -> f64, i: usize, n: usize, alpha: f64, next_seed: &mut usize) -> f64 {
    let v = src(i);
    if v.is_nan() {
        *next_seed = i + n;
        return f64::NAN;
    }
    if i > 0 && !out[i - 1].is_nan() {
        return alpha * v + (1.0 - alpha) * out[i - 1];
    }
    if i < *next_seed {
        return f64::NAN;
    }
    sma(src, i, n)
}

/// The mean of the last `n` at every bar from `from`. Summed block by block, as
/// the Go rolling window does, so that a NaN leaves with its window.
fn moving_average(src: &dyn Fn(usize) -> f64, dst: &mut [f64], from: usize, n: usize) {
    let len = dst.len();
    let mut from = from;
    while from < len && (n < 1 || from + 1 < n) {
        dst[from] = f64::NAN;
        from += 1;
    }
    let mut prefix = Vec::new();
    while from < len {
        let base = from / n * n;
        let end = len.min(base + n);
        prefix.clear();
        let mut right = 0.0;
        for i in base..end {
            right += src(i);
            if i >= from {
                prefix.push(right);
            }
        }
        // the rest of the window lies in the block before
        let mut left = 0.0;
        for i in (from..base + n).rev() {
            if i < base + n - 1 && i + 1 >= n {
                left += src(i + 1 - n);
            }
            if i < end {
                dst[i] = (left + prefix[i - from]) / n as f64;
            }
        }
        from = end;
    }
}

fn calc_ma(b: &[Bar], src: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    let _ = b;
    moving_average(src, &mut out[0], from, iparam(p, 0));
}

pub(crate) fn calc_ema(b: &[Bar], src: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    let n = iparam(p, 0);
    let alpha = 2.0 / (n as f64 + 1.0);
    let mut seed = 0;
    for i in from..b.len() {
        out[0][i] = smooth(&out[0], src, i, n, alpha, &mut seed);
    }
}

pub(crate) fn calc_boll(b: &[Bar], src: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    let (n, mult) = (iparam(p, 0), p[1]);
    for i in from..b.len() {
        let (mut mid, mut dev) = (f64::NAN, f64::NAN);
        if n >= 1 && i + 1 >= n {
            // about the window's first value, for precision
            let origin = src(i + 1 - n);
            let (mut mean, mut m2, mut sum) = (0.0, 0.0, 0.0);
            for (k, j) in (i + 1 - n..=i).enumerate() {
                let v = src(j);
                let x = v - origin;
                let d = x - mean;
                mean += d / (k + 1) as f64;
                m2 += d * (x - mean);
                sum += v;
            }
            (mid, dev) = (sum / n as f64, (m2 / n as f64).sqrt());
        }
        (out[0][i], out[1][i], out[2][i]) = (mid, mid + mult * dev, mid - mult * dev);
    }
}

pub(crate) fn calc_macd(b: &[Bar], c: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    let (fast, slow, signal) = (iparam(p, 0), iparam(p, 1), iparam(p, 2));
    let [dif, dea, hist, ef, es] = out else { return };
    let (mut fs, mut ss, mut gs) = (0, 0, 0);
    let alpha = |n: usize| 2.0 / (n as f64 + 1.0);
    for i in from..b.len() {
        ef[i] = smooth(ef, c, i, fast, alpha(fast), &mut fs);
        es[i] = smooth(es, c, i, slow, alpha(slow), &mut ss);
        dif[i] = ef[i] - es[i];
        let v = smooth(dea, &|j| dif[j], i, signal, alpha(signal), &mut gs);
        dea[i] = v;
        hist[i] = dif[i] - dea[i];
    }
}

pub(crate) fn calc_rsi(b: &[Bar], src: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    let n = iparam(p, 0);
    let [rsi, up, down] = out else { return };
    let change = |i: usize| if i == 0 { f64::NAN } else { src(i) - src(i - 1) };
    let rise = |i: usize| rb_lang::go::max(change(i), 0.0);
    let fall = |i: usize| -rb_lang::go::min(change(i), 0.0);
    let (mut rs, mut fs) = (0, 0);
    for i in from..b.len() {
        up[i] = smooth(up, &rise, i, n, 1.0 / n as f64, &mut rs);
        down[i] = smooth(down, &fall, i, n, 1.0 / n as f64, &mut fs);
        rsi[i] = if up[i].is_nan() || down[i].is_nan() {
            f64::NAN
        } else if down[i] == 0.0 {
            100.0
        } else if up[i] == 0.0 {
            0.0
        } else {
            100.0 - 100.0 / (1.0 + up[i] / down[i])
        };
    }
}

fn calc_kdj(b: &[Bar], _: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    let (n, m1, m2) = (iparam(p, 0), iparam(p, 1) as f64, iparam(p, 2) as f64);
    let [kk, dd, jj] = out else { return };
    let nz = |v: f64| if v.is_nan() { 0.0 } else { v };
    let (mut highs, mut lows) = (std::collections::VecDeque::new(), std::collections::VecDeque::new());
    let mut last_nan: Option<usize> = None;
    for i in (from + 1).saturating_sub(n)..b.len() {
        while highs.front().is_some_and(|&j| j + n <= i) {
            highs.pop_front();
        }
        while lows.front().is_some_and(|&j| j + n <= i) {
            lows.pop_front();
        }
        while highs.back().is_some_and(|&j: &usize| b[j].h <= b[i].h) {
            highs.pop_back();
        }
        while lows.back().is_some_and(|&j: &usize| b[j].l >= b[i].l) {
            lows.pop_back();
        }
        highs.push_back(i);
        lows.push_back(i);
        if b[i].h.is_nan() || b[i].l.is_nan() {
            last_nan = Some(i);
        }
        if i < from {
            continue;
        }
        if i + 1 < n {
            (kk[i], dd[i], jj[i]) = (f64::NAN, f64::NAN, f64::NAN);
            continue;
        }
        let (hh, ll) = (b[highs[0]].h, b[lows[0]].l);
        let mut rsv = 50.0;
        if hh > ll && last_nan.is_none_or(|l| l + n <= i) {
            rsv = 100.0 * (b[i].c - ll) / (hh - ll);
        }
        let (pk, pd) = if i > 0 { (nz(kk[i - 1]), nz(dd[i - 1])) } else { (0.0, 0.0) };
        kk[i] = (rsv + (m1 - 1.0) * pk) / m1;
        dd[i] = (kk[i] + (m2 - 1.0) * pd) / m2;
        jj[i] = 3.0 * kk[i] - 2.0 * dd[i];
    }
}

fn volumes(b: &[Bar], v: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    for (i, o) in out[0].iter_mut().enumerate().take(b.len()).skip(from) {
        *o = v(i);
    }
    moving_average(v, &mut out[1], from, iparam(p, 0));
}

fn calc_vol(b: &[Bar], _: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    volumes(b, &|i| b[i].v, p, out, from);
}

fn calc_amo(b: &[Bar], _: &dyn Fn(usize) -> f64, p: &[f64], out: &mut [Vec<f64>], from: usize) {
    volumes(b, &|i| b[i].v * (b[i].h + b[i].l + b[i].c) / 3.0, p, out, from);
}

/// The profile is of the bars in sight, not of each bar: see vpvr.rs.
fn calc_vpvr(_: &[Bar], _: &dyn Fn(usize) -> f64, _: &[f64], out: &mut [Vec<f64>], from: usize) {
    for o in out {
        o[from..].fill(f64::NAN);
    }
}

#[cfg(test)]
mod vol_z_tests {
    use super::*;

    /// The z-score compares a bar with the bars before it only, by their
    /// sample standard deviation: lib/engine/analytics.ts's samples.
    #[test]
    fn volume_z_score() {
        let run = |vs: &[f64], w: f64, level: f64| {
            let mut b = crate::model::fake_bars(vs.len(), 60_000);
            for (b, &v) in b.iter_mut().zip(vs) {
                b.v = v;
            }
            let mut out = vec![vec![f64::NAN; vs.len()]; 2];
            calc_vol_z(&b, &source(&b, ""), &[w, level], &mut out, 0);
            out
        };
        let mut spike: Vec<f64> = (0..10).map(|i| if i % 2 == 1 { 11.0 } else { 9.0 }).collect();
        spike.push(20.0);
        let out = run(&spike, 10.0, 3.0);
        let want = 10.0 / (10.0f64 / 9.0).sqrt();
        assert!((out[0][10] - want).abs() <= 1e-9 && out[1][10] == out[0][10], "the spike: z {}, flagged {}, want {want}", out[0][10], out[1][10]);
        assert!(out[1][9].is_nan(), "9 or 11 flagged: {}", out[1][9]);
        let out = run(&[1.0, 2.0, 3.0, 4.0, 5.0], 20.0, 3.0);
        assert!(out[0].iter().all(|z| z.is_nan()), "{:?}", out[0]);
        let out = run(&[5.0; 12], 10.0, 3.0);
        assert_eq!(out[0][11], 0.0, "a flat baseline");
    }
}
