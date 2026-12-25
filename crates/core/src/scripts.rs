//! scripts.go: the Pine studies RustBar ships. Owner: indicators.

use std::sync::Arc;

use crate::indicator::*;

/// (file, category, alias words) of the shipped scripts, in order.
pub const SHIPPED_SCRIPTS: [(&str, &str, &str); 31] = [
    ("wma", "均线", "均线 加权 Weighted"),
    ("hma", "均线", "均线 赫尔 Hull"),
    ("vwma", "均线", "均线 成交量加权"),
    ("vwap", "成交量", "均价 Volume Weighted Average Price"),
    ("kc", "通道", "肯特纳 Keltner Channels"),
    ("donchian", "通道", "唐奇安 Donchian Channels 海龟"),
    ("ichimoku", "趋势", "一目 云图 Ichimoku Cloud"),
    ("sar", "趋势", "抛物线 停损 Parabolic SAR"),
    ("supertrend", "趋势", "超级趋势 SuperTrend"),
    ("vstop", "趋势", "波动止损 跟踪止损 Volatility Stop VStop ATR Trailing"),
    ("dmi", "趋势", "ADX 趋向 Directional Movement Index"),
    ("aroon", "趋势", "阿隆 Aroon"),
    ("pivots", "趋势", "枢轴 高低点 拐点 Pivots High Low HL"),
    ("stochrsi", "震荡", "随机 RSI Stoch RSI"),
    ("cci", "震荡", "顺势 Commodity Channel Index"),
    ("wr", "震荡", "威廉 Williams %R WR"),
    ("roc", "震荡", "变动率 Rate of Change"),
    ("trix", "震荡", "三重 TRIX"),
    ("bias", "震荡", "乖离 BIAS"),
    ("atr", "波动", "真实波幅 Average True Range"),
    ("obv", "成交量", "能量潮 On Balance Volume"),
    ("mfi", "成交量", "资金流量 Money Flow Index"),
    ("cmf", "成交量", "资金流 Chaikin Money Flow"),
    ("strat_ma_cross", "策略", "策略 回测 双均线 交叉 EMA Strategy Backtest"),
    ("strat_supertrend", "策略", "策略 回测 超级趋势 SuperTrend Strategy Backtest"),
    ("strat_trend", "策略", "策略 回测 趋势 跟踪 Trend Following EMA ATR Strategy Backtest"),
    ("smc", "形态", "Smart Money Concepts 聪明钱 市场结构 BOS CHoCH FVG 订单块 Order Block LuxAlgo"),
    ("patterns", "形态", "Candlestick Patterns 蜡烛图 吞没 锤子线 十字星 启明星 黄昏星 TA-Lib"),
    ("chan", "形态", "缠论 Chan Theory 分型 笔 线段 中枢 三买 三卖 买卖点 chanlun"),
    ("linreg", "通道", "Linear Regression Channel 线性回归通道 回归线 R2 Pearson"),
    ("rsi_div", "震荡", "RSI Divergence 背离 底背离 顶背离 隐藏背离"),
];

/// Pine's source names as they read.
pub const SOURCE_NAMES: [(&str, &str); 4] = [("close", "收盘价"), ("open", "开盘价"), ("high", "最高价"), ("low", "最低价")];

const SHIPPED_SRC: [&str; 31] = [
    include_str!("../indicators/wma.pine"),
    include_str!("../indicators/hma.pine"),
    include_str!("../indicators/vwma.pine"),
    include_str!("../indicators/vwap.pine"),
    include_str!("../indicators/kc.pine"),
    include_str!("../indicators/donchian.pine"),
    include_str!("../indicators/ichimoku.pine"),
    include_str!("../indicators/sar.pine"),
    include_str!("../indicators/supertrend.pine"),
    include_str!("../indicators/vstop.pine"),
    include_str!("../indicators/dmi.pine"),
    include_str!("../indicators/aroon.pine"),
    include_str!("../indicators/pivots.pine"),
    include_str!("../indicators/stochrsi.pine"),
    include_str!("../indicators/cci.pine"),
    include_str!("../indicators/wr.pine"),
    include_str!("../indicators/roc.pine"),
    include_str!("../indicators/trix.pine"),
    include_str!("../indicators/bias.pine"),
    include_str!("../indicators/atr.pine"),
    include_str!("../indicators/obv.pine"),
    include_str!("../indicators/mfi.pine"),
    include_str!("../indicators/cmf.pine"),
    include_str!("../indicators/strat_ma_cross.pine"),
    include_str!("../indicators/strat_supertrend.pine"),
    include_str!("../indicators/strat_trend.pine"),
    include_str!("../indicators/smc.pine"),
    include_str!("../indicators/patterns.pine"),
    include_str!("../indicators/chan.pine"),
    include_str!("../indicators/linreg.pine"),
    include_str!("../indicators/rsi_div.pine"),
];

/// What input.source picks from, as the settings name them.
fn source_name(s: &str) -> &str {
    match s {
        "hl2" => "(高+低)/2",
        "hlc3" => "(高+低+收)/3",
        "ohlc4" => "(开+高+低+收)/4",
        "hlcc4" => "(高+低+收+收)/4",
        "volume" => "成交量",
        other => SOURCE_NAMES.iter().find(|n| n.0 == other).map_or(other, |n| n.1),
    }
}

/// A packed color as #rrggbbaa, "" for none.
pub fn packed_hex(c: u32) -> String {
    if c == 0 { String::new() } else { format!("#{c:08x}") }
}

fn tf_option_label(tf: &str) -> String {
    match tf {
        "" => "图表周期".into(),
        "D" | "W" | "M" => format!("1{tf}"),
        _ => match tf.parse::<i64>() {
            Ok(m) if m > 0 && m % 60 == 0 => format!("{}h", m / 60),
            Ok(m) if m > 0 => format!("{tf}m"),
            _ => tf.into(),
        },
    }
}

/// The kind of indicator `s` works out.
pub fn script_kind(key: &str, s: Arc<rb_pine::Script>, category: &str, alias: &str) -> IndKind {
    let mut k = IndKind {
        key: key.into(),
        short: if s.short.is_empty() { s.title.clone() } else { s.short.clone() },
        name: s.title.clone(),
        alias: alias.into(),
        pane: !s.overlay,
        category: category.into(),
        decimals: -1,
        ..Default::default()
    };
    if s.format == "volume" {
        k.decimals = -2;
    } else if s.precision >= 0 {
        k.decimals = s.precision;
    } else if !s.overlay && s.format != "price" {
        k.decimals = -3; // as many as the values need
    }
    let keyed = |labels: Vec<String>| labels.into_iter().enumerate().map(|(i, o)| (i.to_string(), o)).collect::<Vec<_>>();
    for inp in &s.inputs {
        let mut pd = ParamDef {
            name: inp.title.clone(), def: inp.def, lo: -1e9, hi: 1e9, step: 1.0, tip: inp.tooltip.clone(), quiet: inp.quiet,
            group: inp.group.clone(), inline: inp.inline.clone(), ..Default::default()
        };
        if !inp.def.is_nan() {
            // a default past the bounds stays the default
            (pd.lo, pd.hi) = (pd.lo.min(inp.def), pd.hi.max(inp.def));
        }
        if !inp.min.is_nan() {
            pd.lo = inp.min;
        }
        if !inp.max.is_nan() {
            pd.hi = inp.max;
        }
        match inp.kind.as_str() {
            "float" => pd.step = 0.1,
            "bool" => pd.kind = PARAM_BOOL,
            "source" => {
                pd.kind = PARAM_CHOICE;
                pd.opts = keyed(rb_pine::SOURCES.iter().map(|s| source_name(s).to_string()).collect());
            }
            "string" => {
                pd.kind = PARAM_FIXED;
                if !inp.options.is_empty() {
                    pd.kind = PARAM_CHOICE;
                    pd.opts = keyed(inp.options.clone());
                }
            }
            "timeframe" => {
                pd.kind = PARAM_CHOICE;
                pd.opts = keyed(inp.options.iter().map(|o| tf_option_label(o)).collect());
            }
            "color" => pd.kind = PARAM_COLOR,
            _ => {}
        }
        if inp.step > 0.0 {
            pd.step = inp.step;
        }
        if !inp.num_options.is_empty() {
            pd.kind = PARAM_NUM_CHOICE;
            pd.opts = inp.num_options.iter().map(|&o| (format_float(o), format_float(o))).collect();
        }
        k.params.push(pd);
    }
    for p in &s.plots {
        k.plots.push(PlotDef {
            name: p.title.clone(),
            style: PLOT_LINE,
            width: p.width.max(1.0),
            hidden: p.hidden,
            dynamic: p.dynamic,
            color: if p.dynamic { String::new() } else { packed_hex(p.color) },
            ..Default::default()
        });
    }
    k.script = Some(s);
    k
}

/// The shipped studies as kinds, compiled on first use.
pub fn script_kinds() -> Vec<IndKind> {
    SHIPPED_SCRIPTS
        .iter()
        .zip(SHIPPED_SRC)
        .filter_map(|(&(file, category, alias), src)| match rb_pine::compile_lazy(src) {
            Ok(s) => Some(script_kind(file, s, category, alias)),
            Err(e) => {
                debug_assert!(false, "{file}.pine: {e}");
                None
            }
        })
        .collect()
}
