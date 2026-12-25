//! New in RustBar: indicator kinds that draw a company's figures from SEC
//! EDGAR (`fundamental_series`), each stepped at the day it became public, so
//! that a chart never knows a figure before the market did. Owner: indicators.

use rb_edgar::Params;
use rb_market::Bar;

use crate::{indicator::*, model::Model};

/// A figure's points, by the time they became public.
#[derive(Debug, Clone, Default)]
pub struct Fund {
    pub points: Vec<(i64, f64)>,
    pub loading: bool,
    pub err: String,
}

/// What a kind draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Figure(&'static str),
    /// A figure over revenue, in percent.
    Margin(&'static str),
    /// The close over earnings per share.
    Pe,
    /// The market's value over revenue.
    Ps,
}

struct FundKind {
    what: What,
    /// Always trailing twelve months, else as the parameter says.
    ttm: bool,
}

const PERIODS: [&str; 3] = ["quarterly", "annual", "ttm"];

/// The symbol EDGAR knows `sym` by, for a US listing.
pub fn company_of(sym: &str) -> Option<&str> {
    sym.strip_prefix("US:")
}

impl Model {
    /// Starts fetching a figure that has not been asked for yet.
    fn ask_fund(&mut self, sym: &str, metric: &str, period: &str) {
        let key = (sym.to_string(), metric.to_string(), period.to_string());
        if self.ind.funds.contains_key(&key) {
            return;
        }
        let (Some(client), Some(company)) = (self.ind.edgar.clone(), company_of(sym)) else { return };
        self.ind.funds.insert(key.clone(), Fund { loading: true, ..Default::default() });
        let request = client.call("fundamental_series", Params::new().set("company", company).set("metric", metric).set("period", period));
        let post = self.post();
        self.spawn(async move {
            let got = request.send().await.and_then(|r| r.dataset().cloned());
            post.post(move |m| {
                let fund = match got {
                    Ok(d) => Fund { points: points_of(&d), ..Default::default() },
                    Err(e) => Fund { err: e.to_string(), ..Default::default() },
                };
                m.ind.funds.insert(key, fund);
                m.ind.fund_rev += 1;
            });
        })
        .detach();
    }

    /// Puts a figure's points in place, as an answer would; tests do.
    pub fn set_fund(&mut self, sym: &str, metric: &str, period: &str, points: Vec<(i64, f64)>) {
        self.ind.funds.insert((sym.into(), metric.into(), period.into()), Fund { points, ..Default::default() });
        self.ind.fund_rev += 1;
    }

    /// Why the current chart's figures are not drawn: loading, or what failed.
    pub fn fund_note(&self) -> String {
        let Some(c) = self.c() else { return String::new() };
        if company_of(&c.symbol).is_none() {
            return rb_lang::t("只有美股有财报数据");
        }
        let mine = self.ind.funds.iter().filter(|(k, _)| k.0 == c.symbol);
        for (_, f) in mine {
            if f.loading {
                return rb_lang::t("正在从 SEC EDGAR 加载…");
            }
            if !f.err.is_empty() {
                return f.err.clone();
            }
        }
        String::new()
    }
}

fn points_of(d: &rb_edgar::Dataset) -> Vec<(i64, f64)> {
    let mut out: Vec<(i64, f64)> = (0..d.rows.len())
        .filter_map(|i| {
            let row = &d.rows[i];
            let date = row.cell(d.column_index("date")?).as_str()?;
            let value = row.cell(d.column_index("value")?).as_f64()?;
            let day = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
            Some((day.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis(), value))
        })
        .collect();
    out.sort_by_key(|p| p.0);
    out
}

/// The figure public at `t`, NaN before the first.
pub fn public_at(points: &[(i64, f64)], t: i64) -> f64 {
    match points.partition_point(|p| p.0 <= t) {
        0 => f64::NAN,
        i => points[i - 1].1,
    }
}

impl FundKind {
    fn metrics(&self) -> &'static [&'static str] {
        match self.what {
            What::Figure("free_cash_flow") => &["free_cash_flow"],
            What::Figure("revenue") => &["revenue"],
            What::Figure("net_income") => &["net_income"],
            What::Figure("eps_diluted") => &["eps_diluted"],
            What::Figure("shares_diluted") => &["shares_diluted"],
            What::Figure(_) => &["total_debt"],
            What::Margin("gross_profit") => &["gross_profit", "revenue"],
            What::Margin("operating_income") => &["operating_income", "revenue"],
            What::Margin(_) => &["net_income", "revenue"],
            What::Pe => &["eps_diluted"],
            What::Ps => &["revenue", "shares_diluted"],
        }
    }

    fn period(&self, p: &[f64]) -> &'static str {
        if self.ttm { "ttm" } else { PERIODS[(p.first().copied().unwrap_or(0.0) as usize).min(2)] }
    }
}

impl LiveKind for FundKind {
    fn rev(&self, m: &mut Model) -> i64 {
        let Some(c) = m.c() else { return 0 };
        let sym = c.symbol.clone();
        // the parameters are not passed here: ask for each period in use
        let periods: Vec<&str> = if self.ttm {
            vec!["ttm"]
        } else {
            c.indicators.iter().filter_map(|i| i.params.first()).map(|&v| PERIODS[(v as usize).min(2)]).collect()
        };
        for period in periods {
            for metric in self.metrics() {
                // shares are not summed over quarters
                let period = if *metric == "shares_diluted" && self.ttm { "quarterly" } else { period };
                m.ask_fund(&sym, metric, period);
            }
        }
        m.ind.fund_rev
    }

    fn fill(&self, m: &mut Model, bars: &[Bar], p: &[f64], out: &mut [Vec<f64>]) {
        let Some(sym) = m.c().map(|c| c.symbol.clone()) else { return };
        let period = self.period(p);
        let series: Vec<&[(i64, f64)]> = self
            .metrics()
            .iter()
            .map(|&metric| {
                let period = if metric == "shares_diluted" && self.ttm { "quarterly" } else { period };
                m.ind.funds.get(&(sym.clone(), metric.to_string(), period.to_string())).map_or(&[][..], |f| &f.points[..])
            })
            .collect();
        for (i, b) in bars.iter().enumerate() {
            let v = |j: usize| public_at(series[j], b.t);
            let ratio = |a: f64, b: f64| if b > 0.0 { a / b } else { f64::NAN };
            out[0][i] = match self.what {
                What::Figure(_) => v(0),
                What::Margin(_) => ratio(v(0), v(1)) * 100.0,
                What::Pe => ratio(b.c, v(0)),
                What::Ps => ratio(b.c * v(1), v(0)),
            };
        }
    }
}

pub(crate) fn fund_kinds() -> Vec<IndKind> {
    const fn f(what: What, ttm: bool) -> FundKind {
        FundKind { what, ttm }
    }
    static KINDS: [(&str, &str, &str, FundKind); 11] = [
        ("revenue", "营业收入", "Revenue", f(What::Figure("revenue"), false)),
        ("eps", "每股收益", "EPS earnings", f(What::Figure("eps_diluted"), false)),
        ("net_income", "净利润", "Net income", f(What::Figure("net_income"), false)),
        ("fcf", "自由现金流", "Free cash flow", f(What::Figure("free_cash_flow"), false)),
        ("gross_margin", "毛利率", "Gross margin", f(What::Margin("gross_profit"), false)),
        ("operating_margin", "营业利润率", "Operating margin", f(What::Margin("operating_income"), false)),
        ("net_margin", "净利率", "Net margin", f(What::Margin("net_income"), false)),
        ("shares", "稀释股数", "Shares outstanding", f(What::Figure("shares_diluted"), false)),
        ("debt", "总债务", "Total debt", f(What::Figure("total_debt"), false)),
        ("pe", "市盈率", "P/E price earnings", f(What::Pe, true)),
        ("ps", "市销率", "P/S price sales", f(What::Ps, true)),
    ];
    KINDS
        .iter()
        .map(|(key, name, alias, live)| {
            let params = if live.ttm {
                Vec::new()
            } else {
                vec![ParamDef {
                    name: "期间".into(),
                    kind: PARAM_CHOICE,
                    opts: [("0", "季度"), ("1", "年度"), ("2", "滚动四季")].iter().map(|(k, l)| (k.to_string(), l.to_string())).collect(),
                    ..Default::default()
                }]
            };
            IndKind {
                key: format!("fund:{key}"),
                short: if *key == "pe" { "P/E".into() } else if *key == "ps" { "P/S".into() } else { rb_lang::t(name) },
                name: (*name).into(),
                alias: format!("{alias} 财报 基本面 fundamentals"),
                category: "基本面".into(),
                pane: true,
                decimals: match live.what {
                    What::Figure("eps_diluted") | What::Margin(_) | What::Pe | What::Ps => 2,
                    _ => -2,
                },
                params,
                plots: vec![PlotDef { name: (*name).into(), color: "#26a69a".into(), width: 2.0, ..Default::default() }],
                live: Some(live),
                ..Default::default()
            }
        })
        .collect()
}
