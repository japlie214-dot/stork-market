//! Claude's reading of a signal's chart (coach.go).

use std::{
    io::BufRead,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::Context as _;
use chrono::{Datelike, TimeDelta, Utc};
use serde::Deserialize;

use crate::{
    Decision, Signal, beijing,
    paper::{load, outcome},
};

/// Has Claude look at a signal's chart and say, in two or three sentences, what
/// is good or bad in it against the owner's own record (coach.md in the folder:
/// their red lines, what they do right and the mistakes they make) and what
/// they chose on the last signals, in their own words. No labels: the words are
/// how it learns what the owner wants.
#[derive(Debug, Clone, Default)]
pub struct Coach {
    /// The claude command.
    pub claude: String,
    pub model: String,
    /// The bot's folder.
    pub dir: PathBuf,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Answer {
    result: String,
    is_error: bool,
}

const WEEKDAY: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

impl Coach {
    /// Runs Claude on `s` and its chart; it may take a minute.
    pub async fn reason(&self, s: &Signal, chart: &Path) -> anyhow::Result<String> {
        let mut cmd = tokio::process::Command::new(&self.claude);
        cmd.arg("-p")
            .arg(self.prompt(s, chart))
            .args(["--model", &self.model, "--allowedTools", "Read", "--output-format", "json", "--no-session-persistence"])
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(3 * 60), cmd.output())
            .await
            .context("claude: deadline exceeded")?
            .context("claude")?;
        anyhow::ensure!(out.status.success(), "claude: {}", out.status);
        match serde_json::from_slice::<Answer>(&out.stdout) {
            Ok(r) if !r.is_error && !r.result.is_empty() => Ok(r.result.trim().to_owned()),
            _ => {
                let out: String = String::from_utf8_lossy(&out.stdout).chars().take(200).collect();
                anyhow::bail!("claude: {out}")
            }
        }
    }

    pub(crate) fn prompt(&self, s: &Signal, chart: &Path) -> String {
        let side = if s.short { "做空" } else { "做多" };
        let at = s.at.with_timezone(&beijing());
        let mut sb = format!(
            "你在帮一位交易者看 {symbol} 永续 5 分钟图上的一条信号。对方停了一阵子交易，正在靠这些信号重新练盘感：每一条都由对方自己决定下不下。你写两三句理由给对方参考，不替对方做决定。

图：{chart}（用 Read 打开看）。图上是到信号这根为止的 K 线、EMA20（黄线）和 VWAP，盈亏比框是计划的入场、止损和止盈。
计划：{side}，入场 {entry:.2}，止损 {stop:.2}，止盈 {target:.2}（2R）。现在是北京时间 {weekday} {time}。
扫描规则：趋势创新高（低）后回调到 EMA20，第一根收回趋势方向的 K 线收盘入场；止损在回调极值外再加一个回调幅度。
",
            symbol = s.symbol,
            chart = chart.display(),
            entry = s.entry,
            stop = s.stop,
            target = s.target,
            weekday = WEEKDAY[at.weekday().num_days_from_sunday() as usize],
            time = at.format("%m-%d %H:%M"),
        );
        if !s.faults.is_empty() {
            sb += &format!("回测里标记「不做」的情况，这条碰到了：{}（今天没有干净的信号，这是保底推送）。\n", s.faults.join("、"));
        }
        if !s.warnings.is_empty() {
            sb += &format!("按对方的红线，现在：{}。\n", s.warnings.join("；"));
        }
        if let Ok(p) = std::fs::read_to_string(self.dir.join("coach.md")) {
            sb += &format!("\n对方的交易习惯和红线（从对方自己的交易日志整理）：\n---\n{p}\n---\n");
        }
        let h = history(&self.dir, &s.id, 15);
        if !h.is_empty() {
            sb += &format!("\n对方最近对信号的选择和原话，这是理解对方想要什么的主要依据：\n{h}\n");
        }
        sb += "\n要求：中文，不超过 120 字，纯文本，不要 markdown、不要列表、不要开场白。先说图上这笔具体好在哪或差在哪（结构、位置、K 线），再说它碰没碰到对方的红线或常犯的错。不改计划里的数字，不说「建议下单」「建议不下」。";
        sb
    }
}

/// The last `n` signals before `id` and the owner's notes, a line each, oldest
/// first.
fn history(dir: &Path, id: &str, n: usize) -> String {
    let since = (Utc::now() - TimeDelta::days(30)).with_timezone(&beijing());
    let mut lines = Vec::new();
    for r in load(dir, Some(since)) {
        let s = &r.signal;
        if s.id == id || r.msg == 0 {
            continue;
        }
        let side = if s.short { "做空" } else { "做多" };
        let choice = match r.choice.as_str() {
            "do" => "下单",
            "skip" => "不下",
            "wait" => "稍等",
            "expired" => "没回",
            "" => "还没回",
            _ => "",
        };
        let mut line = format!("{} {side}：{choice}", s.at.with_timezone(&beijing()).format("%m-%d %H:%M"));
        if !r.note.is_empty() {
            line += &format!("，原话「{}」", r.note);
        }
        if let Some(x) = &r.plan {
            line += &format!("；计划后来{}", outcome(s.short, s.entry, s.stop, s.at, x));
        }
        lines.push(line);
    }
    lines.drain(..lines.len().saturating_sub(n));
    if let Ok(f) = std::fs::File::open(dir.join("log.jsonl")) {
        let notes: Vec<String> = std::io::BufReader::new(f)
            .lines()
            .map_while(Result::ok)
            .filter_map(|l| serde_json::from_str::<Decision>(&l).ok())
            .filter(|d| d.choice == "note" && d.id.is_empty() && !d.note.is_empty())
            .map(|d| format!("{} 随口说：「{}」", d.at.with_timezone(&beijing()).format("%m-%d %H:%M"), d.note))
            .collect();
        lines.extend_from_slice(&notes[notes.len().saturating_sub(10)..]);
    }
    lines.join("\n")
}
