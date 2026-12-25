//! Compiles and runs Pine Script v5/v6 snippets on synthetic bars to reproduce
//! compatibility issues offline (Go's cmd/pinecheck).
//!
//! ```sh
//! pinecheck script.pine
//! pinecheck -markdown < issue.md
//! pinecheck - < script.pine
//! ```

use std::fmt::Write as _;
use std::io::Read;
use std::time::{Duration, Instant};

use rb_pine::{Bar, Env, LogEntry, RunError, compile};

fn main() {
    let (mut bars_n, mut updates, mut markdown) = (600usize, 0usize, false);
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let flag = a.strip_prefix("--").or_else(|| a.strip_prefix('-')).filter(|f| !f.is_empty());
        let Some(flag) = flag.filter(|_| files.is_empty()) else {
            files.push(a);
            continue;
        };
        let (name, inline) = match flag.split_once('=') {
            Some((n, v)) => (n, Some(v.to_owned())),
            None => (flag, None),
        };
        let mut number = || {
            let v = inline.clone().or_else(|| args.next()).unwrap_or_default();
            v.parse::<i64>().map(|n| n.max(0) as usize).unwrap_or_else(|_| usage(&format!("invalid value {v:?} for -{name}")))
        };
        match name {
            "bars" => bars_n = number(),
            "updates" => updates = number(),
            "markdown" => markdown = inline.as_deref() != Some("false"),
            _ => usage(&format!("flag provided but not defined: -{name}")),
        }
    }
    let src = read_input(&files).unwrap_or_else(|e| usage(&e.to_string()));
    let snippets = if markdown {
        let blocks = extract_pine_blocks(&src);
        if blocks.is_empty() {
            println!("No ```pine / ```pinescript code blocks found.");
            return;
        }
        blocks
    } else {
        vec![src]
    };
    let bars = synthetic_bars(bars_n);
    let mut failed = false;
    for (i, code) in snippets.iter().enumerate() {
        if snippets.len() > 1 {
            println!("### Snippet {}\n", i + 1);
        }
        let res = check_snippet(code, &bars, updates);
        print!("{}", res.format());
        if snippets.len() > 1 && i < snippets.len() - 1 {
            println!();
        }
        failed |= res.compile_err.is_some() || res.run_err.is_some();
    }
    if failed {
        std::process::exit(1);
    }
}

fn usage(msg: &str) -> ! {
    eprintln!("pinecheck: {msg}");
    std::process::exit(2)
}

#[derive(Default)]
struct Report {
    title: String,
    version: i64,
    is_strategy: bool,
    plots: usize,
    shapes: usize,
    tables: usize,
    logs: Vec<LogEntry>,
    warnings: Vec<String>,
    compile_err: Option<String>,
    run_err: Option<RunError>,
    compile_dur: Duration,
    run_dur: Duration,
    bars: usize,
    update_durs: Vec<Duration>,
}

fn check_snippet(src: &str, bars: &[Bar], updates: usize) -> Report {
    let t0 = Instant::now();
    let compiled = compile(src);
    let mut res = Report { compile_dur: t0.elapsed(), bars: bars.len(), ..Report::default() };
    let s = match compiled {
        Ok(s) => s,
        Err(e) => {
            res.compile_err = Some(e.to_string());
            return res;
        }
    };
    res.title = s.title.clone();
    res.version = s.version;
    res.is_strategy = s.is_strategy;
    res.plots = s.plots.len();
    res.shapes = s.shapes.len();
    res.warnings = s.warnings.iter().map(|w| w.to_string()).collect();
    let env = Env {
        tick: 0.01,
        ticker: "BTCUSDT".into(),
        interval_ms: 3_600_000,
        period: "60".into(),
        last_closed: updates == 0,
        ..Env::default()
    };
    let mut bars = bars.to_vec();
    let t1 = Instant::now();
    let mut m = s.run(None, &bars, &[], 0, env.clone());
    res.run_dur = t1.elapsed();
    for _ in 0..updates {
        if m.err.is_some() {
            break;
        }
        let Some(last) = bars.last_mut() else { break };
        last.c += env.tick;
        last.h = last.h.max(last.c);
        let t1 = Instant::now();
        let from = bars.len() - 1;
        m = s.run(Some(m), &bars, &[], from, env.clone());
        res.update_durs.push(t1.elapsed());
    }
    res.run_err = m.err.clone();
    res.tables = m.tables().len();
    res.logs = std::mem::take(&mut m.logs);
    res
}

/// d rounded to the microsecond.
fn dur(d: Duration) -> Duration {
    Duration::from_micros(((d.as_nanos() + 500) / 1000) as u64)
}

impl Report {
    fn format(&self) -> String {
        let mut b = String::new();
        if let Some(e) = &self.compile_err {
            let _ = writeln!(b, "Status: COMPILE ERROR ({:?})", dur(self.compile_dur));
            let _ = writeln!(b, "Error: {e}");
            return b;
        }
        let kind = if self.is_strategy { "strategy" } else { "indicator" };
        let status = if self.run_err.is_some() { "RUNTIME ERROR" } else { "OK" };
        let _ = writeln!(
            b,
            "Status: {status} ({:?} compile, {:?} run on {} bars)",
            dur(self.compile_dur),
            dur(self.run_dur),
            self.bars
        );
        let title = rb_lang::go::quote(&self.title);
        if let Some(e) = &self.run_err {
            let _ = writeln!(b, "Script: {title} (v{} {kind})", self.version);
            let _ = writeln!(b, "Error (bar {}): {}", e.bar, e.msg);
        } else {
            let _ = writeln!(
                b,
                "Script: {title} (v{} {kind}, {} plots, {} shapes, {} tables)",
                self.version, self.plots, self.shapes, self.tables
            );
        }
        if !self.update_durs.is_empty() {
            let mut d = self.update_durs.clone();
            d.sort();
            let _ = writeln!(
                b,
                "Live updates: {} ({:?} median, {:?} min, {:?} max)",
                d.len(),
                dur(d[d.len() / 2]),
                dur(d[0]),
                dur(d[d.len() - 1])
            );
        }
        if !self.logs.is_empty() {
            const SHOWN: usize = 20;
            let _ = writeln!(b, "Logs ({}, newest {}):", self.logs.len(), SHOWN.min(self.logs.len()));
            for l in &self.logs[self.logs.len().saturating_sub(SHOWN)..] {
                let _ = writeln!(b, "- [{}] bar {}: {}", l.level, l.bar, l.msg);
            }
        }
        if !self.warnings.is_empty() {
            let _ = writeln!(b, "Warnings ({}):", self.warnings.len());
            for w in &self.warnings {
                let _ = writeln!(b, "- {w}");
            }
        }
        b
    }
}

fn read_input(args: &[String]) -> std::io::Result<String> {
    match args.first().map(String::as_str) {
        None | Some("-") => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            Ok(s)
        }
        Some(path) => Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned()),
    }
}

/// Fenced ```pine / ```pinescript / ```pinescript5 / ```pinescript6 blocks (or
/// any fenced block containing //@version=) out of Markdown.
fn extract_pine_blocks(md: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let md = md.replace("\r\n", "\n");
    let (mut in_block, mut tag, mut cur) = (false, String::new(), Vec::new());
    for line in md.split('\n') {
        let trimmed = line.trim();
        if !in_block {
            if let Some(rest) = trimmed.strip_prefix("```") {
                in_block = true;
                tag = rest.trim().to_lowercase();
                cur.clear();
            }
            continue;
        }
        if trimmed.starts_with("```") {
            let code = cur.join("\n").trim().to_owned();
            let pine = tag == "pine" || tag.starts_with("pinescript");
            if !code.is_empty() && (pine || tag.is_empty() && code.contains("//@version=")) {
                blocks.push(code);
            }
            in_block = false;
            continue;
        }
        cur.push(line);
    }
    blocks
}

/// Go's math/rand/v2 PCG, so that the bars are pinecheck's own.
struct Pcg(u128);

impl Pcg {
    fn float64(&mut self) -> f64 {
        const MUL: u128 = (2549297995355413924u128 << 64) | 4865540595714422341;
        const INC: u128 = (6364136223846793005u128 << 64) | 1442695040888963407;
        const CHEAP: u64 = 0xda942042e4dd58b5;
        self.0 = self.0.wrapping_mul(MUL).wrapping_add(INC);
        let (mut hi, lo) = ((self.0 >> 64) as u64, self.0 as u64);
        hi ^= hi >> 32;
        hi = hi.wrapping_mul(CHEAP);
        hi ^= hi >> 48;
        hi = hi.wrapping_mul(lo | 1);
        ((hi << 11) >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn synthetic_bars(n: usize) -> Vec<Bar> {
    let n = n.max(10);
    let mut r = Pcg((1u128 << 64) | 2);
    const IV: i64 = 3_600_000;
    let end = 1_760_000_000_000i64 / IV * IV;
    let mut price = 80000.0;
    (0..n)
        .map(|i| {
            let o: f64 = price;
            let c = o * (1.0 + (r.float64() - 0.5) * 0.012);
            price = c;
            let h = o.max(c) * (1.0 + r.float64() * 0.004);
            let l = o.min(c) * (1.0 - r.float64() * 0.004);
            Bar { t: end - (n - 1 - i) as i64 * IV, o, c, h, l, v: 200.0 + r.float64() * 1800.0, ..Bar::default() }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_pine_blocks() {
        let md = "Issue body\n```pine\n//@version=5\nindicator(\"T\")\nplot(close)\n```\ntext\n```go\npackage x\n```\n```\n//@version=6\nindicator(\"U\")\nplot(ta.sma(close, 14))\n```\n";
        let got = extract_pine_blocks(md);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[0].contains("indicator(\"T\")") && got[1].contains("indicator(\"U\")"), "{got:?}");
    }

    #[test]
    fn live_updates() {
        let bars = synthetic_bars(100);
        let before = bars.clone();
        let r = check_snippet(
            "//@version=5\nindicator(\"Live\")\nplot(close)\nif barstate.islast\n    log.info(str.tostring(close, \"#.00\"))\n",
            &bars,
            5,
        );
        assert!(r.compile_err.is_none() && r.run_err.is_none() && r.update_durs.len() == 5, "{}", r.format());
        let want = format!("{:.2}", before[before.len() - 1].c + 0.05);
        assert!(r.logs.len() == 1 && *r.logs[0].msg == *want, "{:?}, want close {want}", r.logs);
        assert_eq!(bars, before);
        assert!(r.format().contains("Live updates: 5"));
    }

    #[test]
    fn live_runtime_error() {
        let bars = synthetic_bars(10);
        let src = format!(
            "//@version=5\nindicator(\"Live failure\")\nif barstate.islast and close > {:.10}\n    runtime.error(\"live update failed\")\nplot(close)\n",
            bars[bars.len() - 1].c + 0.005
        );
        let r = check_snippet(&src, &bars, 5);
        assert!(r.compile_err.is_none() && r.run_err.is_some() && r.update_durs.len() == 1, "{}", r.format());
        assert!(r.format().contains("live update failed"));
    }

    #[test]
    fn ok_and_error() {
        let bars = synthetic_bars(100);
        let ok = check_snippet("//@version=5\nindicator(\"SMA\", overlay=true)\nplot(ta.sma(close, 14))\n", &bars, 0);
        assert!(ok.compile_err.is_none() && ok.run_err.is_none() && ok.plots == 1, "{}", ok.format());
        let bad = check_snippet("//@version=5\nindicator(\"Bad\")\nplot(nonexistent_fn(close))\n", &bars, 0);
        assert!(bad.compile_err.is_some(), "{}", bad.format());
    }
}
