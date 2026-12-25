//! strategy_live_test.go, strategy_runs_test.go, strategy_journal_test.go,
//! strategy_signal_binding_test.go and strategy_bridge_safety_test.go, those of
//! signals, sizing, journal and restore. [`Fake`] stands where Go's fake
//! exchange stands, behind [`AutoBroker`].

use std::sync::Arc;

use parking_lot::Mutex;
use rb_pine::{StrategyResult, StrategySignal};

use super::*;
use crate::{
    cell::{CellId, LIVE, RECONNECTING},
    model::fake_bars,
    settings::{Settings, default_settings},
    spawn::Spawner,
    strategy_runs::{
        AutoHookLog, auto_order_cumulative_pnl, auto_order_fee, auto_order_pnl, auto_run_key, auto_run_key_for_account, signed_amount_no_unit,
    },
};

const HOUR: i64 = 3_600_000;

#[derive(Default)]
struct Book {
    accounts: Vec<String>,
    /// By account and symbol.
    positions: Vec<(String, String, AutoPosition)>,
    /// "entry buy 0.002 sl=70000", "close long", as Go's fake records them.
    sent: Vec<String>,
    orders: Vec<AutoOrder>,
    fail: Option<AutoError>,
    busy: bool,
    not_ready: Option<String>,
    /// Keeps the answers until `answer` is called.
    hold: bool,
    held: Vec<(AutoDone, Result<(), AutoError>)>,
    /// A close is accepted and the position stays.
    keep_on_close: bool,
    protective: Vec<String>,
    open: Vec<String>,
    unreachable: bool,
    faces: Vec<(String, f64)>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Book>>);

impl Fake {
    fn answer(&self, m: &mut Model, done: AutoDone) {
        let mut book = self.0.lock();
        let result = book.fail.clone().map_or(Ok(()), Err);
        if book.hold {
            book.held.push((done, result));
            return;
        }
        drop(book);
        done(m, result);
    }

    fn release(&self, m: &mut Model) {
        let held = std::mem::take(&mut self.0.lock().held);
        for (done, result) in held {
            done(m, result);
        }
    }

    fn places(&self) -> Vec<AutoOrder> {
        self.0.lock().orders.clone()
    }

    fn sent(&self) -> String {
        self.0.lock().sent.join("; ")
    }

    fn hold_position(&self, symbol: &str, side: i64, qty: f64, entry: f64, mark: f64) {
        self.0.lock().positions.push(("acct".into(), symbol.into(), AutoPosition { side, qty, entry, mark }));
    }
}

impl AutoBroker for Fake {
    fn accounts(&self, _m: &Model) -> Vec<AutoAccount> {
        self.0.lock().accounts.iter().map(|id| AutoAccount { id: id.clone(), name: id.clone(), exchange: "binance".into() }).collect()
    }
    /// Every feed of a market is one position, as an exchange has it.
    fn symbol(&self, account: &str, chart: &str) -> Result<String, String> {
        if !self.0.lock().accounts.iter().any(|a| a == account) {
            return Err("gone".into());
        }
        Ok(chart.rsplit(':').next().unwrap_or(chart).trim_end_matches(".P").into())
    }
    fn wait_reason(&self, _m: &Model, _account: &str) -> Option<String> {
        self.0.lock().not_ready.clone()
    }
    fn busy(&self, _m: &Model) -> bool {
        self.0.lock().busy
    }
    fn positions(&self, _m: &Model, account: &str, symbol: &str) -> Vec<AutoPosition> {
        self.0.lock().positions.iter().filter(|p| p.0 == account && p.1 == symbol).map(|p| p.2.clone()).collect()
    }
    fn protective_orders(&self, _m: &Model, _account: &str, _symbol: &str, _side: i64) -> Vec<String> {
        self.0.lock().protective.clone()
    }
    fn open_orders(&self, _m: &Model, _account: &str, _symbol: &str) -> Vec<String> {
        self.0.lock().open.clone()
    }
    fn size(&self, _m: &Model, _account: &str, _symbol: &str, price: f64, cfg: &AutoRunCfg) -> Result<(f64, String), String> {
        if cfg.size_mode == "percent" {
            return Ok((900.0 * cfg.size_pct / price, "按可用余额".into()));
        }
        cfg.amount.parse().map(|q| (q, String::new())).map_err(|_| "下单数量必须为正数".into())
    }
    fn entry(&self, m: &mut Model, o: AutoOrder, done: AutoDone) {
        {
            let mut book = self.0.lock();
            let side = if o.side > 0 { "buy" } else { "sell" };
            let sl = if o.sl > 0.0 { o.sl.to_string() } else { String::new() };
            book.sent.push(format!("entry {side} {} sl={sl}", o.qty));
            book.orders.push(o);
        }
        self.answer(m, done);
    }
    fn close(&self, m: &mut Model, o: AutoOrder, done: AutoDone) {
        {
            let mut book = self.0.lock();
            book.sent.push(format!("close {} {} {}", if o.side > 0 { "long" } else { "short" }, o.symbol, o.qty));
            if book.fail.is_none() && !book.keep_on_close {
                book.positions.retain(|p| !(p.0 == o.account_id && p.1 == o.symbol && p.2.side == o.side));
            }
        }
        self.answer(m, done);
    }
    fn lookup(&self, m: &mut Model, _account: &str, _symbol: &str, client_id: &str, done: AutoFound) {
        let found = {
            let book = self.0.lock();
            if book.unreachable { Err("network is down".to_string()) } else { Ok(book.open.iter().any(|o| o == client_id)) }
        };
        done(m, found);
    }
    fn face(&self, symbol: &str) -> Option<f64> {
        let faces = self.0.lock().faces.clone();
        if faces.is_empty() {
            return Some(1.0);
        }
        faces.iter().find(|f| f.0 == symbol).map(|f| f.1)
    }
}

fn fill_cell(m: &mut Model) {
    let c = m.c_mut().unwrap();
    c.loading = false;
    c.bars = Arc::new(fake_bars(600, HOUR));
    c.at_start = true;
    c.stream = LIVE;
}

/// Go's armedAuto with liveAuto's fake: the primary run armed on a 1h chart of
/// BTCUSDT.P with the MA cross strategy and a fixed size of 0.002.
fn armed() -> (Model, Fake) {
    let mut m = Model::test();
    let fake = Fake::default();
    fake.0.lock().accounts = vec!["acct".into()];
    m.strategy.auto.broker = Arc::new(fake.clone());
    m.open("BTCUSDT.P", "1h");
    fill_cell(&mut m);
    let id = m.add_indicator("strat_ma_cross").unwrap();
    let a = &mut m.set.auto_trade;
    (a.ind_id, a.size_mode, a.size_pct, a.amount, a.allow_short) = (id, "fixed".into(), 0.5, "0.002".into(), true);
    let cfg = m.snapshot_auto_run_cfg();
    let now = m.now();
    let at = &mut m.strategy.auto.trade;
    (at.on, at.symbol, at.interval) = (true, "BTCUSDT.P".into(), "1h".into());
    (at.cfg, at.polled_at, at.run_id) = (cfg, now, "run-1".into());
    (m, fake)
}

/// Moves the bars so the last one closed a second ago, and the cursor to the
/// bar before it. That bar.
fn close_last_bar(m: &mut Model) -> rb_market::Bar {
    let now = m.now();
    let c = m.c_mut().unwrap();
    let bars = Arc::make_mut(&mut c.bars);
    let shift = now - 1000 - HOUR - bars[bars.len() - 1].t;
    for b in bars.iter_mut() {
        b.t += shift;
    }
    let (last, prev) = (bars[bars.len() - 1], bars[bars.len() - 2].t);
    m.strategy.auto.trade.last_bar_t = prev;
    m.strategy.auto.trade.signal_t = prev;
    last
}

fn sig(time: i64, kind: &'static str, id: &str, side: i64, price: f64) -> StrategySignal {
    StrategySignal { bar: 0, time, kind, id: id.into(), side, price, qty: f64::NAN, sl: f64::NAN, tp: f64::NAN, comment: String::new() }
}

/// Puts `signals` in the place of what the chart's strategy worked out.
fn inject(m: &mut Model, signals: Vec<StrategySignal>) {
    let ind = m.c().unwrap().indicators[0].clone();
    m.update_series(&ind);
    let c = m.c_mut().unwrap();
    c.series.get_mut(&ind.id).unwrap().vm.as_mut().unwrap().strategy = Some(StrategyResult { signals, ..Default::default() });
}

fn orders(m: &Model) -> &[AutoOrderLog] {
    &m.strategy.auto.orders
}

fn at(m: &Model) -> &AutoTradeRuntime {
    &m.strategy.auto.trade
}

fn at_mut(m: &mut Model) -> &mut AutoTradeRuntime {
    &mut m.strategy.auto.trade
}

/// A webhook's server: what it got, and the model's spawner to run the posts.
struct Hook {
    held: Arc<Mutex<Vec<crate::spawn::Work>>>,
    bodies: Arc<Mutex<Vec<String>>>,
}

fn hook(m: &mut Model, status: u16) -> Hook {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let held = Arc::new(Mutex::new(Vec::new()));
    let got = bodies.clone();
    m.http = rb_net::Stub::http(move |r| {
        got.lock().push(String::from_utf8_lossy(&r.body).into_owned());
        Ok(rb_net::Response { status, headers: Vec::new(), body: Vec::new() })
    });
    m.spawner = Spawner::Hold(held.clone());
    m.set.auto_trade.signal_hook = true;
    m.set.auto_trade.signal_webhook = "https://hook.invalid/trade".into();
    Hook { held, bodies }
}

impl Hook {
    async fn run(&self, m: &mut Model) -> Vec<String> {
        let jobs = std::mem::take(&mut *self.held.lock());
        for job in jobs {
            // the armed runs' 2s poll is held too, and never ends
            let _ = tokio::time::timeout(std::time::Duration::from_millis(200), job).await;
        }
        m.drain();
        self.bodies.lock().clone()
    }
}

#[test]
fn a_rejected_order_is_journaled_and_not_counted() {
    let (mut m, fake) = armed();
    fake.0.lock().fail = Some(AutoError::Rejected("refused".into()));
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "entry", "L", 1, last.c)]);
    m.poll_auto_trade();
    assert_eq!((at(&m).orders, at(&m).entries), (0, 0));
    assert_eq!(orders(&m).len(), 1);
    assert_eq!(orders(&m)[0].status, "refused");
    assert_eq!(at(&m).error, "refused");
}

#[test]
fn only_newly_closed_bars_trade() {
    let (mut m, _) = armed();
    let last = close_last_bar(&mut m);
    let old = m.c().unwrap().bars[596].t;
    inject(&mut m, vec![sig(old, "entry", "old", 1, 1.0), sig(last.t, "exit", "new", 1, 1.0)]);
    m.poll_auto_trade();
    assert_eq!(at(&m).last_bar_t, last.t);
    assert_eq!(at(&m).seen.len(), 1);
    assert!(at(&m).seen.iter().any(|k| k.ends_with("|exit|new|1")), "{:?}", at(&m).seen);
    m.poll_auto_trade();
    assert_eq!(at(&m).seen.len(), 1, "signal reprocessed");
}

#[test]
fn a_busy_account_defers_the_signal_and_never_drops_it() {
    let (mut m, fake) = armed();
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "entry", "L", 1, last.c)]);
    fake.0.lock().busy = true;
    m.poll_auto_trade();
    assert!(at(&m).queue.len() == 1 && fake.places().is_empty());
    assert!(orders(&m).len() == 1 && orders(&m)[0].status.contains("信号已接收"), "{:?}", orders(&m));
    at_mut(&mut m).queue_until = m.now() - 1000;
    m.poll_auto_trade();
    assert!(at(&m).queue.len() == 1 && !at(&m).error.contains("已放弃"));
    fake.0.lock().busy = false;
    m.poll_auto_trade();
    assert!(fake.places().len() == 1 && at(&m).queue.is_empty());
}

#[test]
fn a_halted_run_journals_new_signals() {
    let (mut m, fake) = armed();
    (at_mut(&mut m).halted, at_mut(&mut m).error) = (true, "订单结果不确定，等待自动核对".into());
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "entry", "L", 1, last.c)]);
    m.poll_auto_trade();
    assert!(fake.places().is_empty());
    assert!(orders(&m).len() == 1 && orders(&m)[0].status.contains("等待自动核对"), "{:?}", orders(&m));
}

#[test]
fn a_signal_waits_for_the_account_and_expires_journaled() {
    let (mut m, fake) = armed();
    fake.0.lock().not_ready = Some("balance refresh failed".into());
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "entry", "L", 1, last.c)]);
    m.poll_auto_trade();
    assert!(orders(&m).len() == 1 && orders(&m)[0].signal == "L");
    assert!(orders(&m)[0].status.contains("信号已接收"));
    assert_eq!(at(&m).queue.len(), 1);
    at_mut(&mut m).queue_until = m.now() - 1000;
    m.poll_auto_trade();
    assert!(at(&m).queue.is_empty() && at(&m).error.contains("已放弃") && at(&m).error.contains("balance refresh failed"));
    assert!(orders(&m).len() == 1 && orders(&m)[0].status.contains("已放弃"));
}

#[test]
fn a_reversal_closes_first() {
    for allow_short in [true, false] {
        let (mut m, fake) = armed();
        at_mut(&mut m).cfg.allow_short = allow_short;
        fake.hold_position("BTCUSDT", 1, 0.002, 80000.0, 80000.0);
        let last = close_last_bar(&mut m);
        inject(&mut m, vec![sig(last.t, "exit", "S", 1, last.o), sig(last.t, "entry", "S", -1, last.o)]);
        for _ in 0..3 {
            m.poll_auto_trade();
        }
        let mut want = "close long BTCUSDT 0.002".to_string();
        if allow_short {
            want += "; entry sell 0.002 sl=";
        }
        assert_eq!(fake.sent(), want, "allow_short={allow_short} error {}", at(&m).error);
    }
}

#[test]
fn bars_closed_unwatched_are_never_sent_late() {
    let (mut m, fake) = armed();
    let last = close_last_bar(&mut m);
    let bars = m.c().unwrap().bars.clone();
    at_mut(&mut m).last_bar_t = bars[570].t;
    at_mut(&mut m).polled_at = m.now() - HOUR;
    inject(&mut m, vec![sig(bars[590].t, "entry", "old", 1, 1.0), sig(last.t, "entry", "L", 1, 1.0)]);
    m.poll_auto_trade();
    m.poll_auto_trade();
    assert_eq!(fake.sent(), "");
    assert_eq!(at(&m).last_bar_t, last.t);
}

#[test]
fn a_run_uses_its_frozen_stop() {
    let (mut m, fake) = armed();
    m.set.auto_trade.sl = "70000".into();
    at_mut(&mut m).cfg.sl = "70000".into();
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "entry", "L", 1, 0.0)]);
    m.poll_auto_trade();
    assert_eq!(fake.sent(), "entry buy 0.002 sl=70000", "{}", at(&m).error);
}

#[test]
fn an_exit_closes_only_its_own_side() {
    let (mut m, fake) = armed();
    fake.hold_position("BTCUSDT", -1, 0.002, 110.0, 100.0);
    let last = close_last_bar(&mut m);
    m.auto_exit(0, &sig(last.t, "exit", "S", 1, 100.0));
    assert_eq!(fake.sent(), "", "long exit closed the short");
    assert!(orders(&m).len() == 1 && orders(&m)[0].status.contains("没有对应方向的持仓"), "{:?}", orders(&m));
    m.auto_exit(0, &sig(last.t, "exit", "S2", -1, 100.0));
    assert_eq!(fake.sent(), "close short BTCUSDT 0.002");
    assert_eq!(at(&m).closing_side, -1);
    assert_eq!((at(&m).orders, at(&m).entries), (1, 0), "exit counted as an entry");
}

#[test]
fn an_exit_does_not_need_a_fresh_balance() {
    let (mut m, fake) = armed();
    fake.0.lock().not_ready = Some("stale".into());
    fake.hold_position("BTCUSDT", 1, 0.002, 80000.0, 80000.0);
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "exit", "S", 1, last.c)]);
    m.poll_auto_trade();
    assert_eq!(fake.sent(), "close long BTCUSDT 0.002");
}

#[test]
fn expired_signals_are_journaled() {
    let (mut m, _) = armed();
    at_mut(&mut m).queue = vec![sig(1_700_000_000_000, "entry", "L", 1, 100.0)];
    let reason = rb_lang::t("策略数据已重新同步，等待中的信号未下单");
    m.expire_auto_queue(0, &reason);
    assert!(at(&m).queue.is_empty() && orders(&m).len() == 1);
    assert!(orders(&m)[0].status == reason && !orders(&m)[0].sig.is_empty());
}

#[test]
fn the_entry_cap_keeps_exits_and_refuses_entries() {
    let (mut m, fake) = armed();
    fake.hold_position("BTCUSDT", 1, 0.002, 80000.0, 80000.0);
    (at_mut(&mut m).cfg.max_orders, at_mut(&mut m).entries, at_mut(&mut m).orders) = (1, 1, 1);
    let last = close_last_bar(&mut m);
    let now = m.now();
    let run = at_mut(&mut m);
    (run.last_bar_t, run.queue_until) = (last.t, now + 60_000);
    run.queue = vec![sig(last.t, "exit", "S", 1, last.o), sig(last.t, "entry", "L", -1, last.o)];
    inject(&mut m, vec![]);
    m.poll_auto_trade();
    assert!(at(&m).on, "cap disarmed the run");
    assert_eq!(fake.sent(), "close long BTCUSDT 0.002");
    assert!(at(&m).queue.is_empty());

    // and a fresh bar's entry does not get past it
    let next = close_last_bar(&mut m);
    inject(&mut m, vec![sig(next.t, "entry", "second", 1, next.c)]);
    m.poll_auto_trade();
    m.poll_auto_trade();
    assert!(fake.places().is_empty() && at(&m).on);
}

#[test]
fn settings_keep_the_account_and_shorts_are_off_until_turned_on() {
    assert!(!default_settings().auto_trade.allow_short);
    for on in [true, false] {
        let mut set = default_settings();
        set.auto_trade.account_id = "acct-b".into();
        set.auto_trade.allow_short = on;
        let back: Settings = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        assert_eq!(back.auto_trade.account_id, "acct-b");
        assert_eq!(back.auto_trade.allow_short, on);
    }
}

#[test]
fn short_signals_are_skipped_with_shorts_off() {
    let (mut m, _) = armed();
    at_mut(&mut m).cfg.allow_short = false;
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "entry", "short", -1, last.c)]);
    m.poll_auto_trade();
    assert_eq!(at(&m).orders, 0);
    assert!(!at(&m).error.is_empty());
}

#[test]
fn arming_needs_a_strategy_and_an_account() {
    let (mut m, fake) = armed();
    m.disarm_auto_trade();
    let id = m.set.auto_trade.ind_id;
    m.set.auto_trade.ind_id = 0;
    m.arm_auto_trade();
    assert!(!at(&m).on && !at(&m).error.is_empty());
    m.set.auto_trade.ind_id = id;
    m.set.auto_trade.account_id = "removed".into();
    *at_mut(&mut m) = Default::default();
    m.arm_auto_trade();
    assert!(!at(&m).on, "armed on a removed account");
    fake.0.lock().accounts.push("removed".into());
    m.arm_auto_trade();
    assert!(at(&m).on, "{}", at(&m).error);
}

#[test]
fn arming_waits_for_a_bound_chart_baseline() {
    let (mut m, _) = armed();
    m.c_mut().unwrap().loading = true;
    m.arm_auto_trade();
    assert!(at(&m).on && at(&m).resync && at(&m).last_bar_t == 0);
}

#[test]
fn a_run_without_its_strategy_is_paused() {
    let (mut m, _) = armed();
    at_mut(&mut m).ind_id = m.set.auto_trade.ind_id;
    m.c_mut().unwrap().indicators[0].kind = "ema".into();
    m.poll_auto_trade();
    assert!(!at(&m).on && at(&m).error.contains("策略指标已被删除"), "{}", at(&m).error);
}

#[test]
fn an_accepted_entry_waits_for_the_whole_position() {
    let (mut m, fake) = armed();
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![]);
    at_mut(&mut m).last_bar_t = last.t;
    m.auto_entry(0, &sig(last.t, "entry", "first", 1, last.c));
    at_mut(&mut m).queue = vec![sig(last.t, "entry", "second", 1, last.c)];
    at_mut(&mut m).queue_until = m.now() + 60_000;
    m.poll_auto_trade();
    assert_eq!(fake.places().len(), 1, "second entry preceded the first's fill");
    fake.hold_position("BTCUSDT", 1, 0.001, 80000.0, 80000.0);
    m.poll_auto_trade();
    assert_eq!(fake.places().len(), 1, "partial fill released the second entry");
    fake.0.lock().positions[0].2.qty = 0.002;
    m.poll_auto_trade();
    assert_eq!(fake.places().len(), 2);
}

#[test]
fn delayed_answers_reach_their_run_and_session() {
    // the run moved, and a new one took its place
    let (mut m, fake) = armed();
    let ind = m.set.auto_trade.ind_id;
    at_mut(&mut m).ind_id = ind;
    at_mut(&mut m).key = auto_run_key(ind, "BTCUSDT.P", "1h");
    fake.0.lock().hold = true;
    m.auto_entry(0, &sig(0, "entry", "L", 1, 100.0));
    let old = at(&m).clone();
    m.strategy.auto.runs.push(old.clone());
    *at_mut(&mut m) = AutoTradeRuntime { key: "new-run".into(), session: "new-session".into(), on: true, ..Default::default() };
    fake.release(&mut m);
    let ix = m.find_auto_run(&old.key).unwrap();
    assert_eq!((m.run_at(ix).orders, at(&m).orders), (1, 0));

    // the run was started again: the answer is only history
    let (mut m, fake) = armed();
    fake.0.lock().hold = true;
    m.auto_entry(0, &sig(0, "entry", "L", 1, 100.0));
    at_mut(&mut m).session = "restarted-session".into();
    fake.release(&mut m);
    assert_eq!((at(&m).orders, at(&m).entries), (0, 0));
    assert_eq!(orders(&m).len(), 1);
}

#[test]
fn an_unknown_outcome_halts_the_run_and_the_exposure() {
    let (mut m, fake) = armed();
    fake.0.lock().fail = Some(AutoError::Unknown { client_id: "uncertain-entry".into(), message: "uncertain".into() });
    fake.0.lock().hold = true;
    m.auto_entry(0, &sig(0, "entry", "old", 1, 100.0));
    at_mut(&mut m).session = "new-session".into();
    at_mut(&mut m).queue = vec![sig(0, "entry", "new", 1, 100.0)];
    let cfg = at(&m).cfg.clone();
    m.strategy.auto.runs.push(AutoTradeRuntime { key: "unrelated".into(), on: true, symbol: "ETHUSDT.P".into(), cfg: cfg.clone(), ..Default::default() });
    let mut other = cfg;
    other.account.id = "other-account".into();
    fake.0.lock().accounts.push("other-account".into());
    m.strategy.auto.runs.push(AutoTradeRuntime { key: "other-account".into(), on: true, symbol: "BTCUSDT.P".into(), cfg: other, ..Default::default() });
    fake.release(&mut m);
    let run = at(&m);
    assert!(run.halted && run.queue.is_empty() && run.error.contains("核对交易所"), "{} {}", run.halted, run.error);
    assert_eq!((run.orders, run.entries), (0, 0));
    assert!(!m.strategy.auto.runs[0].halted && !m.strategy.auto.runs[1].halted);
}

#[test]
fn a_halted_run_resumes_once_the_account_answers() {
    let (mut m, fake) = armed();
    fake.0.lock().unreachable = true;
    m.auto_result_error(0, &AutoError::Unknown { client_id: "uncertain-entry".into(), message: "uncertain".into() });
    assert!(at(&m).halted && at(&m).halt_client_id == "uncertain-entry");
    m.auto_reconcile_halted();
    assert!(at(&m).halted && at(&m).error.contains("保持暂停"), "{}", at(&m).error);
    fake.0.lock().unreachable = false;
    fake.0.lock().open = vec!["uncertain-entry".into()];
    at_mut(&mut m).halt_checked = 0;
    m.auto_reconcile_halted();
    assert!(!at(&m).halted && at(&m).halt_client_id.is_empty() && at(&m).resync);
    assert!(at(&m).last_message.contains("uncertain-entry"));

    fake.0.lock().open.clear();
    m.auto_result_error(0, &AutoError::Unknown { client_id: "lost-write".into(), message: "uncertain".into() });
    m.auto_reconcile_halted();
    assert!(!at(&m).halted && at(&m).last_message.contains("未生效"), "{}", at(&m).last_message);
}

#[test]
fn a_failed_close_blocks_the_reversal_entry() {
    let (mut m, fake) = armed();
    fake.hold_position("BTCUSDT", 1, 0.002, 80000.0, 80000.0);
    fake.0.lock().fail = Some(AutoError::Rejected("close rejected by exchange".into()));
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "exit", "reverse", 1, last.c), sig(last.t, "entry", "reverse", -1, last.c)]);
    for _ in 0..3 {
        m.poll_auto_trade();
    }
    assert!(fake.places().is_empty(), "{}", fake.sent());
    assert!(at(&m).error.contains("close rejected"), "{}", at(&m).error);
}

#[test]
fn a_reversal_waits_for_the_close_and_old_protection() {
    let (mut m, fake) = armed();
    fake.hold_position("BTCUSDT", 1, 0.002, 80000.0, 80000.0);
    fake.0.lock().keep_on_close = true;
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "exit", "reverse", 1, last.c), sig(last.t, "entry", "reverse", -1, last.c)]);
    for _ in 0..3 {
        m.poll_auto_trade();
    }
    assert!(fake.places().is_empty(), "entry before the close was seen");
    fake.0.lock().positions.clear();
    m.poll_auto_trade();
    assert!(fake.places().len() == 1 && fake.places()[0].side == -1);

    let (mut m, fake) = armed();
    fake.hold_position("BTCUSDT", 1, 0.002, 80000.0, 80000.0);
    fake.0.lock().protective = vec!["old-stop".into()];
    fake.0.lock().open = vec!["old-stop".into()];
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "exit", "reverse", 1, last.c), sig(last.t, "entry", "reverse", -1, last.c)]);
    for _ in 0..3 {
        m.poll_auto_trade();
    }
    assert!(fake.places().is_empty() && at(&m).error.contains("保护单"), "{}", at(&m).error);
    fake.0.lock().open.clear();
    m.poll_auto_trade();
    assert_eq!(fake.places().len(), 1);
}

#[test]
fn a_close_never_seen_halts_the_run() {
    let (mut m, fake) = armed();
    fake.hold_position("BTCUSDT", 1, 0.002, 80000.0, 80000.0);
    fake.0.lock().keep_on_close = true;
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "exit", "S", 1, last.c), sig(last.t, "entry", "S", -1, last.c)]);
    m.poll_auto_trade();
    at_mut(&mut m).closing_at = m.now() - AUTO_CLOSE_GUARD_TIMEOUT_MS - 1;
    m.poll_auto_trade();
    assert!(at(&m).halted && at(&m).queue.is_empty() && at(&m).error.contains("平仓后持仓无法确认"), "{}", at(&m).error);
    assert!(fake.places().is_empty());
}

#[test]
fn a_close_estimate_needs_the_contract_face() {
    for (symbol, face, known, pnl) in [("BTCUSDT", Some(0.01), true, 20.0), ("UNKNOWN", None, false, 0.0)] {
        let (mut m, fake) = armed();
        fake.0.lock().faces = face.map_or_else(|| vec![("OTHER".into(), 1.0)], |f| vec![(symbol.into(), f)]);
        at_mut(&mut m).symbol = format!("{symbol}.P");
        fake.hold_position(symbol, 1, 2.0, 80000.0, 81000.0);
        m.auto_exit(0, &sig(0, "exit", "L", 1, 0.0));
        let log = &orders(&m)[0];
        assert!(log.has_pnl == known && (log.pnl - pnl).abs() < 1e-9, "{log:?}");
    }
}

#[test]
fn an_unavailable_feed_pauses_and_resyncs_without_backfill() {
    for state in ["loading", "reconnecting"] {
        let (mut m, fake) = armed();
        let last = close_last_bar(&mut m);
        let cursor = at(&m).last_bar_t;
        inject(&mut m, vec![sig(last.t, "entry", "during-outage", 1, last.c)]);
        match state {
            "loading" => m.c_mut().unwrap().loading = true,
            _ => m.c_mut().unwrap().stream = RECONNECTING,
        }
        m.poll_one_auto(0);
        assert!(at(&m).last_bar_t == cursor && fake.places().is_empty());
        assert!(!at(&m).error.is_empty());
        let c = m.c_mut().unwrap();
        (c.loading, c.stream) = (false, LIVE);
        m.poll_one_auto(0);
        m.poll_one_auto(0);
        assert!(at(&m).last_bar_t == last.t && fake.places().is_empty() && at(&m).queue.is_empty());
        assert!(at(&m).error.is_empty(), "{}", at(&m).error);
        let mut next = last;
        next.t += HOUR;
        Arc::make_mut(&mut m.c_mut().unwrap().bars).push(next);
        m.clock.advance(HOUR);
        at_mut(&mut m).polled_at = m.now();
        inject(&mut m, vec![sig(next.t, "entry", "after-recovery", 1, next.c)]);
        m.poll_one_auto(0);
        assert_eq!(fake.places().len(), 1, "{}", at(&m).error);
    }
}

/// Go's multiAuto: a second chart, ETHUSDT.P 4h, with a strategy of its own.
fn multi() -> (Model, Fake, CellId) {
    let (mut m, fake) = armed();
    *at_mut(&mut m) = Default::default();
    let first = m.active_cell().id;
    m.set.layout = "2h".into();
    let mut settings = crate::settings::ChartSettings::new("ETHUSDT.P", "4h");
    settings.indicators = m.active_cell().indicators.clone();
    let mut second = crate::cell::Cell::new(settings, &m.set.chart);
    second.bars = Arc::new(fake_bars(600, 4 * HOUR));
    (second.loading, second.stream) = (false, LIVE);
    m.cells_mut().push(second);
    (m, fake, first)
}

fn eth(m: &mut Model) -> usize {
    let cand = m.auto_candidates().into_iter().find(|c| c.symbol == "ETHUSDT.P").expect("ETH candidate");
    let key = cand.key.clone();
    m.add_candidate(cand);
    m.find_auto_run(&key).unwrap()
}

#[test]
fn candidates_are_found_across_charts() {
    let (mut m, _, _) = multi();
    assert_eq!(m.auto_candidates().len(), 2);
    let ix = eth(&mut m);
    assert!(m.run_at(ix).on, "{}", m.run_at(ix).error);
    assert_eq!(m.auto_candidates().len(), 1);
}

#[test]
fn runs_of_two_markets_keep_their_own_config_and_records() {
    let (mut m, fake, _) = multi();
    m.arm_auto_trade();
    assert_eq!(at(&m).native, "BTCUSDT");
    let e = eth(&mut m);
    assert_eq!(m.run_at(e).native, "ETHUSDT");
    assert_eq!(m.running_auto_runs().len(), 2);
    (at_mut(&mut m).cfg.amount, at_mut(&mut m).cfg.sl) = ("0.002".into(), "60".into());
    (m.run_at_mut(e).cfg.amount, m.run_at_mut(e).cfg.sl) = ("5".into(), "20".into());
    (m.set.auto_trade.amount, m.set.auto_trade.sl) = ("9".into(), "1".into());
    m.auto_entry(0, &sig(1, "entry", "L", 1, 100.0));
    m.auto_entry(e, &sig(1, "entry", "L", 1, 200.0));
    let places = fake.places();
    assert_eq!(places.len(), 2, "{} / {}", at(&m).error, m.run_at(e).error);
    assert_eq!((places[0].qty, places[1].qty), (0.002, 5.0));
    assert_eq!((places[0].sl, places[1].sl), (60.0, 20.0));
    assert_eq!((places[0].symbol.as_str(), places[1].symbol.as_str()), ("BTCUSDT", "ETHUSDT"));
    assert!(!orders(&m).iter().any(|o| o.params.contains("数量 9") || o.params.contains("止损 1 ")));
    assert!(orders(&m).iter().any(|o| o.symbol == "ETHUSDT" && o.interval == "4h" && !o.strategy.is_empty()));
    assert!(orders(&m).iter().any(|o| o.symbol == "BTCUSDT" && o.interval == "1h"));

    // a short refused on one leaves the other free
    m.run_at_mut(e).cfg.allow_short = false;
    m.auto_entry(e, &sig(2, "entry", "S", -1, 200.0));
    assert!(!m.run_at(e).error.is_empty() && at(&m).error.is_empty());

    fake.hold_position("ETHUSDT", 1, 0.002, 200.0, 200.0);
    m.auto_exit(e, &sig(3, "exit", "S2", 1, 210.0));
    assert!(fake.sent().ends_with("close long ETHUSDT 0.002"), "{}", fake.sent());
    assert!(orders(&m).iter().any(|o| o.symbol == "ETHUSDT" && o.action == rb_lang::t("平仓")));
    // disarming stops every run
    m.disarm_auto_trade();
    assert!(m.running_auto_runs().is_empty());
}

#[test]
fn one_market_of_an_account_has_one_run() {
    let (mut m, fake, _) = multi();
    m.arm_auto_trade();
    for symbol in ["BTCUSDT.P", "BYBIT:BTCUSDT.P"] {
        let dup = m.new_auto_run_on(99, "duplicate", symbol, "1h", "");
        m.strategy.auto.runs.push(dup);
        let ix = m.strategy.auto.runs.len();
        assert!(!m.arm_run(ix), "{symbol} armed against the same position");
        let e = &m.run_at(ix).error;
        assert!(e.contains("已有运行中的策略") && e.contains("账户"), "{e}");
    }
    // another account is an exposure of its own
    fake.0.lock().accounts.push("other".into());
    let run = m.new_auto_run_on(99, "other", "BTCUSDT.P", "1h", "other");
    m.strategy.auto.runs.push(run);
    let ix = m.strategy.auto.runs.len();
    assert!(m.arm_run(ix), "{}", m.run_at(ix).error);
    // and switching it back onto the first is refused
    m.edit_auto_run(ix);
    m.run_at_mut(ix).edit_draft.account_id = "acct".into();
    m.save_run_edit(ix);
    assert_eq!(m.run_at(ix).account_id, "other");
}

#[test]
fn a_bound_run_keeps_its_own_signals_whatever_chart_is_active() {
    for chart_type in ["", "heikin", "renko"] {
        let (mut m, _, first) = multi();
        m.set.chart.kind = chart_type.into();
        // a wavy market, so the strategy trades
        let c = m.cells_mut().iter_mut().find(|c| c.id == first).unwrap();
        for (i, b) in Arc::make_mut(&mut c.bars).iter_mut().enumerate() {
            let p = 100.0 + 20.0 * (i as f64 / 9.0).sin();
            (b.o, b.h, b.l, b.c) = (p, p + 1.0, p - 1.0, p);
        }
        m.arm_auto_trade();
        let want = m.run_signals(0);
        assert!(!want.is_empty(), "{chart_type}: no signals");
        m.active = 1;
        m.cur = m.active_id();
        assert_eq!(format!("{:?}", m.run_result_signals(0)), format!("{want:?}"), "{chart_type}");
        // nor during a replay of its chart
        let times = m.run_bar_times(0).unwrap();
        let c = m.cells_mut().iter_mut().find(|c| c.id == first).unwrap();
        c.replay.active = true;
        c.replay.full = c.bars.clone();
        c.bars = Arc::new(c.bars[..150].to_vec());
        assert_eq!(format!("{:?}", m.run_result_signals(0)), format!("{want:?}"));
        assert_eq!(m.run_bar_times(0).unwrap(), times);
    }
}

#[test]
fn an_ambiguous_or_missing_chart_binding_never_trades_another() {
    let (mut m, _, first) = multi();
    m.arm_auto_trade();
    let settings = m.cells().iter().find(|c| c.id == first).unwrap().saved();
    let mut dup = crate::cell::Cell::new(settings, &m.set.chart);
    (dup.loading, dup.stream) = (false, LIVE);
    dup.bars = m.cells()[0].bars.clone();
    m.cells_mut().push(dup);
    assert!(m.auto_run_cell(0).is_none());
    assert!(m.run_result_signals(0).is_empty());
    m.poll_one_auto(0);
    assert!(!at(&m).error.is_empty());
    m.cells_mut().pop();
    m.cells_mut().iter_mut().find(|c| c.id == first).unwrap().indicators.clear();
    assert!(m.auto_run_cell(0).is_none());
}

#[test]
fn runs_come_back_stopped_after_a_restart() {
    let (mut m, _) = armed();
    m.arm_auto_trade();
    at_mut(&mut m).orders = 3;
    at_mut(&mut m).last_message = "已按 Long 信号买入".into();
    let extra_ind = m.add_indicator("strat_ma_cross").unwrap();
    m.set.auto_trade.sl = "1".into();
    let extra = m.new_auto_run_on(extra_ind, "RSI", "ETHUSDT.P", "1h", "");
    m.strategy.auto.runs.push(extra.clone());
    assert!(m.arm_run(1));
    let dir = tempfile::tempdir().unwrap();
    m.file = dir.path().join("settings.json");
    m.save();
    let text = std::fs::read_to_string(&m.file).unwrap();
    let set: Settings = serde_json::from_str(&text).unwrap();
    assert_eq!(set.auto_trade.runs.len(), 2);

    let mut b = Model::test_from(set);
    let run = at(&b);
    assert!(!run.on && run.orders == 3, "{} {}", run.on, run.orders);
    assert_eq!((&run.key, &run.symbol, &run.interval), (&at(&m).key, &at(&m).symbol, &at(&m).interval));
    let er = &b.strategy.auto.runs[0];
    assert!(!er.on && er.key == extra.key && er.symbol == extra.symbol);
    for r in [run, er] {
        assert!(r.resync && r.last_bar_t == 0 && r.queue.is_empty() && r.seen.is_empty());
        assert!(r.cfg.account.id.is_empty());
    }
    b.poll_auto_trade();
    assert_eq!((at(&b).orders, at(&b).last_message.as_str()), (3, "已停止"), "restored run traded on its own");
}

#[test]
fn a_run_says_started_and_stopped() {
    let (mut m, _) = armed();
    for _ in 0..2 {
        m.arm_auto_trade();
        assert_eq!(m.auto_run_status(0), "已启动");
        m.disarm_auto_trade();
        assert_eq!(m.auto_run_status(0), "已停止");
    }
}

#[test]
fn restarting_keeps_the_runs_binding_and_cap_and_resets_entries() {
    let (mut m, _) = armed();
    m.strategy.auto.max_text = "7".into();
    m.arm_auto_trade();
    assert_eq!(at(&m).cfg.max_orders, 7);
    at_mut(&mut m).entries = 7;
    let key = at(&m).key.clone();
    m.stop_run(0);
    m.strategy.auto.max_text = "1".into();
    m.open("ETHUSDT.P", "1h");
    m.start_run(0);
    let run = at(&m);
    assert!(run.on, "{}", run.error);
    assert_eq!((run.symbol.as_str(), run.key.as_str(), run.cfg.max_orders, run.entries), ("BTCUSDT.P", key.as_str(), 7, 0));
}

#[test]
fn an_edited_run_uses_its_settings_and_is_deleted_only_stopped() {
    let (mut m, _) = armed();
    m.arm_auto_trade();
    m.delete_auto_run(0);
    assert!(!at(&m).strategy.is_empty(), "a running run was deleted");
    m.edit_auto_run(0);
    assert!(!at(&m).on, "editing leaves it running");
    let run = at_mut(&mut m);
    run.edit_draft.amount = "3".into();
    run.edit_draft.notify_webhook = "https://run.invalid/n".into();
    run.edit_draft.signal_hook = true;
    run.edit_draft.signal_webhook = "https://run.invalid/s".into();
    run.edit_max = "4".into();
    m.save_run_edit(0);
    m.set.auto_trade.amount = "9".into();
    m.start_run(0);
    let cfg = &at(&m).cfg;
    assert_eq!((cfg.amount.as_str(), cfg.max_orders), ("3", 4));
    assert!(cfg.alert_custom && cfg.notify_custom);
    m.set.auto_trade.signal_webhook = "https://global.invalid".into();
    let key = at(&m).key.clone();
    let got = m.signal_alert_settings(&key, &Default::default(), "BTCUSDT.P", "1h");
    assert_eq!(got.1, "https://run.invalid/s");
    m.stop_run(0);
    m.delete_auto_run(0);
    assert!(at(&m).strategy.is_empty() && at(&m).key.is_empty());
}

#[test]
fn another_strategy_on_the_same_market_stops_the_first() {
    let (mut m, _) = armed();
    let first = m.set.auto_trade.ind_id;
    let run = at_mut(&mut m);
    (run.ind_id, run.key, run.strategy) = (first, auto_run_key(first, "BTCUSDT.P", "1h"), "MA 策略".into());
    let second = m.add_indicator("strat_ma_cross").unwrap();
    m.set.auto_trade.ind_id = second;
    m.arm_auto_trade();
    assert!(at(&m).on && at(&m).ind_id == second, "{}", at(&m).error);
    let old = &m.strategy.auto.runs;
    assert!(old.len() == 1 && !old[0].on && old[0].ind_id == first);
    assert!(old[0].last_message.contains("同一品种"), "{}", old[0].last_message);
}

#[test]
fn a_keys_account_and_the_legacy_key() {
    let (mut m, _) = armed();
    assert_eq!(auto_run_key_for_account(1, "BTCUSDT", "1h", " a "), "1|BTCUSDT|1h|a");
    let run = at_mut(&mut m);
    (run.key, run.account_id) = ("1|BTCUSDT.P|1h|acct".into(), "acct".into());
    let old = AutoOrderLog { key: "1|BTCUSDT.P|1h".into(), ..Default::default() };
    assert!(m.auto_log_belongs_to_run(&old, 0));
    at_mut(&mut m).account_id = "other".into();
    assert!(!m.auto_log_belongs_to_run(&old, 0));
}

#[test]
fn a_runs_activity_leaves_rejected_orders_out() {
    let (mut m, _) = armed();
    let run = at_mut(&mut m);
    run.key = "k".into();
    for (status, signal) in [("", "ok"), ("refused", "no")] {
        m.append_auto_order(AutoOrderLog { key: "k".into(), status: status.into(), signal: signal.into(), symbol: "BTCUSDT".into(), ..Default::default() });
    }
    let (n, last, message) = m.auto_run_activity(0);
    assert!(n == 1 && last > 0 && message.contains("ok"), "{n} {message}");
}

#[test]
fn pnl_fee_and_totals() {
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(near(auto_order_pnl(100.0, 110.0, 2.0, "long").unwrap(), 20.0));
    assert!(near(auto_order_pnl(100.0, 90.0, 2.0, "short").unwrap(), 20.0));
    assert!(near(auto_order_pnl(100.0, 110.0, 2.0, "net").unwrap(), 20.0));
    assert!(auto_order_pnl(0.0, 110.0, 2.0, "long").is_none());
    assert!(auto_order_pnl(100.0, 110.0, 0.0, "long").is_none());
    assert!(near(auto_order_fee(100.0, 110.0, 2.0), 0.21));
    assert_eq!(auto_order_fee(0.0, 110.0, 2.0), 0.0);
    for (v, want) in [(0.0, "0.00"), (0.02, "+0.02"), (-0.02, "-0.02"), (0.015, "+0.01"), (0.004, "0.00")] {
        assert_eq!(signed_amount_no_unit(v), want);
    }
    let row = |pnl: f64, fee: f64, has_pnl| AutoOrderLog { pnl, fee, has_pnl, ..Default::default() };
    let got = auto_order_cumulative_pnl(&[row(2.0, 0.2, true), row(0.0, 0.0, false), row(-0.5, 0.1, true)]);
    for (g, w) in got.iter().zip([1.2, -0.6, -0.6]) {
        assert!(near(*g, w), "{got:?}");
    }
    assert!(auto_order_cumulative_pnl(&[]).is_empty());
}

#[test]
fn the_csv_has_every_record() {
    let (mut m, _) = armed();
    let host = crate::host::FakeHost::default();
    m.host = Box::new(host.clone());
    let row = |time: &str, signal: &str, action: &str, price: f64| AutoOrderLog {
        time: time.into(),
        strategy: "MA".into(),
        signal: signal.into(),
        action: action.into(),
        symbol: "BTCUSDT".into(),
        interval: "1h".into(),
        amount: 0.002,
        price,
        account: "Binance".into(),
        ..Default::default()
    };
    let close = AutoOrderLog { entry: 100.0, side: "long".into(), pnl: 0.02, fee: 0.005, has_pnl: true, ..row("2026-01-02T00:00:00Z", "Exit", "平仓", 110.0) };
    m.strategy.auto.orders = vec![row("2026-01-01T00:00:00Z", "Long", "买入", 100.0), close];
    m.strategy.auto.orders_loaded = true;
    m.export_auto_orders_csv(&[]);
    let log = host.log.lock();
    let (_, name, data) = &log.saved[0];
    assert!(name.starts_with("auto-orders-") && name.ends_with(".csv"), "{name}");
    let text = String::from_utf8_lossy(data);
    assert!(text.starts_with("time,symbol,interval,strategy,signal,signal_key,action,side,amount,price,entry,pnl,pnl_currency,fee,cumulative_pnl,account,status,params,size_basis,hook_on,hook_state,hook_status,hook_payload\n"));
    let lines: Vec<&str> = text.trim().split('\n').collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[1].contains("BTCUSDT,1h,MA,Long") && !lines[1].contains(",USDT,"), "{}", lines[1]);
    assert!(lines[2].contains(",0.02000000,USDT,"), "{}", lines[2]);
    assert!(lines[1].contains(",,,0.01500000,Binance") && lines[2].contains(",USDT,0.00500000,0.01500000,Binance"), "{text}");
}

// strategy_journal_test.go

fn journal() -> (Model, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::test();
    m.file = dir.path().join("settings.json");
    (m, dir)
}

fn record(signal: &str) -> AutoOrderLog {
    AutoOrderLog { signal: signal.into(), ..Default::default() }
}

#[test]
fn orders_are_written_and_read_back_newest_first() {
    let (mut m, _dir) = journal();
    m.append_auto_order(record("first"));
    m.append_auto_order(AutoOrderLog { time: "2020-01-01T00:00:00Z".into(), ..record("old") });
    assert!(orders(&m)[0].time.contains('T'));
    assert!(m.auto_orders_path().unwrap().is_file());
    let mut b = Model::test();
    b.file = m.file.clone();
    b.load_auto_orders();
    assert_eq!(orders(&b).iter().map(|o| o.signal.as_str()).collect::<Vec<_>>(), ["first", "old"]);
}

#[test]
fn a_journal_that_cannot_be_written_is_said() {
    let (mut m, dir) = journal();
    std::fs::write(dir.path().join("trading"), "blocked").unwrap();
    m.append_auto_order(record("entry"));
    assert!(!m.strategy.auto.orders_err.is_empty());
    assert_eq!(orders(&m).len(), 1, "failed write discarded the record");
}

#[test]
fn a_journal_error_blocks_entries_and_allows_exits() {
    let (mut m, fake) = armed();
    (m.strategy.auto.orders_loaded, m.strategy.auto.orders_err) = (true, "history unavailable".into());
    m.auto_entry(0, &sig(0, "entry", "L", 1, 100.0));
    assert!(fake.places().is_empty() && at(&m).error == "history unavailable");
    fake.hold_position("BTCUSDT", 1, 0.002, 100.0, 100.0);
    m.auto_exit(0, &sig(0, "exit", "L", 1, 100.0));
    assert_eq!(fake.sent(), "close long BTCUSDT 0.002");
}

#[test]
fn a_damaged_journal_stops_entries_and_is_left_alone() {
    let (mut m, _dir) = journal();
    let path = m.auto_orders_path().unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "[{truncated").unwrap();
    m.load_auto_orders();
    assert!(!m.strategy.auto.orders_err.is_empty());
    m.append_auto_order(record("close"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[{truncated");
}

fn dated(day: &str, n: usize) -> Vec<AutoOrderLog> {
    (0..n).map(|i| AutoOrderLog { time: format!("{day}T00:00:00Z"), sig: format!("{day}-sig-{i}"), key: "run".into(), ..record("L") }).collect()
}

#[test]
fn a_full_journal_moves_its_oldest_day_to_an_archive() {
    let (mut m, _dir) = journal();
    m.strategy.auto.orders_loaded = true;
    m.strategy.auto.orders = [dated("2026-12-09", 5), dated("2026-12-08", 1000)].concat();
    m.save_auto_orders();
    assert_eq!(m.archive_old_auto_orders().unwrap(), 1000);
    assert_eq!(orders(&m).len(), 5);
    assert_eq!(m.auto_archive_dates(), ["2026-12-08"]);
    assert_eq!(m.load_auto_archive("2026-12-08").unwrap().len(), 1000);
    m.save_auto_orders();
    m.strategy.auto.orders_loaded = false;
    m.load_auto_orders();
    assert_eq!(orders(&m).len(), 5);
}

#[test]
fn a_busy_day_keeps_its_newest_rows() {
    let (mut m, _dir) = journal();
    let all = dated("2026-12-08", 1005);
    (m.strategy.auto.orders_loaded, m.strategy.auto.orders) = (true, all.clone());
    m.archive_old_auto_orders().unwrap();
    assert!(orders(&m).len() == 1000 && orders(&m)[0].sig == all[0].sig);
    assert_eq!(m.load_auto_archive("2026-12-08").unwrap().len(), 5);
}

#[test]
fn archiving_twice_merges_and_an_outcome_replaces() {
    let (mut m, _dir) = journal();
    (m.strategy.auto.orders_loaded, m.strategy.auto.orders) = (true, dated("2026-12-08", 1003));
    m.archive_old_auto_orders().unwrap();
    let day = m.load_auto_archive("2026-12-08").unwrap();
    assert_eq!(day.len(), 3);
    let mut updated = day.clone();
    updated[0].status = "已更新".into();
    m.strategy.auto.orders.extend(updated);
    m.archive_old_auto_orders().unwrap();
    let rows = m.load_auto_archive("2026-12-08").unwrap();
    assert!(rows.len() == 3 && rows[0].status == "已更新", "{rows:?}");
}

#[test]
fn a_failed_or_damaged_archive_keeps_every_row() {
    let (mut m, dir) = journal();
    std::fs::create_dir_all(dir.path().join("trading")).unwrap();
    std::fs::write(dir.path().join("trading").join("auto-orders-archive"), "blocked").unwrap();
    (m.strategy.auto.orders_loaded, m.strategy.auto.orders) = (true, dated("2026-12-08", 1001));
    assert!(m.archive_old_auto_orders().is_err());
    assert_eq!(orders(&m).len(), 1001);

    let (mut m, _dir) = journal();
    let path = m.auto_archive_path("2026-12-08").unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "[{broken").unwrap();
    assert!(m.load_auto_archive("2026-12-08").is_err());
    (m.strategy.auto.orders_loaded, m.strategy.auto.orders) = (true, dated("2026-12-08", 1001));
    assert!(m.archive_old_auto_orders().is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[{broken");
}

#[test]
fn hook_records_survive_a_restart() {
    let (mut m, _dir) = journal();
    for (id, payload, status) in [("id-1", "first", ""), ("id-2", "second", "HTTP 500 Internal Server Error")] {
        m.append_auto_hook(AutoHookLog { id: id.into(), key: "k".into(), kind: "signal".into(), payload: payload.into(), done: true, status: status.into(), ..Default::default() });
    }
    let mut c = Model::test();
    c.file = m.file.clone();
    c.load_auto_hooks();
    assert_eq!(c.strategy.auto.hooks.len(), 2);
    assert!(c.find_auto_hook("id-2").is_some_and(|h| h.payload == "second" && !h.status.is_empty()));
    assert!(c.last_auto_hook("k").is_some_and(|h| h.id == "id-2"));
}

// The signal webhook.

#[tokio::test]
async fn a_new_bars_signal_is_posted_once() {
    let (mut m, _) = armed();
    at_mut(&mut m).on = false;
    let h = hook(&mut m, 200);
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "entry", "Long", 1, last.c)]);
    m.strategy_signal_hook();
    let got = h.run(&mut m).await;
    assert_eq!(got.len(), 1, "{}", at(&m).signal_msg);
    let v: serde_json::Value = serde_json::from_str(&got[0]).unwrap();
    assert_eq!((v["symbol"].as_str(), v["action"].as_str()), (Some("BTCUSDT.P"), Some("buy")));
    assert_eq!((v["marketPosition"].as_str(), v["prevMarketPosition"].as_str()), (Some("long"), Some("flat")));
    assert!(!v["time"].as_str().unwrap().is_empty() && !v["price"].as_str().unwrap().is_empty());
    m.strategy_signal_hook();
    assert_eq!(h.run(&mut m).await.len(), 1, "same bar posted again");
    let o = &orders(&m)[0];
    assert!(o.status.starts_with("待确认：") && o.hook_on, "{o:?}");
}

#[tokio::test]
async fn an_armed_run_posts_only_from_the_order_path() {
    let (mut m, fake) = armed();
    m.arm_auto_trade();
    let h = hook(&mut m, 200);
    let last = close_last_bar(&mut m);
    at_mut(&mut m).polled_at = m.now();
    inject(&mut m, vec![sig(last.t, "entry", "Long", 1, last.c)]);
    m.strategy_signal_hook();
    assert!(h.run(&mut m).await.is_empty(), "the chart posted for an armed run");
    m.poll_auto_trade();
    let got = h.run(&mut m).await;
    assert_eq!((got.len(), fake.places().len()), (1, 1), "{}", at(&m).error);
    let v: serde_json::Value = serde_json::from_str(&got[0]).unwrap();
    assert_eq!(v["contracts"], "0.002");
}

#[tokio::test]
async fn a_rejected_entry_alerts_no_size() {
    let (mut m, _) = armed();
    let h = hook(&mut m, 200);
    at_mut(&mut m).cfg.allow_short = false;
    let mut s = sig(99, "entry", "Short", -1, 80000.0);
    s.qty = 2.0;
    m.auto_entry(0, &s);
    let v: serde_json::Value = serde_json::from_str(&h.run(&mut m).await[0]).unwrap();
    assert_eq!(v["contracts"], "0");
    assert!(orders(&m)[0].status.contains("允许做空"));
}

#[tokio::test]
async fn a_failed_push_is_recorded() {
    let (mut m, fake) = armed();
    m.stop_run(0);
    let h = hook(&mut m, 500);
    let s = sig(1, "entry", "L", 1, 100.0);
    let entry = m.auto_run_entry(0);
    let id = m.post_signal_alert("k", "BTCUSDT.P", "1h", &entry, &s, s.time, None);
    h.run(&mut m).await;
    let record = m.find_auto_hook(&id).unwrap();
    assert!(record.done && record.status == "HTTP 500 Internal Server Error", "{record:?}");
    assert!(fake.places().is_empty());
    assert!(orders(&m).len() == 1 && orders(&m)[0].status.contains("信号 Webhook 推送失败"), "{:?}", orders(&m));
}

#[tokio::test]
async fn an_unrecordable_signal_is_not_sent() {
    for failure in ["corrupt", "write-fails"] {
        let (mut m, _) = armed();
        at_mut(&mut m).on = false;
        let dir = tempfile::tempdir().unwrap();
        m.file = dir.path().join("settings.json");
        let path = m.auto_hooks_path().unwrap();
        if failure == "corrupt" {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "{broken").unwrap();
        } else {
            m.load_auto_hooks();
            std::fs::create_dir_all(&path).unwrap();
        }
        let h = hook(&mut m, 200);
        let last = close_last_bar(&mut m);
        inject(&mut m, vec![sig(last.t, "entry", "L", 1, last.c)]);
        m.strategy_signal_hook();
        assert!(h.run(&mut m).await.is_empty(), "{failure}");
        assert!(!at(&m).signal_msg.is_empty(), "{failure}");
    }
}

#[tokio::test]
async fn a_replay_posts_nothing_and_a_chart_switch_replays_nothing() {
    let (mut m, _) = armed();
    at_mut(&mut m).on = false;
    let h = hook(&mut m, 200);
    let last = close_last_bar(&mut m);
    inject(&mut m, vec![sig(last.t, "entry", "L", 1, last.c)]);
    let c = m.c_mut().unwrap();
    (c.replay.active, c.replay.full) = (true, c.bars.clone());
    m.strategy_signal_hook();
    assert!(h.run(&mut m).await.is_empty(), "posted during a replay");
    m.c_mut().unwrap().replay.active = false;
    m.strategy_signal_hook();
    assert_eq!(h.run(&mut m).await.len(), 1);
    // a shorter timeframe's newest closed bar can precede the cursor
    m.c_mut().unwrap().interval = "1m".into();
    at_mut(&mut m).signal_t = m.now() + HOUR;
    m.strategy_signal_hook();
    let closed = m.closed_bar_times().unwrap().0;
    assert_eq!(at(&m).signal_t, closed);
    assert_eq!(h.run(&mut m).await.len(), 1, "chart switch replayed a signal");
}

#[test]
fn a_message_template_is_filled() {
    let (mut m, _) = armed();
    m.set.auto_trade.signal_message =
        "{{ticker}} {{strategy.order.action}} {{strategy.market_position}} qty={{strategy.order.contracts}} size={{strategy.position_size}} sig={{signal}} id={{id}} price={{close}}".into();
    let mut s = sig(1, "entry", "Long", 1, 100.0);
    s.qty = 2.0;
    let got = m.signal_alert_message("", &s, &Default::default(), 0, "BTCUSDT.P", "1h", None);
    assert_eq!(got, "BTCUSDT.P buy long qty=2 size=2 sig=entry id=Long price=100");
}

#[test]
fn exchange_templates_and_the_default_render() {
    const OKX: &str = r#"{"action":"{{strategy.order.action}}","instrument":"{{ticker}}","signalToken":"TOKEN","timestamp":"{{timenow}}","maxLag":"300","investmentType":"base","amount":"{{strategy.order.contracts}}","id":"{{strategy.order.id}}","marketPositionSize":"{{strategy.market_position_size}}","marketPosition":"{{strategy.market_position}}","prevMarketPosition":"{{strategy.prev_market_position}}","prevMarketPositionSize":"{{strategy.prev_market_position_size}}"}"#;
    const BITGET: &str = r#"{"action":"{{strategy.order.action}}","symbol":"{{ticker}}","time":"{{timenow}}","price":"{{close}}","positionSize":"{{strategy.position_size}}","prevMarketPosition":"{{strategy.prev_market_position}}","contracts":"{{strategy.order.contracts}}","marketPosition":"{{strategy.market_position}}"}"#;
    for (msg, kind) in [(OKX, "entry"), (OKX, "exit"), (BITGET, "entry"), (BITGET, "exit"), ("   ", "entry")] {
        let (mut m, _) = armed();
        m.set.auto_trade.signal_message = msg.into();
        let mut s = sig(1, if kind == "exit" { "exit" } else { "entry" }, "Long", 1, 100.0);
        s.qty = 2.0;
        let got = m.signal_alert_message("", &s, &Default::default(), m.now(), "BTCUSDT.P", "1h", None);
        assert!(!got.contains("{{") && !got.contains("}}"), "{got}");
        let v: serde_json::Value = serde_json::from_str(&got).unwrap();
        if msg == OKX {
            let fields = ["marketPositionSize", "marketPosition", "prevMarketPositionSize", "prevMarketPosition"].map(|k| v[k].as_str().unwrap().to_owned());
            assert_eq!(fields, if kind == "entry" { ["2", "long", "0", "flat"] } else { ["0", "flat", "2", "long"] });
        }
        if msg.trim().is_empty() {
            assert!(got.contains("\"marketPosition\""));
        }
    }
}

#[test]
fn a_close_alert_sizes_from_the_position() {
    let (mut m, fake) = armed();
    fake.hold_position("BTCUSDT", -1, 0.05, 80000.0, 80000.0);
    let s = sig(1, "exit", "Exit", -1, 80000.0);
    let entry = m.auto_run_entry(0);
    assert_eq!(m.signal_live_amount("", &s, &entry, "BTCUSDT.P", "1h"), Some(0.05));
    fake.0.lock().positions.clear();
    assert_eq!(m.signal_live_amount("", &s, &entry, "BTCUSDT.P", "1h"), None);
}

#[test]
fn the_hook_state_says_why() {
    let (mut m, _) = armed();
    m.set.auto_trade.signal_hook = false;
    assert_eq!(m.signal_hook_state(""), (false, rb_lang::t("Webhook 未启用")));
    m.set.auto_trade.signal_hook = true;
    m.set.auto_trade.signal_webhook.clear();
    assert_eq!(m.signal_hook_state(""), (false, rb_lang::t("Webhook 地址未配置")));
    m.set.auto_trade.signal_webhook = "https://x.invalid".into();
    assert_eq!(m.signal_hook_state(""), (true, String::new()));
}

#[tokio::test]
async fn the_test_signal_is_previewed_and_sent_without_trading() {
    let (mut m, fake) = armed();
    at_mut(&mut m).on = false;
    let h = hook(&mut m, 200);
    inject(&mut m, vec![sig(1, "entry", "Long", 1, 100.0), sig(2, "exit", "Long", 1, 110.0)]);
    m.set.auto_trade.signal_message =
        "{{ticker}} {{strategy.order.action}} {{signal}} {{id}} qty={{strategy.order.contracts}} pos={{strategy.position_size}} mp={{strategy.market_position}} prev={{strategy.prev_market_position}} prevSize={{strategy.prev_market_position_size}}".into();
    at_mut(&mut m).sim_kind = "entry".into();
    m.build_sim_signal_preview();
    assert_eq!(at(&m).sim_preview, "BTCUSDT.P buy entry Long qty=0.002 pos=0.002 mp=long prev=flat prevSize=0");
    at_mut(&mut m).sim_kind = "exit".into();
    m.build_sim_signal_preview();
    assert_eq!(at(&m).sim_preview, "BTCUSDT.P sell exit Long qty=0.002 pos=0 mp=flat prev=long prevSize=0.002");
    m.send_sim_signal();
    assert_eq!(h.run(&mut m).await, [at(&m).sim_preview.clone()]);
    assert!(at(&m).sim_status.contains("已发送"), "{}", at(&m).sim_status);
    at_mut(&mut m).sim_preview = "edited-test-message".into();
    m.send_sim_signal();
    assert_eq!(h.run(&mut m).await[1], "edited-test-message");
    m.set.auto_trade.signal_webhook.clear();
    m.send_sim_signal();
    assert!(at(&m).sim_status.contains("请先填写信号地址"));
    assert!(fake.places().is_empty());
}

// The paper account.

/// The primary run armed on the paper account, with BTCUSDT.P quoted at `price`.
fn paper(price: f64) -> Model {
    let (mut m, _) = armed();
    m.strategy.auto.broker = Arc::new(PaperBroker);
    m.set.auto_trade.account_id = String::new();
    *at_mut(&mut m) = Default::default();
    m.set.auto_trade.size_mode = "percent".into();
    quote(&mut m, price);
    m.arm_auto_trade();
    assert!(at(&m).on, "{}", at(&m).error);
    m
}

fn quote(m: &mut Model, price: f64) {
    m.quotes.insert("BTCUSDT.P".into(), rb_market::Ticker { symbol: "BTCUSDT.P".into(), last: price, ..Default::default() });
}

#[test]
fn a_paper_run_sizes_protects_stops_and_records() {
    let mut m = paper(100.0);
    (at_mut(&mut m).cfg.sl, at_mut(&mut m).cfg.tp) = ("90".into(), "120".into());
    let last = close_last_bar(&mut m);
    at_mut(&mut m).polled_at = m.now();
    inject(&mut m, vec![sig(last.t, "entry", "L", 1, 100.0)]);
    m.poll_auto_trade();
    let p = m.set.paper.acct.positions[0].clone();
    assert_eq!((p.symbol.as_str(), p.side, p.sl, p.tp), ("BTCUSDT.P", 1, 90.0, 120.0), "{}", at(&m).error);
    // half of the 10000 of the account at 100
    assert!((p.qty - 50.0 / 1.0004).abs() < 1e-6, "{}", p.qty);
    assert_eq!((at(&m).orders, at(&m).entries, at(&m).opening_side), (1, 1, 0));
    assert!(orders(&m)[0].status.is_empty() && orders(&m)[0].size_basis.contains("可用余额"), "{:?}", orders(&m));

    // the account's own stop closes it, and the script's later exit says so
    m.on_price("BTCUSDT.P", 89.0);
    assert!(m.set.paper.acct.positions.is_empty());
    m.auto_exit(0, &sig(last.t + 1, "exit", "X", 1, 89.0));
    assert!(at(&m).error.contains("没有对应方向的持仓"), "{}", at(&m).error);
}

#[test]
fn a_paper_close_keeps_the_estimate_and_a_refusal_moves_nothing() {
    let mut m = paper(100.0);
    m.auto_entry(0, &sig(1, "entry", "L", 1, 100.0));
    let qty = m.set.paper.acct.positions[0].qty;
    quote(&mut m, 110.0);
    m.auto_exit(0, &sig(2, "exit", "L", 1, 110.0));
    assert!(m.set.paper.acct.positions.is_empty() && m.set.paper.acct.trades.len() == 1);
    let close = orders(&m).iter().find(|o| o.has_pnl).unwrap();
    assert!((close.pnl - 10.0 * qty).abs() < 1e-6 && close.status.is_empty(), "{close:?}");

    // a stop on the wrong side, and more than the account holds
    for (sl, mode, amount) in [("200", "percent", ""), ("", "fixed", "1000000")] {
        let cfg = &mut at_mut(&mut m).cfg;
        (cfg.sl, cfg.size_mode, cfg.amount) = (sl.into(), mode.into(), amount.into());
        m.auto_entry(0, &sig(3, "entry", "L", 1, 110.0));
        assert!(m.set.paper.acct.positions.is_empty() && !at(&m).error.is_empty());
    }
}

// mcp_scripts_test.go: TestMCPLeavesLiveScripts, the runs' half.

#[test]
fn a_running_strategys_script_is_locked() {
    let (mut m, _) = armed();
    let key = "strat_ma_cross";
    at_mut(&mut m).ind_id = m.set.auto_trade.ind_id;
    assert!(m.script_lock(key, true).contains("running"));
    at_mut(&mut m).on = false;
    assert_eq!(m.script_lock(key, true), "");
    // an armed run whose chart shows another market
    (at_mut(&mut m).on, at_mut(&mut m).symbol) = (true, "ETHUSDT.P".into());
    assert!(m.script_lock(key, true).contains("running"));
    at_mut(&mut m).on = false;
    (m.set.auto_trade.signal_hook, m.set.auto_trade.signal_webhook) = (true, "https://example.com/hook".into());
    assert!(m.script_lock(key, true).contains("webhook"));
    m.set.auto_trade.signal_hook = false;
    assert_eq!(m.script_lock(key, true), "");
}

// startup_cache_test.go: a chart that shows its cached bars, the strategy half.

/// Gives the current cell a shared feed still showing the cache.
fn cache_preview(m: &mut Model, id: u64) {
    let cell = m.c().unwrap().id;
    let feed = crate::app::SharedFeed { id, key: format!("preview-{id}"), revision: 0, cache_group: 0, preview: true, cells: vec![cell], tasks: Vec::new() };
    m.feeds.insert(id, feed);
    m.c_mut().unwrap().share = Some(id);
}

#[test]
fn a_cached_preview_neither_trades_nor_alerts() {
    let (mut m, fake) = armed();
    let h = hook(&mut m, 200);
    cache_preview(&mut m, 901);
    let last = close_last_bar(&mut m);
    let s = sig(last.t, "entry", "Long", 1, last.c);
    inject(&mut m, vec![s.clone()]);
    at_mut(&mut m).queue = vec![s];
    at_mut(&mut m).signal_t = last.t - HOUR;
    m.poll_auto_trade();
    m.strategy_signal_hook();
    assert!(at(&m).queue.is_empty() && at(&m).resync && at(&m).signal_t == 0);
    // the waiting signal is journaled as not sent, nothing reaches the account
    assert!(fake.0.lock().orders.is_empty(), "an order went out");
    assert!(h.bodies.lock().is_empty());
    assert!(m.closed_bar_times().is_none(), "the cache provided a live bar");
    assert!(m.run_bar_times(0).is_none());

    m.feeds.get_mut(&901).unwrap().preview = false;
    assert_eq!(m.closed_bar_times().map(|t| t.0), Some(last.t));
}

/// mcp_scripts.go's lock: an assistant may not write the script that is open in
/// the editor.
#[tokio::test]
async fn a_script_open_in_the_editor_is_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let src = "//@version=6\nindicator(\"Open\")\nplot(close)\n";
    let file = dir.path().join("OpenInEditor.pine");
    std::fs::write(&file, src).unwrap();
    let mut m = Model::test();
    (m.set.local_api_key, m.set.ai_scripts) = ("k".into(), true);
    m.custom.dir = Some(dir.path().to_path_buf());
    let (files, _) = crate::custom::read_scripts(dir.path(), &Default::default());
    m.take_scripts(files, false);

    async fn write(m: &mut Model, source: String) -> Result<serde_json::Value, String> {
        let post = m.post();
        let args = serde_json::json!({"name": "OpenInEditor", "source": source});
        let call = tokio::spawn(async move { crate::mcp_scripts::write(args, "Bearer k".into(), &post).await });
        while !call.is_finished() {
            m.drain();
            tokio::task::yield_now().await;
        }
        call.await.unwrap()
    }

    let changed = format!("{src}// v2\n");
    m.open_editor("pine:OpenInEditor", "");
    let why = write(&mut m, changed.clone()).await.unwrap_err();
    assert!(why.contains("open in Stork Market's editor"), "{why}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), src);
    m.leave_editor();
    write(&mut m, changed.clone()).await.unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), changed);
}

// strategy_inputs_test.go: the workbook's last sheet.

const XLSX_INPUTS: &str = r#"//@version=6
strategy("Every Input", overlay = true, initial_capital = 5000, commission_type = strategy.commission.percent, commission_value = 0.04)
len = input.int(9, "Length", minval = 2, maxval = 200, group = "Fast")
len2 = input.int(21, "Length", minval = 2, maxval = 200, group = "Slow")
shift = input.float(-0.5, "+Shift", minval = -5, maxval = 5)
short = input.bool(true, "Allow Short")
mode = input.string("=EMA", "Mode", options = ["=EMA", "-SMA", "'Raw"])
src = input.source(hl2, "Source")
from = input.time(timestamp(2020, 1, 2, 3, 4), "Start")
tf = input.timeframe("240", "Higher TF")
col = input.color(#2962ff80, "Line Color")
mult = input.int(10, "Multiplier", options = [10, 20])
session = input.session("0930-1600", "Session")
a = mode == "-SMA" ? ta.sma(src, len) : ta.ema(src, len)
b = ta.ema(close, len2)
if ta.crossover(a, b + shift) and time > from
    strategy.entry("L", strategy.long)
if ta.crossunder(a, b + shift)
    if short
        strategy.entry("S", strategy.short)
    else
        strategy.close("L")
plot(a, "A", color = col)
"#;

/// The cells of sheet `n`: its text, and whether a number.
fn sheet(data: &[u8], n: usize) -> std::collections::HashMap<String, (String, bool)> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(data)).unwrap();
    let mut xml = String::new();
    zip.by_name(&format!("xl/worksheets/sheet{n}.xml")).unwrap().read_to_string(&mut xml).unwrap();
    let between = |s: &str, a: &str, b: &str| s.split_once(a).and_then(|(_, r)| r.split_once(b)).map(|(v, _)| v.to_string());
    xml.split("<c ")
        .skip(1)
        .map(|c| {
            let c = c.split("</c>").next().unwrap();
            let at = between(c, "r=\"", "\"").unwrap();
            let number = !c.contains("t=\"inlineStr\"") && !c.contains("t=\"b\"");
            let value = between(c, "<v>", "</v>").or_else(|| c.split_once("<t").and_then(|(_, r)| between(r, ">", "</t>"))).unwrap_or_default();
            (at, (value.replace("&#39;", "'").replace("&#34;", "\""), number))
        })
        .collect()
}

#[test]
fn the_reports_workbook_says_what_it_ran_on() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("XlsxInputs.pine"), XLSX_INPUTS).unwrap();
    let mut m = Model::test();
    let host = crate::host::FakeHost::default();
    m.host = Box::new(host.clone());
    m.custom.dir = Some(dir.path().to_path_buf());
    let (files, _) = crate::custom::read_scripts(dir.path(), &Default::default());
    m.take_scripts(files, false);
    let id = m.add_indicator("pine:XlsxInputs").unwrap();
    m.strategy.id = id;
    let params = &mut m.c_mut().unwrap().indicators.iter_mut().find(|i| i.id == id).unwrap().params;
    (params[0], params[4]) = (12.0, 1.0);
    let bars = m.c().unwrap().bars.clone();
    let day = |i: usize| chrono::TimeZone::timestamp_millis_opt(&chrono::Local, bars[i].t).unwrap().format("%Y-%m-%d").to_string();
    let export = |m: &mut Model| {
        m.export_strategy_excel();
        let (_, _, data) = host.log.lock().saved.last().expect("nothing was saved").clone();
        sheet(&data, 5)
    };

    m.strategy.range.preset = "30d".into();
    let got = export(&mut m);
    let want: [(&str, &str, bool); 20] = [
        ("回测背景", "", false), ("策略", "Every Input", false), ("品种", "BTC/USDT", false), ("周期", "1小时", false), ("日期范围", "", false),
        ("初始资金", "5000", true), ("手续费", "0.04%", false), ("", "", false), ("参数", "数值", false), ("Length (Fast)", "12", true),
        ("Length (Slow)", "21", true), ("+Shift", "-0.5", true), ("Allow Short", "true", false), ("Mode", "-SMA", false),
        ("Source", "(高+低)/2", false), ("Start", "2020-01-02 03:04 UTC", false), ("Higher TF", "4h", false), ("Line Color", "#2962ff80", false),
        ("Multiplier", "10", true), ("Session", "0930-1600", false),
    ];
    for (i, (name, value, number)) in want.iter().enumerate() {
        let row = i + 1;
        let a = got.get(&format!("A{row}")).map_or("", |c| c.0.as_str());
        assert_eq!(a, *name, "row {row}");
        // the range's own dates are checked below
        if *name == "日期范围" {
            continue;
        }
        let b = got.get(&format!("B{row}")).cloned().unwrap_or_default();
        assert_eq!((b.0.as_str(), b.1 && !b.0.is_empty()), (*value, *number), "row {row} {name}");
    }
    assert!(!got.contains_key("A21"), "a row too many");
    // 600 hours are 25 days, all of them in the last 30
    assert_eq!(got["B5"].0, format!("{} ~ {}", day(0), day(599)));

    // the dates are of the bars the result came from
    let custom = |m: &mut Model, from: String, to: String| {
        let r = &mut m.strategy.range;
        (r.preset, r.from, r.to) = ("custom".into(), from, to);
    };
    custom(&mut m, day(200), day(400));
    assert_eq!(export(&mut m)["B5"].0, format!("{} ~ {}", day(200), day(400)));
    custom(&mut m, "2001-01-01".into(), "2001-02-01".into());
    assert_eq!(export(&mut m)["B5"].0, format!("{} ~ {}", day(0), day(599)));
}

/// A close's notification names no side, as Go's: "buy" would read as an order.
#[tokio::test]
async fn a_closes_notification_names_no_side() {
    let mut m = paper(100.0);
    let h = hook(&mut m, 200);
    m.set.auto_trade.signal_hook = false;
    let a = at_mut(&mut m);
    (a.cfg.notify_custom, a.cfg.notify_webhook) = (true, "https://hook.invalid/order".into());
    m.auto_entry(0, &sig(1, "entry", "L", 1, 100.0));
    m.auto_exit(0, &sig(2, "exit", "L", 1, 100.0));
    let sides: Vec<(String, String)> = h
        .run(&mut m)
        .await
        .iter()
        .filter_map(|b| serde_json::from_str::<serde_json::Value>(b).ok())
        .filter(|v| v["Event"] == "paper_order")
        .map(|v| (v["Kind"].as_str().unwrap().into(), v["Side"].as_str().unwrap().into()))
        .collect();
    assert!(sides.contains(&("entry".into(), "buy".into())) && sides.contains(&("close".into(), String::new())), "{sides:?}");
}
