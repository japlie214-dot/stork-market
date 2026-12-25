//! Looks at each 5m bar as it closes (scanner.go).

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::Context as _;
use chrono::{Datelike, NaiveTime, TimeDelta, TimeZone, Timelike, Weekday};
use rb_market::{Bar, Feed, Perp};

use crate::{
    Chart, Clock, Coach, Signal, Time, beijing,
    paper::{RISK, Record, files, load},
    scan::{Setup, scan},
    unix_ms,
};

const PERP_ID: &str = "ETHUSDC.P";
/// The hour, Beijing, before which nothing is sent: the owner sleeps.
pub const SEND_FROM: u32 = 9;
/// The hour from which a day without a clean signal yet gets the next setup,
/// faults and all, so that each day has one.
pub const FALLBACK_FROM: u32 = 18;

/// Looks at each 5m bar of ETHUSDC.P as it closes and puts the setups worth
/// sending in the inbox, chart and Claude's reason with them.
pub struct Scanner {
    pub dir: PathBuf,
    pub perp: Perp,
    pub chart: Chart,
    pub coach: Coach,
    pub now: Clock,
}

impl Scanner {
    /// Scans a few seconds after each 5m bar closes, until dropped.
    pub async fn run(&self) {
        loop {
            let now = (self.now)();
            let ms = now.timestamp_millis();
            let next = ms.div_euclid(300_000) * 300_000 + 305_000;
            tokio::time::sleep(Duration::from_millis((next - ms).max(0) as u64)).await;
            if let Err(e) = self.once(false).await {
                eprintln!("scan: {e:#}");
            }
        }
    }

    /// Scans the bars up to the one that just closed and sends a setup on it if
    /// it is clean, or the day's fallback. `test` sends the latest setup
    /// whatever its time, to try the whole way through.
    pub async fn once(&self, test: bool) -> anyhow::Result<()> {
        let mut b = self.perp.klines(PERP_ID, "5m", 0, 1500).await?;
        let now = (self.now)();
        while b.last().is_some_and(|b| b.t + 5 * 60_000 > now.timestamp_millis()) {
            b.pop(); // still open
        }
        let mut ss = scan(&b);
        let Some(s) = ss.pop() else { return Ok(()) };
        let mut kind = format!("趋势回调 · {}段", s.legs);
        let hour = now.with_timezone(&beijing()).hour();
        if test {
            kind = format!("测试 · {kind}");
        } else if Some(s.bar) != b.last().map(|b| b.t) || hour < SEND_FROM {
            return Ok(());
        } else if !s.faults.is_empty() {
            if hour < FALLBACK_FROM || self.sent_today(now) {
                return Ok(());
            }
            kind = format!("保底 · {kind}");
        }
        self.push(&b, s, kind, test).await
    }

    // Whether a signal went out today, or waits in the inbox.
    fn sent_today(&self, now: Time) -> bool {
        !files(&self.dir.join("inbox"), "json").is_empty() || load(&self.dir, Some(midnight(now))).iter().any(|r| r.msg != 0)
    }

    /// Draws `s` and leaves it in the inbox, for the bot to send at once; then
    /// has Claude read the chart, some 15 s, and leaves the reason beside it
    /// (inbox/<id>.reason), for the bot to add to the message. The chart goes
    /// straight to sent/, where it stays while Claude reads it. Files are
    /// written whole, so the bot never reads half of one.
    async fn push(&self, b: &[Bar], s: Setup, kind: String, test: bool) -> anyhow::Result<()> {
        let now = (self.now)();
        let at = unix_ms(s.bar + 5 * 60_000);
        let mut sig = Signal {
            id: at.format("%Y%m%d-%H%M").to_string(),
            symbol: "ETHUSDC".into(),
            short: s.short,
            entry: s.entry,
            stop: s.stop,
            target: s.target,
            qty: RISK / (s.entry - s.stop).abs(),
            risk: RISK,
            setup: kind,
            at,
            bar: s.bar,
            faults: s.faults,
            warnings: red_lines(now, &load(&self.dir, Some(midnight(now)))),
            ..Default::default()
        };
        if test {
            sig.id += &format!("-test{}", now.with_timezone(&beijing()).format("%H%M%S"));
        }
        let i = b.iter().rposition(|x| x.t == s.bar).context("the signal's bar is gone")?;
        let (inbox, sent) = (self.dir.join("inbox"), self.dir.join("sent"));
        std::fs::create_dir_all(&inbox)?;
        std::fs::create_dir_all(&sent)?;
        let image = sent.join(format!("{}.png", sig.id));
        sig.image = image.to_string_lossy().into_owned();
        (self.chart)(&b[i.saturating_sub(85)..=i], &sig, "", &image).context("chart")?;
        write_whole(&inbox.join(format!("{}.json", sig.id)), &serde_json::to_vec_pretty(&sig)?)?;
        let t0 = Instant::now();
        let handed = (self.now)() - at;
        let reason = self.coach.reason(&sig, &image).await.unwrap_or_else(|e| {
            eprintln!("{}: {e:#}", sig.id);
            "（这条 Claude 没看成图，只有计划）".into()
        });
        eprintln!(
            "{}: 收盘后 {:.1}s 交给机器人，Claude 又用了 {:.1}s",
            sig.id,
            handed.num_milliseconds() as f64 / 1000.0,
            t0.elapsed().as_secs_f64()
        );
        write_whole(&inbox.join(format!("{}.reason", sig.id)), reason.as_bytes())
    }
}

pub(crate) fn midnight(t: Time) -> Time {
    let day = t.with_timezone(&beijing()).date_naive().and_time(NaiveTime::MIN);
    beijing().from_local_datetime(&day).single().expect("a fixed offset")
}

pub(crate) fn write_whole(file: &Path, data: &[u8]) -> anyhow::Result<()> {
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    write_private(Path::new(&tmp), data)?;
    std::fs::rename(&tmp, file)?;
    Ok(())
}

// Writes a file only its owner can read (Go's mode 0600).
pub(crate) fn write_private(file: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(file)?.write_all(data)
}

/// The owner's red lines a trade now would cross, as the journal's
/// 00_当前作战红线 has them; their paper trades of today count.
pub(crate) fn red_lines(now: Time, today: &[Record]) -> Vec<String> {
    let t = now.with_timezone(&beijing());
    let mut w = Vec::new();
    if t.weekday() == Weekday::Thu && t.hour() >= 20 {
        w.push("周四 20 点后：白天有利润就关盘（红线 2）".to_owned());
    }
    if (21 * 60..22 * 60 + 30).contains(&(t.hour() * 60 + t.minute())) {
        w.push("21:00–22:30 美盘冷冻期，不开新仓".to_owned());
    }
    let papers: Vec<_> = today.iter().filter_map(|r| r.paper.as_ref()).collect();
    let stop = papers.iter().filter_map(|p| p.exit.as_ref()).filter(|x| x.kind == "loss").map(|x| x.at).max();
    if papers.len() >= 2 {
        w.push(format!("今天已经下了 {} 笔，每天不超过 2 笔", papers.len()));
    }
    if let Some(d) = stop.map(|s| now - s).filter(|&d| d < TimeDelta::minutes(20)) {
        w.push(format!("上一笔止损才 {} 分钟，冷却 20 分钟（红线 3）", d.num_minutes()));
    }
    w
}
