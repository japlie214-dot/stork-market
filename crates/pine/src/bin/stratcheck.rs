//! Runs a shipped strategy script over real Binance history and prints its
//! backtest statistics. A development tool for validating that a built-in
//! strategy works before shipping it (Go's cmd/stratcheck).
//!
//! ```sh
//! stratcheck -file assets/indicators/strat_trend.pine -symbol BTCUSDT -interval 4h -pages 3
//! ```

use std::time::Duration;

use rb_market::binance::Binance;
use rb_market::feed::Feed;
use rb_market::interval::parse_interval;
use rb_pine::{Bar, Env, compile};

#[tokio::main]
async fn main() {
    let (mut file, mut symbol, mut interval, mut pages) = (String::new(), "BTCUSDT".to_owned(), "4h".to_owned(), 3u32);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let flag = a.trim_start_matches('-');
        let (name, inline) = match flag.split_once('=') {
            Some((n, v)) => (n, Some(v.to_owned())),
            None => (flag, None),
        };
        // The HTTP client takes the system's proxy as it is.
        if name == "proxy" {
            continue;
        }
        let Some(v) = inline.or_else(|| args.next()) else { usage(&format!("flag needs a value: -{name}")) };
        match name {
            "file" => file = v,
            "symbol" => symbol = v,
            "interval" => interval = v,
            "pages" => pages = v.parse().unwrap_or_else(|_| usage(&format!("invalid value {v:?} for -pages"))),
            _ => usage(&format!("flag provided but not defined: -{name}")),
        }
    }
    if file.is_empty() {
        usage("-file is required");
    }
    if let Err(e) = run(&file, &symbol, &interval, pages).await {
        eprintln!("stratcheck: {e}");
        std::process::exit(1);
    }
}

fn usage(msg: &str) -> ! {
    eprintln!("stratcheck: {msg}");
    std::process::exit(2)
}

async fn run(file: &str, symbol: &str, interval: &str, pages: u32) -> anyhow::Result<()> {
    let src = std::fs::read_to_string(file)?;
    let script = compile(&src).map_err(|e| anyhow::anyhow!("{e}"))?;
    anyhow::ensure!(script.is_strategy, "{file} is not a strategy");

    let b = Binance::default();
    let mut bars: Vec<Bar> = Vec::new();
    let mut end = 0;
    for _ in 0..pages {
        let got = tokio::time::timeout(Duration::from_secs(20), b.klines(symbol, interval, end, 1000)).await??;
        let Some(first) = got.first() else { break };
        end = first.t - 1;
        let full = got.len() >= 1000;
        let mut page = got;
        page.append(&mut bars);
        bars = page;
        if !full {
            break;
        }
    }
    anyhow::ensure!(bars.len() >= 300, "only {} bars", bars.len());

    let env = Env {
        tick: 0.01,
        ticker: symbol.into(),
        interval_ms: parse_interval(interval).map_or(4 * 3_600_000, |i| i.ms()),
        period: interval.into(),
        last_closed: true,
        ..Env::default()
    };
    let m = script.run(None, &bars, &[], 0, env);
    let Some(res) = &m.strategy else { anyhow::bail!("no strategy result") };
    let day = |t: i64| chrono::DateTime::from_timestamp_millis(t).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
    println!("strategy={}  symbol={symbol}  interval={interval}  bars={}", script.title, bars.len());
    println!("range={} .. {}", day(bars[0].t), day(bars[bars.len() - 1].t));
    println!(
        "net={:+.2}%  equity={:.2}  trades={}  win={:.1}%  PF={:.2}  maxDD={:.2}%  sharpe={:.2}",
        res.net_profit_pct,
        res.equity,
        res.total_trades,
        res.win_rate,
        res.profit_factor,
        res.max_drawdown_pct,
        res.sharpe_ratio
    );
    println!("signals={}", res.signals.len());
    Ok(())
}
