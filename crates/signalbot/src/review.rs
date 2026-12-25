//! Yesterday's signals, in the morning (review.go).

use chrono::{TimeDelta, Timelike};
use rb_market::Feed;

use crate::{
    Bot, Record, Time, beijing,
    paper::{load, outcome, r_multiple},
    scanner::{midnight, write_private},
    telegram::Photo,
};

/// When, in Beijing, yesterday's signals come back.
pub const REVIEW_AT: u32 = 9;

impl Bot {
    /// Sends yesterday's signals once the morning comes: what was chosen, how
    /// each went, and the charts of how they went. reviewed.txt keeps the last
    /// day sent, so a restart does not send it twice.
    pub(crate) async fn send_review(&mut self) -> anyhow::Result<()> {
        let now = (self.now)().with_timezone(&beijing());
        if now.hour() < REVIEW_AT {
            return Ok(());
        }
        let today = midnight(now);
        let day = today - TimeDelta::days(1);
        let mark = self.dir.join("reviewed.txt");
        let last = std::fs::read_to_string(&mark).unwrap_or_default();
        let date = day.format("%Y-%m-%d").to_string();
        if last.trim() >= date.as_str() {
            return Ok(());
        }
        let rs: Vec<Record> = load(&self.dir, Some(day)).into_iter().filter(|r| r.signal.at < today && r.msg != 0).collect();
        if !rs.is_empty() {
            self.api.send_text(self.chat, &review(day, &rs)).await?;
            if self.chart.is_some()
                && let Err(e) = self.charts(&rs).await
            {
                eprintln!("review charts: {e:#}");
            }
        }
        write_private(&mark, date.as_bytes())?;
        Ok(())
    }

    // Sends how each went: the plan with the bars after it, up to its end and a
    // little more, ten to an album.
    async fn charts(&self, rs: &[Record]) -> anyhow::Result<()> {
        let Some(chart) = self.chart.clone() else { return Ok(()) };
        let tmp = tempfile::Builder::new().prefix("review").tempdir()?;
        let mut ps = Vec::new();
        for r in rs {
            let s = &r.signal;
            let (mut end, mut label) = ((self.now)(), "还没走完".to_owned());
            if let Some(x) = &r.plan {
                end = x.at;
                label = format!("照计划：{}", outcome(s.short, s.entry, s.stop, s.at, x));
            }
            if let Some((p, x)) = r.paper.as_ref().and_then(|p| Some((p, p.exit.as_ref()?))) {
                end = x.at;
                label = format!("模拟单{}", outcome(s.short, p.fill, s.stop, p.at, x));
            }
            // 90 bars before the signal, all after it up to the end and 12 more
            let after = (end - s.at).num_milliseconds() / 300_000 + 12;
            let stop = (s.at.timestamp_millis() + after * 300_000).min((self.now)().timestamp_millis());
            let limit = (90 + after).clamp(0, 1500) as usize;
            let bars = self.perp.klines(&format!("{}.P", s.symbol), "5m", stop, limit).await?;
            let file = tmp.path().join(format!("{}.png", s.id));
            chart(&bars, s, &label, &file)?;
            let caption = format!("{} {label}", s.at.with_timezone(&beijing()).format("%H:%M"));
            ps.push(Photo { path: file, caption });
        }
        for album in ps.chunks(10) {
            if let [p] = album {
                self.api.send_photo(self.chat, &p.path, &p.caption, None).await?;
            } else {
                self.api.send_album(self.chat, album).await?;
            }
        }
        Ok(())
    }
}

/// The day's signals in words: each, then what the owner's picks made against
/// the ones they let go.
pub fn review(day: Time, rs: &[Record]) -> String {
    let n = |c: &str| rs.iter().filter(|r| r.choice == c).count();
    let mut sb = format!(
        "昨天（{}）的信号复盘\n共 {} 条：下单 {}、不下 {}、稍等 {}、过期 {}\n",
        day.format("%m-%d"),
        rs.len(),
        n("do"),
        n("skip"),
        n("wait"),
        n("expired")
    );
    let (mut took, mut left, mut open) = (Vec::new(), Vec::new(), 0);
    for r in rs {
        let s = &r.signal;
        let side = if s.short { "做空" } else { "做多" };
        sb += &format!("\n{} {side} · ", s.at.with_timezone(&beijing()).format("%H:%M"));
        sb += match r.choice.as_str() {
            "do" => "你：下单",
            "skip" => "你：不下",
            "wait" => "你：稍等",
            "expired" | "" => "没回",
            _ => "",
        };
        if !r.note.is_empty() {
            sb += &format!("（{}）", r.note);
        }
        match (&r.paper, &r.plan) {
            (Some(p), _) if p.exit.is_some() => {
                let x = p.exit.as_ref().expect("checked");
                took.push(r_multiple(s.short, p.fill, s.stop, x));
                sb += &format!(" → 模拟单{}", outcome(s.short, p.fill, s.stop, p.at, x));
            }
            (Some(_), _) => {
                open += 1;
                sb += " → 模拟单还拿着";
            }
            (None, Some(x)) => {
                left.push(r_multiple(s.short, s.entry, s.stop, x));
                sb += &format!(" → 照计划：{}", outcome(s.short, s.entry, s.stop, s.at, x));
            }
            (None, None) => {
                open += 1;
                sb += " → 还没走完";
            }
        }
    }
    sb += "\n";
    if !took.is_empty() {
        sb += &format!("\n你下的 {} 笔：合计 {:+.1}R", took.len(), took.iter().sum::<f64>());
    }
    if !left.is_empty() {
        sb += &format!("\n你没下的 {} 条，照计划做合计 {:+.1}R", left.len(), left.iter().sum::<f64>());
    }
    if open > 0 {
        sb += &format!("\n还有 {open} 条没走完，走完了会在原消息上写结果");
    }
    sb
}
