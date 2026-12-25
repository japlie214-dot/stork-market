//! Sends the signals and hears the owner (bot.go).

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::TimeDelta;
use rb_market::{Feed, Perp};
use rb_net::Http;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    Chart, Clock, Time, beijing,
    paper::{HOLD, Paper, RISK, Record, files, follow, load, outcome, r_multiple, save},
    scanner::write_private,
    system_clock,
    telegram::{Api, Button, Keyboard, Message, Update},
    zero_time,
};

/// A trade the scanner proposes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Signal {
    pub id: String,
    /// ETHUSDC
    pub symbol: String,
    pub short: bool,
    pub entry: f64,
    pub stop: f64,
    pub target: f64,
    /// In the base asset.
    pub qty: f64,
    /// What the stop loses, in the quote asset.
    pub risk: f64,
    /// 趋势回调
    pub setup: String,
    /// Claude's two or three sentences.
    pub reason: String,
    /// The chart, beside the json unless absolute.
    pub image: String,
    /// The signal bar's close.
    pub at: Time,
    /// The signal bar's open time, ms.
    #[serde(skip_serializing_if = "is_zero")]
    pub bar: i64,
    /// The lab's 不做 rules it trips.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<String>,
    /// The owner's red lines it crosses.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

impl Default for Signal {
    fn default() -> Self {
        Self {
            id: String::new(),
            symbol: String::new(),
            short: false,
            entry: 0.0,
            stop: 0.0,
            target: 0.0,
            qty: 0.0,
            risk: 0.0,
            setup: String::new(),
            reason: String::new(),
            image: String::new(),
            at: zero_time(),
            bar: 0,
            faults: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// A note of the owner's not on any signal, as log.jsonl keeps it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Decision {
    pub id: String,
    pub choice: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub at: Time,
}

impl Default for Decision {
    fn default() -> Self {
        Self { id: String::new(), choice: String::new(), note: String::new(), at: zero_time() }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Chat {
    chat: i64,
}

/// Runs in one process: it alone may poll Telegram for updates.
pub struct Bot {
    pub(crate) api: Api,
    /// The token, chat.json, inbox/, sent/, log.jsonl.
    pub(crate) dir: PathBuf,
    pub perp: Perp,
    pub chart: Option<Chart>,
    pub ttl: Duration,
    pub now: Clock,
    pub(crate) chat: i64,
    /// By signal id, till done.
    pub(crate) open: BTreeMap<String, Record>,
    /// The signal whose why the owner is asked.
    waiting: String,
    /// When the open ones were last followed.
    pub(crate) checked: Time,
}

impl Bot {
    /// Reads the token in dir/telegram.token.
    pub fn new(dir: impl Into<PathBuf>, http: Http) -> anyhow::Result<Self> {
        let dir = dir.into();
        let token = std::fs::read_to_string(dir.join("telegram.token"))?;
        let base = format!("https://api.telegram.org/bot{}", token.trim());
        Ok(Self::with_base(dir, base, http))
    }

    pub(crate) fn with_base(dir: PathBuf, base: String, http: Http) -> Self {
        let chat = std::fs::read(dir.join("chat.json"))
            .ok()
            .and_then(|d| serde_json::from_slice::<Chat>(&d).ok())
            .unwrap_or_default()
            .chat;
        for d in ["inbox", "sent"] {
            // A folder that cannot be made shows at the first write.
            let _ = std::fs::create_dir_all(dir.join(d));
        }
        let open = load(&dir, None).into_iter().filter(|r| !r.done() && r.msg != 0).map(|r| (r.signal.id.clone(), r)).collect();
        Self {
            api: Api { base, http },
            dir,
            perp: Perp::default(),
            chart: None,
            ttl: Duration::from_secs(10 * 60),
            now: system_clock(),
            chat,
            open,
            waiting: String::new(),
            checked: zero_time(),
        }
    }

    /// Polls until dropped, sending what comes into the inbox, following the
    /// open signals on the market and bringing back yesterday's in the morning.
    pub async fn run(&mut self) {
        let mut offset = 0;
        loop {
            self.tick().await;
            match self.api.updates(offset, 5).await {
                Err(e) => {
                    eprintln!("{e:#}");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                Ok(us) => {
                    for u in us {
                        offset = u.id + 1;
                        self.handle(u).await;
                    }
                }
            }
        }
    }

    /// Sends the inbox, expires signals past their time and, once a minute,
    /// follows the open ones and sends the morning's review when it is due.
    pub(crate) async fn tick(&mut self) {
        if self.chat == 0 {
            return;
        }
        let inbox = self.dir.join("inbox");
        for f in files(&inbox, "json") {
            if let Err(e) = self.send(&f).await {
                eprintln!("{}: {e:#}", f.file_name().unwrap_or_default().to_string_lossy());
            }
        }
        for f in files(&inbox, "reason") {
            self.reason(&f).await;
        }
        let now = (self.now)();
        let expired: Vec<Record> = self.open.values().filter(|r| r.choice.is_empty() && now > r.until).cloned().collect();
        for mut r in expired {
            r.choice = "expired".into();
            self.update(&r).await;
        }
        if now - self.checked >= TimeDelta::minutes(1) {
            self.checked = now;
            self.follow().await;
            if let Err(e) = self.send_review().await {
                eprintln!("review: {e:#}");
            }
        }
    }

    async fn send(&mut self, file: &Path) -> anyhow::Result<()> {
        let data = std::fs::read(file)?;
        let bad = || {
            let mut to = file.as_os_str().to_owned();
            to.push(".bad");
            // Left in place, it is tried and reported again.
            let _ = std::fs::rename(file, to);
        };
        let mut s: Signal = match serde_json::from_slice(&data) {
            Ok(s) => s,
            Err(e) => {
                bad();
                return Err(e.into());
            }
        };
        if s.id.is_empty() {
            s.id = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        }
        if s.at == zero_time() {
            s.at = (self.now)();
        }
        if s.image.is_empty() {
            bad();
            anyhow::bail!("no chart");
        }
        let img = file.parent().unwrap_or(Path::new("")).join(&s.image);
        let until = (self.now)() + TimeDelta::from_std(self.ttl)?;
        let mut r = Record { caption: caption(&s, until), until, signal: s, ..Default::default() };
        let kb = buttons(&r.signal.id);
        let m = self.api.send_photo(self.chat, &img, &clip(&r.caption), Some(&kb)).await?;
        r.msg = m.id;
        if img.parent() == file.parent()
            && let Some(name) = img.file_name()
        {
            // Kept beside its record; where it cannot move, it stays.
            let _ = std::fs::rename(&img, self.dir.join("sent").join(name));
        }
        save(&self.dir, &r)?;
        let _ = std::fs::remove_file(file);
        self.open.insert(r.signal.id.clone(), r);
        Ok(())
    }

    // The open record of id, or the one on disk, done already.
    fn record_of(&self, id: &str) -> Option<Record> {
        self.open.get(id).cloned().or_else(|| load(&self.dir, None).into_iter().rfind(|r| r.signal.id == id))
    }

    /// Adds Claude's reason, come after the signal, to its message. One for a
    /// signal not sent yet waits for it.
    pub(crate) async fn reason(&mut self, file: &Path) {
        let id = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if self.dir.join("inbox").join(format!("{id}.json")).exists() {
            return;
        }
        if let (Ok(data), Some(mut r)) = (std::fs::read_to_string(file), self.record_of(&id)) {
            r.signal.reason = data.trim().to_owned();
            r.caption = caption(&r.signal, r.until);
            self.update(&r).await;
        }
        let _ = std::fs::remove_file(file);
    }

    // Saves r and shows it on its message, buttons gone once chosen.
    async fn update(&mut self, r: &Record) {
        if let Err(e) = save(&self.dir, r) {
            eprintln!("{e:#}");
        }
        self.keep(r);
        let kb = r.choice.is_empty().then(|| buttons(&r.signal.id));
        if let Err(e) = self.api.edit_caption(self.chat, r.msg, &text(r), kb).await {
            eprintln!("{}: {e:#}", r.signal.id);
        }
    }

    // Puts a changed record back among the open ones, or drops a finished one.
    fn keep(&mut self, r: &Record) {
        if r.done() {
            self.open.remove(&r.signal.id);
        } else if let Some(slot) = self.open.get_mut(&r.signal.id) {
            *slot = r.clone();
        }
    }

    pub(crate) async fn handle(&mut self, u: Update) {
        if let Some(m) = u.message {
            self.message(m).await;
            return;
        }
        let Some(cb) = u.callback else { return };
        // An answer Telegram does not take only leaves the button spinning.
        if self.chat == 0 || cb.from.id != self.chat {
            let _ = self.api.answer(&cb.id, "").await;
            return;
        }
        let (choice, id) = cb.data.split_once(':').unwrap_or((&cb.data, ""));
        let Some(mut r) = self.open.get(id).filter(|r| r.choice.is_empty()).cloned() else {
            let _ = self.api.answer(&cb.id, "这个信号已经结束了").await;
            return;
        };
        if (self.now)() > r.until {
            let _ = self.api.answer(&cb.id, "已过期").await;
            return;
        }
        let ask = match choice {
            "skip" => "为啥不下？一句话就行，不回也没关系。",
            "wait" => "等什么？回一句话就行，比如「像假突破，等下一根」。不用回也可以。",
            "do" => "",
            _ => return,
        };
        r.choice = choice.to_owned();
        let _ = self.api.answer(&cb.id, "").await;
        if choice == "do"
            && let Err(e) = self.fill(&mut r).await
        {
            self.say(&format!("没成交：{e:#}")).await;
        }
        self.update(&r).await;
        if !ask.is_empty() {
            self.waiting = id.to_owned();
            self.say(ask).await;
        }
    }

    async fn say(&self, text: &str) {
        if let Err(e) = self.api.send_text(self.chat, text).await {
            eprintln!("{e:#}");
        }
    }

    // Opens r's paper trade at the last price, sized so its stop loses RISK; a
    // price already past the stop or the target opens nothing.
    async fn fill(&self, r: &mut Record) -> anyhow::Result<()> {
        let bars = self.perp.klines(&format!("{}.P", r.signal.symbol), "1m", 0, 1).await;
        let p = match bars {
            Ok(b) => b.last().map(|b| b.c).ok_or_else(|| anyhow::anyhow!("拿不到现价"))?,
            Err(e) => anyhow::bail!("拿不到现价：{e:#}"),
        };
        if (p - r.signal.stop) * r.dir() <= 0.0 {
            anyhow::bail!("现价 {p:.2} 已经过了止损");
        }
        if (r.signal.target - p) * r.dir() <= 0.0 {
            anyhow::bail!("现价 {p:.2} 已经过了止盈");
        }
        r.paper = Some(Paper { fill: p, at: (self.now)(), qty: RISK / (p - r.signal.stop).abs(), exit: None });
        Ok(())
    }

    /// Takes the open signals along the 1m bars since they were sent: the plan
    /// of each, and the paper trade of those taken.
    pub(crate) async fn follow(&mut self) {
        let now = (self.now)();
        let open: Vec<Record> = self.open.values().cloned().collect();
        for mut r in open {
            if r.plan.is_some() && r.paper.as_ref().is_none_or(|p| p.exit.is_some()) {
                continue;
            }
            let s = r.signal.clone();
            let end = (s.at.timestamp_millis() + HOLD.as_millis() as i64 + 60_000).min(now.timestamp_millis());
            let mut bars = match self.perp.klines(&format!("{}.P", s.symbol), "1m", end, 1500).await {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("follow {}: {e:#}", s.id);
                    return;
                }
            };
            while bars.last().is_some_and(|b| b.t + 60_000 > now.timestamp_millis()) {
                bars.pop(); // still open
            }
            let mut changed = false;
            if r.plan.is_none()
                && let Some(x) = follow(s.short, s.stop, s.target, s.at, &bars)
            {
                (r.plan, changed) = (Some(x), true);
            }
            let mut told = None;
            if let Some(p) = r.paper.as_mut().filter(|p| p.exit.is_none())
                && let Some(x) = follow(s.short, s.stop, s.target, p.at, &bars)
            {
                let res = r_multiple(s.short, p.fill, s.stop, &x);
                told = Some(format!("模拟单{}，{:+.1} U", outcome(s.short, p.fill, s.stop, p.at, &x), res * RISK));
                (p.exit, changed) = (Some(x), true);
            }
            if let Some(told) = told
                && let Err(e) = self.api.reply(self.chat, r.msg, &told).await
            {
                eprintln!("{e:#}");
            }
            if changed && r.choice.is_empty() {
                // the owner is still deciding: the message keeps its buttons
                // and tells nothing yet
                if let Err(e) = save(&self.dir, &r) {
                    eprintln!("{e:#}");
                }
                self.keep(&r);
            } else if changed {
                self.update(&r).await;
            }
        }
    }

    async fn message(&mut self, m: Message) {
        let from = m.chat.id;
        if self.chat == 0 {
            if m.text.starts_with("/start") {
                self.chat = from;
                let data = json!({"Chat": from, "User": m.from.username, "At": (self.now)()});
                if let Err(e) = write_private(&self.dir.join("chat.json"), data.to_string().as_bytes()) {
                    eprintln!("{e}");
                }
                self.say("连上了。之后信号只发给你，别人发什么我都不理。").await;
            }
            return;
        }
        if from != self.chat {
            return; // only the owner
        }
        if m.text.starts_with("/start") {
            self.say("已经连着了。").await;
        } else if m.text == "/status" {
            let wait = self.open.values().filter(|r| r.choice.is_empty()).count();
            let trades = self.open.values().filter(|r| r.paper.as_ref().is_some_and(|p| p.exit.is_none())).count();
            self.say(&format!("在跑。等你回复的信号 {wait} 个，拿着的模拟单 {trades} 笔。")).await;
        } else if !self.waiting.is_empty() {
            // done while the owner wrote: read it back to add the note
            let id = std::mem::take(&mut self.waiting);
            if let Some(mut r) = self.record_of(&id) {
                r.note = m.text;
                self.update(&r).await;
            }
            self.say("记下了。").await;
        } else {
            self.record(Decision { choice: "note".into(), note: m.text, at: (self.now)(), ..Default::default() });
            self.say("收到，记下了，之后看图会参考。").await;
        }
    }

    fn record(&self, d: Decision) {
        let mut o = std::fs::OpenOptions::new();
        o.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let written = o
            .open(self.dir.join("log.jsonl"))
            .and_then(|mut f| f.write_all(format!("{}\n", serde_json::to_string(&d)?).as_bytes()));
        if let Err(e) = written {
            eprintln!("{e}");
        }
    }
}

fn buttons(id: &str) -> Keyboard {
    let b = |text: &str, verb: &str| Button { text: text.into(), data: format!("{verb}:{id}") };
    Keyboard { rows: vec![vec![b("下单", "do"), b("稍等", "wait"), b("不下", "skip")]] }
}

/// The plan as the message shows it.
pub fn caption(s: &Signal, until: Time) -> String {
    let (side, dir) = if s.short { ("做空", -1.0) } else { ("做多", 1.0) };
    let pct = |p: f64| format!("{:+.2}%", (p - s.entry) / s.entry * 100.0);
    let risk = (s.entry - s.stop).abs();
    let rr = if risk > 0.0 { (s.target - s.entry) * dir / risk } else { 0.0 };
    let mut sb = format!("{side} {} 永续 · 5分", s.symbol);
    if !s.setup.is_empty() {
        sb += &format!(" · {}", s.setup);
    }
    sb += &format!(
        "\n入场 {:.2}\n止损 {:.2}（{}）\n止盈 {:.2}（{}，1:{rr:.1}）",
        s.entry,
        s.stop,
        pct(s.stop),
        s.target,
        pct(s.target)
    );
    if s.qty > 0.0 {
        sb += &format!("\n仓位 {:.3} · 打到止损亏 {:.1} U", s.qty, s.risk);
    }
    if !s.faults.is_empty() {
        sb += &format!("\n\n回测里「不做」的情况，这条碰到了：{}", s.faults.join("、"));
    }
    for w in &s.warnings {
        sb += &format!("\n⚠️ {w}");
    }
    if s.reason.is_empty() {
        sb += "\n\nClaude 在看图，十几秒后补在这里";
    } else {
        sb += &format!("\n\n{}", s.reason);
    }
    sb += &format!("\n\n{} 前有效", until.with_timezone(&beijing()).format("%H:%M"));
    sb
}

// The message as it stands: the plan, what the owner chose and how it went.
fn text(r: &Record) -> String {
    let s = &r.signal;
    let mut sb = r.caption.clone();
    match r.choice.as_str() {
        "do" => match &r.paper {
            Some(p) => {
                sb += &format!("\n\n→ 下单：模拟成交 {:.2}，{:.3} ETH", p.fill, p.qty);
                if let Some(x) = &p.exit {
                    sb += &format!("\n→ {}", outcome(s.short, p.fill, s.stop, p.at, x));
                }
            }
            None => sb += "\n\n→ 你选了：下单，但没成交（见下面的消息）",
        },
        "skip" => sb += "\n\n→ 你选了：不下",
        "wait" => sb += "\n\n→ 你选了：稍等",
        "expired" => sb += "\n\n→ 已过期，没下单",
        _ => {}
    }
    if !r.note.is_empty() {
        sb += &format!("（{}）", r.note);
    }
    if let Some(x) = &r.plan
        && r.paper.is_none()
        && !r.choice.is_empty()
    {
        sb += &format!("\n→ 照计划做的话：{}", outcome(s.short, s.entry, s.stop, s.at, x));
    }
    clip(&sb)
}

// Keeps a caption under Telegram's 1024 characters.
fn clip(s: &str) -> String {
    if s.chars().count() > 1024 {
        let mut out: String = s.chars().take(1023).collect();
        out.push('…');
        return out;
    }
    s.to_owned()
}
