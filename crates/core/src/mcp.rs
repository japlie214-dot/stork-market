//! mcp.go: the MCP server over the local API. Owner: api and edgar.
//!
//! The Streamable HTTP transport's least: POST /mcp of one JSON-RPC message
//! (or a batch, as 2025-03-26 has them) answered in JSON, with no sessions and
//! no stream of the server's own. An AI assistant on this machine reads the
//! charts through the tools of `tools()`. No tool places, changes or cancels
//! an order.

use crate::{gex::build_gex, gex_view::gex_level_name};
use std::{sync::Arc, time::Duration};

use hyper::{Method, Request, StatusCode, body::Incoming, header};
use rb_deriv as deriv;
use rb_market::{self as market, DerivSource, Feed as _, Funder as _};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{
    agent_api::{Reply, bytes, fail, is_json, on_model, read_body, reply},
    derivs::REGIME_WINDOWS,
    liqmap::{LIQ_MAP_BINS, LIQ_MAP_WINDOWS, LiqMapWindow},
    liqs::LIQ_WINDOWS,
    model::Model,
    post::Post,
};

pub const MCP_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
pub const REGIME_KEYS: [&str; 5] = ["flat", "new-longs", "short-covering", "new-shorts", "long-unwind"];

/// A tool an assistant calls: what it is named, does and takes.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

/// The schema of an object with `props`, `req` of them required.
fn object(props: Value, req: &[&str]) -> Value {
    let mut s = json!({"type": "object", "properties": props, "additionalProperties": false});
    if !req.is_empty() {
        s["required"] = json!(req);
    }
    s
}

pub fn tools() -> Vec<Tool> {
    let symbol = json!({"type": "string", "description": "OpenBar's name of a Binance USDⓈ-M perpetual, as BTCUSDT.P; the active chart's market when left out"});
    let script = json!({"type": "string", "description": "the script's name: its file's in the scripts folder, without .pine"});
    let tool = |name, description, schema| Tool { name, description, schema };
    vec![
        tool(
            "chart_state",
            "The active chart: its market, bar size, chart type, last price, number of bars, indicators, compared markets, the watchlist and counts of alerts, drawings and notes.",
            object(json!({}), &[]),
        ),
        tool(
            "chart_bars",
            "The active chart's newest bars (candles): open time in Unix ms, open, high, low, close and volume, oldest first.",
            object(json!({"limit": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 200, "description": "how many of the newest bars"}}), &[]),
        ),
        tool(
            "footprint",
            "A bar's footprint on the active chart, which must show the footprint chart type: at each price, what was sold into the bid and bought at the ask, its imbalances, the point of control, and the bar's delta.",
            object(json!({"time": {"type": "integer", "description": "the bar's open time in Unix ms; the newest bar when left out"}}), &[]),
        ),
        tool(
            "gex_report",
            "Dealers' gamma exposure (GEX) from Deribit's BTC or ETH options: the index price, the total GEX at it in dollars per 1% move, the zero-gamma price, and the key levels (call resistance, put support, magnet, the largest strikes).",
            object(json!({"coin": {"type": "string", "enum": ["BTC", "ETH"], "description": "the active chart's coin, else BTC, when left out"}}), &[]),
        ),
        tool(
            "derivatives",
            "A Binance USDⓈ-M perpetual's derivatives now: open interest in the coin and in USDT, mark and index price, basis in basis points, funding (as set, over 8 hours, annualized, and when it settles next), and the price × open interest regime over 1, 5 and 15 minutes (new longs, short covering, new shorts, long unwind, flat).",
            object(json!({"symbol": symbol}), &[]),
        ),
        tool(
            "liquidations",
            "A Binance USDⓈ-M perpetual's liquidations heard since the app began following them, which it does while a chart of it has the 爆仓 (LIQ) pane or a large-liquidation alert watches it. Binance sends at most one a second for a market, so this is a sample, not every one. With the longs' and shorts' totals over the last minutes and the pace (quiet, active, cascade) in 15s, 1m and 5m buckets.",
            object(
                json!({"symbol": symbol,
                    "minutes": {"type": "integer", "minimum": 1, "maximum": 1440, "default": 60, "description": "the totals' window"},
                    "limit": {"type": "integer", "minimum": 0, "maximum": 500, "default": 50, "description": "how many of the newest to list"}}),
                &[],
            ),
        ),
        tool(
            "liquidation_levels",
            "Estimated liquidation levels of a Binance USDⓈ-M perpetual, by the model public liquidation heatmaps use (open interest added over each bar entered at its typical price, split by taker buy share, over 10/25/50/100x leverage): the strongest band of shorts' above price and of longs' below, and the totals waiting. An estimate, not the exchange's data.",
            object(json!({"symbol": symbol, "window": {"type": "string", "enum": ["12h", "24h", "3d", "7d"], "default": "24h"}}), &[]),
        ),
        tool(
            "pine_read",
            "The user's own Pine scripts (indicators and strategies). Without a name, lists them all: title, compile error, whether it is on the active chart and the runtime error it stops with there, and why it may not be changed if so. With a name, that script with its source.",
            object(json!({"name": script}), &[]),
        ),
        tool(
            "pine_write",
            "Compiles a Pine script and saves it to the user's scripts, over the one of that name or as a new one. Charts showing it update at once, and the answer has the runtime error it stops with on the active chart. A script that does not compile is not saved: the error says the line and column. The version before is kept in the scripts folder's backup folder. With check_only it compiles and saves nothing.",
            object(
                json!({"name": script, "source": {"type": "string", "description": "the whole script"},
                    "check_only": {"type": "boolean", "default": false, "description": "compile only"}}),
                &["name", "source"],
            ),
        ),
        tool(
            "edgar",
            "A company's SEC EDGAR data, read only: its filings, financial statements, ratios, insider and institutional holdings, events and more, cleaned, each table naming its filings.",
            object(
                json!({"method": {"type": "string", "enum": crate::agent_edgar::EDGAR_METHODS},
                    "company": {"type": "string", "description": "a ticker, CIK or company name"}}),
                &["method", "company"],
            ),
        ),
    ]
}

/// The tools' names, for the settings to list.
pub fn tool_names() -> String {
    tools().iter().map(|t| t.name).collect::<Vec<_>>().join("  ")
}

/// A tool's arguments, none being none.
pub(crate) fn args<T: DeserializeOwned + Default>(raw: &Value) -> Result<T, String> {
    match raw {
        Value::Null => Ok(T::default()),
        Value::Object(_) => T::deserialize(raw).map_err(|e| format!("arguments: {e}")),
        _ => Err("arguments: not an object".into()),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RpcReply {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

fn rpc(id: Value, out: Result<Value, (i64, String)>) -> RpcReply {
    let (result, error) = match out {
        Ok(v) => (Some(v), None),
        Err((code, message)) => (None, Some(RpcError { code, message })),
    };
    RpcReply { jsonrpc: "2.0".into(), id, result, error }
}

pub(crate) async fn handle(req: Request<Incoming>, post: Post) -> Reply {
    if req.method() != Method::POST {
        let mut r = fail(StatusCode::METHOD_NOT_ALLOWED, "POST JSON-RPC messages to /mcp; it has no stream to GET");
        r.headers_mut().insert(header::ALLOW, header::HeaderValue::from_static("POST"));
        return r;
    }
    if !is_json(&req) {
        return fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Content-Type must be application/json");
    }
    let auth = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    let body = match read_body(req.into_body()).await {
        Ok((_, true)) => return fail(StatusCode::PAYLOAD_TOO_LARGE, "http: request body too large"),
        Ok((body, false)) => body,
        Err(e) => return fail(StatusCode::BAD_REQUEST, e),
    };
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return reply(StatusCode::OK, &rpc(Value::Null, Err((-32700, format!("parse error: {e}"))))),
    };
    let accepted = || bytes(StatusCode::ACCEPTED, "application/json; charset=utf-8", Vec::new());
    match parsed {
        Value::Array(batch) => {
            if batch.is_empty() {
                return reply(StatusCode::BAD_REQUEST, &rpc(Value::Null, Err((-32600, "invalid batch".into()))));
            }
            let mut replies = Vec::new();
            for m in batch {
                if let Some(r) = message(m, &auth, &post).await {
                    replies.push(r);
                }
            }
            if replies.is_empty() { accepted() } else { reply(StatusCode::OK, &replies) }
        }
        one => match message(one, &auth, &post).await {
            Some(r) => reply(StatusCode::OK, &r),
            None => accepted(), // a response, or a notification
        },
    }
}

/// Answers one JSON-RPC message, `None` for one wanting no answer.
async fn message(m: Value, auth: &str, post: &Post) -> Option<RpcReply> {
    let Value::Object(mut m) = m else {
        return Some(rpc(Value::Null, Err((-32700, "parse error: not an object".into()))));
    };
    let method = match m.get("method") {
        None | Some(Value::Null) => return None,
        Some(Value::String(s)) if s.is_empty() => return None,
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Some(rpc(Value::Null, Err((-32700, "parse error: method is not a string".into())))),
    };
    let id = m.remove("id").filter(|id| !id.is_null())?;
    let params = m.remove("params").unwrap_or_default();
    Some(rpc(id, request(&method, params, auth, post).await))
}

async fn request(method: &str, params: Value, auth: &str, post: &Post) -> Result<Value, (i64, String)> {
    let invalid = |e| (-32602, e);
    match method {
        "initialize" => {
            #[derive(Default, Deserialize)]
            #[serde(default, rename_all = "camelCase")]
            struct Init {
                protocol_version: String,
            }
            let p: Init = args(&params).map_err(invalid)?;
            let version = MCP_VERSIONS.iter().find(|v| **v == p.protocol_version).unwrap_or(&MCP_VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "rustbar", "title": "Stork Market", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Stork Market is a desktop charting app. Its tools read the active chart (state, bars, footprint), \
                    BTC and ETH options' gamma exposure, \
                    a Binance perpetual's derivatives (open interest, funding, basis, liquidations, estimated liquidation levels) \
                    and a company's SEC EDGAR data. pine_read and pine_write read, check and save the user's Pine scripts; \
                    read a script before changing it.",
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools().into_iter()
            .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": t.schema}))
            .collect::<Vec<_>>()})),
        "tools/call" => {
            #[derive(Default, Deserialize)]
            #[serde(default)]
            struct Call {
                name: String,
                arguments: Value,
            }
            let p: Call = args(&params).map_err(invalid)?;
            let Some(out) = call(&p.name, p.arguments, auth, post).await else {
                return Err((-32602, format!("unknown tool: {}", p.name)));
            };
            Ok(match out {
                Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
                Ok(v) => {
                    let text = serde_json::to_string_pretty(&v).map_err(|e| (-32603, e.to_string()))?;
                    let mut res = json!({"content": [{"type": "text", "text": text}], "isError": false});
                    if v.is_object() {
                        res["structuredContent"] = v;
                    }
                    res
                }
            })
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    }
}

/// What the tool `name` answers, its error being the tool's own; `None` for
/// no such tool.
async fn call(name: &str, raw: Value, auth: &str, post: &Post) -> Option<Result<Value, String>> {
    // those that ask an exchange are given up on before the connection is
    let ask = |e| format!("the exchange did not answer in time: {e}");
    let limit = Duration::from_secs(30);
    Some(match name {
        "chart_state" => on_model(post, |m| json!(m.api_snapshot())).await,
        "chart_bars" => chart_bars(raw, post).await,
        "footprint" => footprint(raw, post).await,
        "gex_report" => timeout(limit, gex_report(raw, post)).await.unwrap_or_else(|e| Err(ask(e))),
        "derivatives" => timeout(limit, derivatives(raw, post)).await.unwrap_or_else(|e| Err(ask(e))),
        "liquidations" => liquidations(raw, post).await,
        "liquidation_levels" => timeout(limit, liquidation_levels(raw, post)).await.unwrap_or_else(|e| Err(ask(e))),
        "pine_read" => crate::mcp_scripts::read(raw, auth.to_owned(), post).await,
        "pine_write" => crate::mcp_scripts::write(raw, auth.to_owned(), post).await,
        "edgar" => edgar(raw, post).await,
        _ => return None,
    })
}

async fn chart_bars(raw: Value, post: &Post) -> Result<Value, String> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Args {
        limit: Option<i64>,
    }
    let a: Args = args(&raw)?;
    let limit = match a.limit.unwrap_or(0) {
        0 => 200,
        n => n.clamp(1, 5000) as usize,
    };
    on_model(post, move |m| json!(m.api_bars(limit))).await
}

async fn footprint(raw: Value, post: &Post) -> Result<Value, String> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Args {
        time: i64,
    }
    let a: Args = args(&raw)?;
    on_model(post, move |m| m.mcp_footprint(a.time)).await?
}

impl Model {
    /// The footprint of the active chart's bar opening at `time`, 0 its newest.
    fn mcp_footprint(&mut self, time: i64) -> Result<Value, String> {
        let none = || "the active chart shows no footprint: set its chart type to 足迹图 (footprint) first".to_string();
        let id = self.active_id();
        self.on(id, |m| {
            let iv_ms = m.interval_ms();
            let c = m.c_mut().ok_or_else(none)?;
            let newest = c.live().last().map(|b| b.t).ok_or_else(none)?;
            let t = if time == 0 { newest } else { time };
            let (symbol, interval) = (c.symbol.clone(), c.interval.clone());
            let fp = c.fp.as_mut().ok_or_else(none)?;
            let (complete, step) = (fp.complete(t, iv_ms), fp.step);
            let Some(bar) = fp.bars.get_mut(&t) else {
                return Err(format!("no trades in the footprint for the bar opening at {t} yet"));
            };
            let (levels, poc) = bar.levels(1);
            let price = |key: i64| key as f64 * step;
            let mut out = json!({
                "symbol": symbol, "interval": interval, "time": t, "complete": complete, "rowStep": step,
                "bought": bar.buy, "sold": bar.sell, "delta": bar.buy - bar.sell,
                "poc": levels.get(poc).map_or(0.0, |l| price(l.key)),
            });
            // highest first, as the chart reads
            out["levels"] = levels
                .iter()
                .rev()
                .map(|l| {
                    let mut v = json!({"price": price(l.key), "soldIntoBid": l.row.bid, "boughtAtAsk": l.row.ask});
                    if l.buy_hot {
                        v["buyImbalance"] = true.into();
                    }
                    if l.sell_hot {
                        v["sellImbalance"] = true.into();
                    }
                    v
                })
                .collect::<Vec<_>>()
                .into();
            Ok(out)
        })
        .unwrap_or_else(|| Err(none()))
    }
}

async fn edgar(raw: Value, post: &Post) -> Result<Value, String> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Args {
        method: String,
        company: String,
    }
    let a: Args = args(&raw)?;
    crate::agent_edgar::fetch(post, &a.method, &a.company).await.map_err(|f| format!("{}: {}", f.kind, f.message))
}

/// Whether `sym` is one of Binance's USDⓈ-M perpetuals.
fn binance_perp(sym: &str) -> bool {
    market::exchange_of(sym).is_some_and(|e| e.prefix.is_empty())
        && market::is_perp(sym)
        && !market::is_yahoo(sym)
        && !market::is_eastmoney(sym)
}

fn not_perp(sym: &str) -> String {
    format!("{sym} is no Binance USDⓈ-M perpetual (name one as BTCUSDT.P)")
}

async fn gex_report(raw: Value, post: &Post) -> Result<Value, String> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Args {
        coin: String,
    }
    let a: Args = args(&raw)?;
    let (coin, report, fetch, http, now) = on_model(post, |m| {
        let mut coin = a.coin;
        if coin.is_empty() {
            coin = m.gex_coin(&m.active_cell().symbol);
        }
        if coin.is_empty() {
            coin = "BTC".into();
        }
        let report = (m.gex.coin == coin && m.gex.report.spot > 0.0).then(|| m.gex.report.clone());
        (coin, report, m.gex.fetch.clone(), m.http.clone(), m.now())
    })
    .await?;
    if coin != "BTC" && coin != "ETH" {
        return Err(format!("coin {coin:?}: BTC or ETH"));
    }
    let r = match report {
        Some(r) => r,
        None => {
            let opts = match fetch {
                Some(fetch) => fetch(coin.clone()).await,
                None => market::deribit::deribit_options(&http, &coin).await,
            };
            build_gex(&coin, &opts.map_err(|e| format!("{e:#}"))?, now)
        }
    };
    let levels: Vec<Value> = r.levels.iter().map(|l| json!({"name": gex_level_name(l), "price": l.price, "gexUsdPer1Pct": l.gex})).collect();
    let mut out = json!({"coin": coin, "indexPrice": r.spot, "gexAtPriceUsdPer1Pct": r.at_price, "levels": levels, "at": r.at});
    if r.flip != 0.0 {
        out["zeroGammaPrice"] = json!(r.flip);
    }
    Ok(out)
}

impl Model {
    /// `sym` or the active chart's market, a Binance perpetual.
    fn mcp_symbol(&self, sym: String) -> Result<String, String> {
        let sym = if sym.is_empty() { self.active_cell().symbol.clone() } else { sym };
        if binance_perp(&sym) { Ok(sym) } else { Err(not_perp(&sym)) }
    }
}

/// The perpetual a tool reads and where its derivatives come from.
async fn perp(post: &Post, sym: String) -> Result<(String, Arc<market::Perp>, Vec<deriv::Point>), String> {
    on_model(post, |m| {
        let sym = m.mcp_symbol(sym)?;
        // the polls a chart of it has, if one does
        let mut polled: Vec<deriv::Point> = Vec::new();
        for f in m.all_cells().filter_map(|c| c.deriv.as_ref()) {
            if f.sym == sym && f.live.len() > polled.len() {
                polled = f.live.clone();
            }
        }
        Ok((sym, Arc::new(market::Perp::new(m.http.clone())), polled))
    })
    .await?
}

/// The half hour that seeds the regimes: open interest every 5 minutes with
/// the price of the minute before it.
async fn seed_points(src: &market::Perp, sym: &str) -> anyhow::Result<Vec<deriv::Point>> {
    let hist = src.open_interest_hist(sym, "5m", 0, 7).await?;
    let bars = src.klines(sym, "1m", 0, 60).await?;
    Ok(hist
        .iter()
        .filter_map(|h| bars.iter().find(|b| b.t + 60_000 == h.t).map(|b| deriv::Point { t: h.t, oi: h.oi, price: b.c }))
        .collect())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PerpArgs {
    symbol: String,
    window: Option<String>,
}

async fn derivatives(raw: Value, post: &Post) -> Result<Value, String> {
    let a: PerpArgs = args(&raw)?;
    let (sym, src, mut points) = perp(post, a.symbol).await?;
    let e = |e: anyhow::Error| format!("{e:#}");
    let oi = src.open_interest(&sym).await.map_err(e)?;
    let f = src.funding(&sym).await.map_err(e)?;
    let hours = src.funding_hours(&sym).await.map_err(e)?;
    if points.is_empty() {
        points = seed_points(&src, &sym).await.map_err(e)?;
    }
    if points.last().is_none_or(|p| p.t < oi.t) {
        points.push(deriv::Point { t: oi.t, oi: oi.oi, price: f.mark });
    }
    let mut regimes = serde_json::Map::new();
    for (name, ms) in REGIME_WINDOWS {
        let change = deriv::window_change(&points, ms).map_or(Value::Null, |c| {
            json!({"regime": REGIME_KEYS[c.regime as usize], "priceChangePct": c.price * 100.0, "oiChangePct": c.oi * 100.0, "oiDelta": c.oi_delta})
        });
        regimes.insert(name.into(), change);
    }
    let basis = deriv::basis_bps(f.mark, f.index);
    Ok(json!({
        "symbol": sym, "time": oi.t,
        "openInterest": oi.oi, "openInterestUsdt": oi.oi * f.mark,
        "markPrice": f.mark, "indexPrice": f.index, "basisBps": if basis.is_nan() { 0.0 } else { basis },
        "fundingRate": f.rate, "fundingIntervalHours": hours,
        "fundingRate8h": deriv::funding_8h(f.rate, hours), "fundingAnnualized": deriv::annualized(f.rate, hours),
        "nextFundingTime": f.next,
        "regimes": regimes,
        "regimeNote": "price moves under 0.05% or open interest moves under 0.1% count as flat; null: not enough history yet",
    }))
}

async fn liquidations(raw: Value, post: &Post) -> Result<Value, String> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Args {
        symbol: String,
        minutes: Option<i64>,
        limit: Option<i64>,
    }
    let a: Args = args(&raw)?;
    let minutes = a.minutes.unwrap_or(60).clamp(1, 1440);
    let limit = a.limit.unwrap_or(50).clamp(0, 500) as usize;
    on_model(post, move |m| {
        let sym = m.mcp_symbol(a.symbol)?;
        let Some(f) = m.liqs.feeds.get(&sym) else {
            return Err(format!("Stork Market is not following {sym}'s liquidations: add 订单流 › 爆仓 (LIQ) to a chart of it, or a 大额爆仓 alert on it"));
        };
        let now = m.now();
        let since = now - minutes * 60_000;
        let (mut longs, mut shorts) = (0.0, 0.0);
        let mut recent = Vec::new();
        for l in f.list.iter().rev() {
            if l.t >= since {
                if l.long {
                    longs += l.notional;
                } else {
                    shorts += l.notional;
                }
            }
            if recent.len() < limit {
                recent.push(json!({"time": l.t, "side": if l.long { "long" } else { "short" }, "price": l.price, "qty": l.qty, "notionalUsdt": l.notional}));
            }
        }
        let mut pace = serde_json::Map::new();
        for (name, ms) in LIQ_WINDOWS {
            let p = deriv::pace_of(&deriv::buckets(&f.list, ms, 20, now), deriv::cascade_floor(ms));
            pace.insert(name.into(), ["quiet", "active", "cascade"][p as usize].into());
        }
        Ok(json!({
            "symbol": sym, "followingSince": f.since, "count": f.list.len(),
            "windowMinutes": minutes, "longsUsdt": longs, "shortsUsdt": shorts,
            "pace": pace, "recent": recent,
            "note": "Binance sends at most one liquidation a second for a market: a sample, not every one. A cascade: the newest bucket at least 5 times the median of the non-empty ones before it and over $250K a minute.",
        }))
    })
    .await?
}

/// The estimated levels over a window, as the chart's map works them out.
async fn load_map(src: &market::Perp, sym: &str, w: LiqMapWindow) -> anyhow::Result<deriv::Map> {
    let klines = src.klines(sym, w.period, 0, w.bars + 1).await?;
    let hist = src.open_interest_hist(sym, w.period, 0, (w.bars + 1).min(500)).await?;
    let mut bars: Vec<deriv::LevelBar> = klines
        .iter()
        .filter(|b| b.h > 0.0 && b.l > 0.0 && b.c > 0.0)
        .map(|b| deriv::LevelBar { t: b.t, h: b.h, l: b.l, c: b.c, v: b.v, buy: b.buy, ..Default::default() })
        .collect();
    let samples: Vec<deriv::OiSample> = hist.iter().map(|h| deriv::OiSample { t: h.t, oi: h.oi }).collect();
    deriv::attach_oi(&mut bars, &samples, w.period_ms);
    match deriv::price_range(&bars) {
        Some(r) if bars.len() >= 2 => Ok(deriv::build_map(&bars, r, LIQ_MAP_BINS)),
        _ => Ok(deriv::Map::default()),
    }
}

async fn liquidation_levels(raw: Value, post: &Post) -> Result<Value, String> {
    let a: PerpArgs = args(&raw)?;
    let window = a.window.unwrap_or_else(|| "24h".into());
    let Some(w) = LIQ_MAP_WINDOWS.iter().find(|w| w.name == window) else {
        return Err(format!("window {window:?}: 12h, 24h, 3d or 7d"));
    };
    let (sym, src, _) = perp(post, a.symbol).await?;
    let e = |e: anyhow::Error| format!("{e:#}");
    let m = load_map(&src, &sym, *w).await.map_err(e)?;
    let f = src.funding(&sym).await.map_err(e)?;
    let c = deriv::summarize_clusters(&m, f.mark, 2);
    let band = |c: Option<deriv::Cluster>| {
        c.map_or(Value::Null, |c| json!({"price": c.price, "notionalUsdt": c.notional, "distancePct": (c.price / f.mark - 1.0) * 100.0}))
    };
    Ok(json!({
        "symbol": sym, "window": window, "markPrice": f.mark,
        "shortsAbove": band(c.above), "longsBelow": band(c.below),
        "longsWaitingUsdt": c.long_total, "shortsWaitingUsdt": c.short_total,
        "priceRange": [m.range.min, m.range.max], "bins": m.bins, "bars": m.times.len(),
        "model": "estimated: open interest added over each bar entered at (high+low+close)/3, split by taker buy share, over 10/25/50/100x leverage weighted .25/.30/.25/.20, maintenance margin 0.4%; a level clears once price trades through it and shrinks as open interest falls",
    }))
}
