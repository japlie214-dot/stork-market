//! Go's strategy.go: the backtest of strategy() scripts.

use rb_lang::{t, tf};

use crate::Bar;
use crate::builtins::given;
use crate::compile::{
    Bfn, CResult, Compiler, Cx, NumFn, Registry, StrFn, VKind, is_na_x, konst_x, nothing, num_x, str_x, truth, void_x,
};
use crate::decl::{konst_num, konst_str};
use crate::lex::{Text, err_at};
use crate::obj::{DEFAULT_OBJECTS, MAX_OBJECTS, MAX_POLYLINES};
use crate::parse::CallX;
use crate::run::{Env, Machine};

/// The capital, sizing, fee, and execution parameters declared by
/// strategy(...).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrategyConfig {
    pub initial_capital: f64,
    /// "percent_of_equity", "fixed", "cash"
    pub default_qty_type: String,
    pub default_qty_value: f64,
    /// "percent", "cash_per_order", "cash_per_contract"
    pub commission_type: String,
    pub commission_value: f64,
    /// in minticks
    pub slippage: i64,
    pub pyramiding: i64,
    pub process_on_close: bool,
}

/// One completed round-trip trade produced by a strategy run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrategyTrade {
    pub id: i64,
    pub entry_id: String,
    pub exit_id: String,
    /// +1 long, -1 short
    pub side: i64,
    pub qty: f64,
    pub entry_bar: usize,
    pub exit_bar: usize,
    pub entry_time: i64,
    pub exit_time: i64,
    pub entry: f64,
    pub exit: f64,
    pub fee: f64,
    pub pnl: f64,
    pub return_pct: f64,
    pub cum_equity: f64,
}

/// One live-tradable event from a strategy run: an entry fill, an exit fill or
/// a close, on the bar it happened. Auto trading watches the newest signals to
/// mirror them onto the connected exchange account.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrategySignal {
    /// bar index in the run the signal was produced
    pub bar: usize,
    /// bar start, Unix ms
    pub time: i64,
    /// "entry", "exit" or "close"
    pub kind: &'static str,
    /// strategy.entry / strategy.exit id
    pub id: String,
    /// +1 long, -1 short, 0 for a full close
    pub side: i64,
    /// fill price the backtest used
    pub price: f64,
    /// filled quantity, NaN when the close was all
    pub qty: f64,
    /// absolute protective prices from strategy.exit, NaN when none
    pub sl: f64,
    pub tp: f64,
    /// the signal's comment, suitable for an order note
    pub comment: String,
}

/// The backtest summary, open position, closed trades, and per-bar
/// mark-to-market equity curve.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StrategyResult {
    pub initial_capital: f64,
    pub equity: f64,
    pub cash: f64,
    pub net_profit: f64,
    pub net_profit_pct: f64,
    pub gross_profit: f64,
    pub gross_loss: f64,
    pub total_trades: i64,
    pub winning_trades: i64,
    pub losing_trades: i64,
    pub win_rate: f64,
    pub profit_factor: f64,
    pub max_drawdown: f64,
    pub max_drawdown_pct: f64,
    pub sharpe_ratio: f64,
    pub avg_trade: f64,
    pub avg_win: f64,
    pub avg_loss: f64,

    /// +1 long, -1 short, 0 flat
    pub pos_side: i64,
    pub pos_size: f64,
    pub pos_avg_price: f64,
    pub pos_entry_bar: usize,
    pub pos_entry_time: i64,
    pub pos_entry_id: String,

    pub trades: Vec<StrategyTrade>,
    pub signals: Vec<StrategySignal>,
    pub equity_curve: Vec<f64>,
}

#[derive(Clone)]
enum Order {
    Entry,
    Close,
    CloseAll,
}

#[derive(Clone)]
struct PendingOrder {
    kind: Order,
    id: Text,
    side: i64,
    qty: f64,
    qty_pct: f64,
    limit: f64,
    stop: f64,
    comment: Text,
    placed_bar: usize,
}

#[derive(Clone, Default)]
struct ExitOrder {
    id: Text,
    from_entry: Text,
    qty: f64,
    qty_pct: f64,
    profit: f64,
    limit: f64,
    loss: f64,
    stop: f64,
    trail_price: f64,
    trail_points: f64,
    trail_offset: f64,
    trail_active: bool,
    trail_extreme: f64,
    trail_stop: f64,
    comment: Text,
    comment_profit: Text,
    comment_loss: Text,
    comment_trail: Text,
    placed_bar: usize,
}

#[derive(Clone)]
struct StrategyLot {
    entry_id: Text,
    qty: f64,
    entry_price: f64,
    entry_fee: f64,
    entry_bar: usize,
    entry_time: i64,
}

/// What a backtest has but its histories: the part a checkpoint copies.
#[derive(Clone, Default)]
struct Position {
    cash: f64,
    gross_profit: f64,
    gross_loss: f64,
    winning_trades: i64,
    losing_trades: i64,

    side: i64,
    qty: f64,
    avg_price: f64,
    entry_fee: f64,
    entry_bar: usize,
    entry_time: i64,
    entry_id: Text,

    lots: Vec<StrategyLot>,
    pending: Vec<PendingOrder>,
    exits: Vec<ExitOrder>,

    sum_pnl: f64,
    return_sum: f64,
    return_squares: f64,
    return_count: usize,
    peak_equity: f64,
    max_dd: f64,
    max_dd_pct: f64,
}

/// The working state of a backtest.
pub(crate) struct StrategyState {
    pub cfg: StrategyConfig,
    pos: Position,
    trades: Vec<StrategyTrade>,
    signals: Vec<StrategySignal>,
    equity_curve: Vec<f64>,
    pos_size_hist: Vec<f64>,
}

/// Makes to what from is, both holding the same entries as far as the shorter
/// goes: a run's trades and signals only append, and what rolls back cuts.
fn sync_prefix<T: Clone>(to: &mut Vec<T>, from: &[T]) {
    to.truncate(from.len());
    to.extend_from_slice(&from[to.len()..]);
}

fn resize_history(b: &mut Vec<f64>, n: usize, keep: usize) {
    b.truncate(keep.min(n));
    if b.capacity() < n {
        b.reserve_exact(n + n / 4 + 64 - b.len());
    }
    b.resize(n, 0.0);
}

fn valid_price(p: f64) -> bool {
    p > 0.0 && p.is_finite()
}

/// The quantity an order of qty, or qty_pct percent, takes of matched.
fn part_of(matched: f64, qty: f64, qty_pct: f64) -> f64 {
    if !qty.is_nan() && qty > 0.0 {
        qty.min(matched)
    } else if !qty_pct.is_nan() && qty_pct > 0.0 {
        matched * qty_pct.min(100.0) / 100.0
    } else {
        matched
    }
}

impl StrategyState {
    pub(crate) fn new(mut cfg: StrategyConfig, bars: usize) -> Box<StrategyState> {
        if cfg.initial_capital <= 0.0 {
            cfg.initial_capital = 10000.0;
        }
        let pos = Position { cash: cfg.initial_capital, peak_equity: cfg.initial_capital, ..Position::default() };
        Box::new(StrategyState {
            cfg,
            pos,
            trades: Vec::new(),
            signals: Vec::new(),
            equity_curve: vec![0.0; bars],
            pos_size_hist: vec![0.0; bars],
        })
    }

    /// A copy of the state into dst (or a new one): what runs the newest bar
    /// again starts from. The histories are dst's own: the bars before the one
    /// run again hold the same in every state of a run.
    pub(crate) fn checkpoint(&self, dst: Option<Box<StrategyState>>) -> Box<StrategyState> {
        let mut dst = dst.unwrap_or_else(|| StrategyState::new(self.cfg.clone(), 0));
        dst.pos.clone_from(&self.pos);
        sync_prefix(&mut dst.trades, &self.trades);
        sync_prefix(&mut dst.signals, &self.signals);
        dst
    }

    /// Sizes the per-bar histories to n bars, keeping the first keep.
    pub(crate) fn ensure_len(&mut self, n: usize, keep: usize) {
        resize_history(&mut self.equity_curve, n, keep);
        resize_history(&mut self.pos_size_hist, n, keep);
    }

    fn fee(&self, price: f64, qty: f64) -> f64 {
        let value = self.cfg.commission_value;
        if value <= 0.0 || qty <= 0.0 || !valid_price(price) {
            return 0.0;
        }
        match self.cfg.commission_type.as_str() {
            "cash_per_order" => value,
            "cash_per_contract" => qty * value,
            _ => price * qty * (value / 100.0), // "percent"
        }
    }

    fn open_profit(&self, mark: f64) -> f64 {
        let p = &self.pos;
        if p.side == 0 || !valid_price(mark) {
            return 0.0;
        }
        (mark - p.avg_price) * p.side as f64 * p.qty - p.entry_fee
    }

    fn equity(&self, mark: f64) -> f64 {
        self.pos.cash + self.open_profit(mark)
    }

    fn position_size(&self) -> f64 {
        self.pos.side as f64 * self.pos.qty
    }

    fn slip_price(&self, price: f64, buy: bool, tick: f64) -> f64 {
        if self.cfg.slippage <= 0 || tick <= 0.0 {
            return price;
        }
        let slip = self.cfg.slippage as f64 * tick;
        if buy { price + slip } else { rb_lang::go::max(price - slip, tick) }
    }

    fn default_qty(&self, price: f64) -> f64 {
        if !valid_price(price) {
            return 0.0;
        }
        let value = self.cfg.default_qty_value;
        match self.cfg.default_qty_type.as_str() {
            "fixed" => value,
            "cash" => value / price,
            _ => rb_lang::go::max(self.equity(price), 0.0) * (value / 100.0) / price, // "percent_of_equity"
        }
    }

    fn sync_pos(&mut self) {
        let p = &mut self.pos;
        let Some(first) = p.lots.first() else {
            (p.side, p.qty, p.avg_price, p.entry_fee) = (0, 0.0, 0.0, 0.0);
            (p.entry_bar, p.entry_time, p.entry_id) = (0, 0, Text::default());
            return;
        };
        let (mut qty, mut cost, mut fee) = (0.0, 0.0, 0.0);
        for lot in &p.lots {
            qty += lot.qty;
            cost += lot.entry_price * lot.qty;
            fee += lot.entry_fee;
        }
        p.qty = qty;
        p.avg_price = if p.lots.len() == 1 {
            first.entry_price
        } else if qty > 0.0 {
            cost / qty
        } else {
            0.0
        };
        p.entry_fee = fee;
        (p.entry_bar, p.entry_time, p.entry_id) = (first.entry_bar, first.entry_time, first.entry_id.clone());
    }

    /// The quantity and average price of the lots of entry_id, "" for all.
    fn matched_lots(&self, entry_id: &str) -> Option<(f64, f64)> {
        if self.pos.side == 0 {
            return None;
        }
        let (mut qty, mut cost, mut first, mut count) = (0.0, 0.0, 0.0, 0);
        for lot in self.pos.lots.iter().filter(|l| entry_id.is_empty() || &*l.entry_id == entry_id) {
            if count == 0 {
                first = lot.entry_price;
            }
            qty += lot.qty;
            cost += lot.entry_price * lot.qty;
            count += 1;
        }
        if count == 0 || qty <= 0.0 {
            return None;
        }
        Some((qty, if count == 1 { first } else { cost / qty }))
    }

    fn has_entry(&self, entry_id: &str) -> bool {
        self.pos.lots.iter().any(|l| &*l.entry_id == entry_id)
            || self.pos.pending.iter().any(|o| matches!(o.kind, Order::Entry) && &*o.id == entry_id)
    }

    fn prune_exits_for_entry(&mut self, entry_id: &str) {
        if entry_id.is_empty() || self.has_entry(entry_id) {
            return;
        }
        self.pos.exits.retain(|x| &*x.from_entry != entry_id);
    }

    /// Adds a lot and reports whether it did: an entry past the pyramiding
    /// limit, or against an open position, changes nothing.
    fn open_position(&mut self, side: i64, qty: f64, price: f64, bar: usize, time: i64, id: Text) -> bool {
        if (side != 1 && side != -1) || !valid_price(price) || qty <= 0.0 || !qty.is_finite() {
            return false;
        }
        if self.pos.side != 0 && self.pos.side != side {
            return false;
        }
        if self.pos.side == side && self.pos.lots.len() as i64 >= self.cfg.pyramiding.max(1) {
            return false;
        }
        self.pos.side = side;
        let entry_fee = self.fee(price, qty);
        self.pos.lots.push(StrategyLot { entry_id: id, qty, entry_price: price, entry_fee, entry_bar: bar, entry_time: time });
        self.sync_pos();
        true
    }

    fn close_lots(&mut self, entry_id: &str, close_qty: f64, exit: f64, bar: usize, time: i64, exit_id: &str) -> bool {
        if self.pos.side == 0 || self.pos.lots.is_empty() || !valid_price(exit) {
            return false;
        }
        let Some((matched, _)) = self.matched_lots(entry_id) else { return false };
        let mut target = close_qty;
        if target <= 0.0 || target.is_nan() || target > matched {
            target = matched;
        }
        let order_exit_fee = self.fee(exit, target);
        let mut rem = target;
        let mut closed = false;
        let mut kept = Vec::with_capacity(self.pos.lots.len());
        for mut lot in std::mem::take(&mut self.pos.lots) {
            if !entry_id.is_empty() && &*lot.entry_id != entry_id || rem <= 1e-12 {
                kept.push(lot);
                continue;
            }
            let mut take = lot.qty;
            if take > rem {
                take = rem;
            }
            let full = lot.qty - take <= 1e-12;
            if full {
                take = lot.qty;
            }
            let frac = if full { 1.0 } else { take / lot.qty };
            let entry_fee = lot.entry_fee * frac;
            let exit_fee = if self.cfg.commission_type == "cash_per_order" && take < target {
                order_exit_fee * (take / target)
            } else {
                self.fee(exit, take)
            };
            let fee = entry_fee + exit_fee;
            let gross = (exit - lot.entry_price) * self.pos.side as f64 * take;
            let pnl = gross - fee;
            let notional = lot.entry_price * take;
            let return_pct = if notional > 0.0 { pnl / notional * 100.0 } else { 0.0 };
            self.pos.cash += pnl;
            self.pos.sum_pnl += pnl;
            if pnl > 0.0 {
                self.pos.winning_trades += 1;
                self.pos.gross_profit += pnl;
            } else if pnl < 0.0 {
                self.pos.losing_trades += 1;
                self.pos.gross_loss += -pnl;
            }
            self.trades.push(StrategyTrade {
                id: self.trades.len() as i64 + 1,
                entry_id: lot.entry_id.to_string(),
                exit_id: exit_id.to_owned(),
                side: self.pos.side,
                qty: take,
                entry_bar: lot.entry_bar,
                exit_bar: bar,
                entry_time: lot.entry_time,
                exit_time: time,
                entry: lot.entry_price,
                exit,
                fee,
                pnl,
                return_pct,
                cum_equity: self.pos.cash,
            });
            rem -= take;
            closed = true;
            if !full {
                lot.qty -= take;
                lot.entry_fee -= entry_fee;
                kept.push(lot);
            }
        }
        self.pos.lots = kept;
        if closed {
            self.signals.push(StrategySignal {
                bar,
                time,
                kind: "exit",
                id: exit_id.to_owned(),
                side: self.pos.side,
                price: exit,
                qty: target,
                // Go leaves an exit's SL and TP zero, not NaN
                sl: 0.0,
                tp: 0.0,
                comment: exit_id.to_owned(),
            });
        }
        self.sync_pos();
        closed
    }

    fn has_pending_entry(&self, id: &str) -> bool {
        !id.is_empty() && self.pos.pending.iter().any(|o| matches!(o.kind, Order::Entry) && &*o.id == id)
    }

    fn prune_exits_for_flat(&mut self, keep_entry: &str, placed_bar: Option<usize>) {
        let mut exits = std::mem::take(&mut self.pos.exits);
        exits.retain(|x| {
            !keep_entry.is_empty()
                && (&*x.from_entry == keep_entry || x.from_entry.is_empty() && Some(x.placed_bar) == placed_bar)
                || self.has_pending_entry(&x.from_entry)
        });
        self.pos.exits = exits;
    }

    fn queue_entry(&mut self, id: Text, side: i64, qty: f64, limit: f64, stop: f64, comment: Text, bar: usize) {
        if side != 1 && side != -1 {
            return;
        }
        let order =
            PendingOrder { kind: Order::Entry, id, side, qty, qty_pct: 0.0, limit, stop, comment, placed_bar: bar };
        match self.pos.pending.iter_mut().find(|o| matches!(o.kind, Order::Entry) && o.id == order.id) {
            Some(o) => *o = order,
            None => self.pos.pending.push(order),
        }
    }

    fn queue(&mut self, kind: Order, id: Text, comment: Text, qty: f64, qty_pct: f64, bar: usize) {
        self.pos.pending.push(PendingOrder {
            kind,
            id,
            side: 0,
            qty,
            qty_pct,
            limit: 0.0,
            stop: 0.0,
            comment,
            placed_bar: bar,
        });
    }

    fn exec_close(&mut self, id: &str, comment: &str, qty: f64, qty_pct: f64, bar: usize, time: i64, price: f64, tick: f64) {
        let Some((matched, _)) = self.matched_lots(id) else { return };
        let close_qty = part_of(matched, qty, qty_pct);
        let exit_id = [comment, id].into_iter().find(|s| !s.is_empty()).unwrap_or("Close");
        let fill = self.slip_price(price, self.pos.side < 0, tick);
        self.close_lots(id, close_qty, fill, bar, time, exit_id);
        if self.pos.side == 0 {
            self.prune_exits_for_flat("", None);
        } else if !id.is_empty() {
            self.prune_exits_for_entry(id);
        }
    }

    fn register_exit(&mut self, mut exit: ExitOrder) {
        match self.pos.exits.iter_mut().find(|x| x.id == exit.id) {
            Some(old) => {
                // Preserve trailing state if already tracking the same exit id.
                exit.trail_active = old.trail_active;
                exit.trail_extreme = old.trail_extreme;
                exit.trail_stop = old.trail_stop;
                *old = exit;
            }
            None => self.pos.exits.push(exit),
        }
    }

    fn cancel(&mut self, id: &str) {
        self.pos.pending.retain(|o| &*o.id != id);
        self.pos.exits.retain(|x| &*x.id != id);
    }

    fn cancel_all(&mut self) {
        self.pos.pending.clear();
        self.pos.exits.clear();
    }

    /// The absolute stop and target a strategy.exit attached to id, so the
    /// live bridge can protect the mirrored order too.
    fn entry_protection(&self, id: &str, price: f64, tick: f64) -> (f64, f64) {
        let (mut sl, mut tp) = (f64::NAN, f64::NAN);
        let side = self.pos.side as f64;
        for x in self.pos.exits.iter().filter(|x| &*x.from_entry == id || x.from_entry.is_empty()) {
            if valid_price(x.stop) {
                sl = x.stop;
            } else if x.loss > 0.0 {
                sl = price - side * x.loss * tick;
            }
            if valid_price(x.limit) {
                tp = x.limit;
            } else if x.profit > 0.0 {
                tp = price + side * x.profit * tick;
            }
        }
        (sl, tp)
    }

    fn fill_entry(&mut self, order: &PendingOrder, fill: f64, bar: usize, time: i64, tick: f64) {
        let price = self.slip_price(fill, order.side > 0, tick);
        if !valid_price(price) {
            return;
        }
        if self.pos.side == -order.side {
            let label = if order.comment.is_empty() { &order.id } else { &order.comment };
            self.close_lots("", self.pos.qty, price, bar, time, label);
            self.prune_exits_for_flat(&order.id, Some(order.placed_bar));
        }
        let mut qty = order.qty;
        if qty.is_nan() || qty <= 0.0 {
            qty = self.default_qty(price);
        }
        // Live trading mirrors these signals, so an entry the backtest refused
        // must not become one.
        if !self.open_position(order.side, qty, price, bar, time, order.id.clone()) {
            return;
        }
        let (sl, tp) = self.entry_protection(&order.id, price, tick);
        self.signals.push(StrategySignal {
            bar,
            time,
            kind: "entry",
            id: order.id.to_string(),
            side: order.side,
            price,
            qty,
            sl,
            tp,
            comment: order.comment.to_string(),
        });
    }

    /// Runs each pending order through fill, which says whether it stays. The
    /// list is compacted in place as the orders go, so that what fill looks up
    /// in it sees those still to be looked at.
    fn work_orders(&mut self, mut fill: impl FnMut(&mut Self, &PendingOrder) -> bool) {
        let mut kept = 0;
        for i in 0..self.pos.pending.len() {
            let order = self.pos.pending[i].clone();
            if fill(self, &order) {
                self.pos.pending[kept] = order;
                kept += 1;
            }
        }
        self.pos.pending.truncate(kept);
    }

    /// Fills the working orders against bar i, before the script runs on it.
    pub(crate) fn before_bar(&mut self, i: usize, bar: Bar, tick: f64) {
        // 1. Process pending orders placed on earlier bars.
        self.work_orders(|st, o| {
            if o.placed_bar >= i {
                return true;
            }
            match o.kind {
                Order::Close => st.exec_close(&o.id, &o.comment, o.qty, o.qty_pct, i, bar.t, bar.o, tick),
                Order::CloseAll => st.exec_close("", &o.comment, f64::NAN, f64::NAN, i, bar.t, bar.o, tick),
                Order::Entry => {
                    let (long, short) = (o.side > 0, o.side < 0);
                    let fill = match (valid_price(o.limit), valid_price(o.stop)) {
                        (false, false) => Some(bar.o),
                        (true, false) if long && bar.l <= o.limit => Some(bar.o.min(o.limit)),
                        (true, false) if short && bar.h >= o.limit => Some(bar.o.max(o.limit)),
                        (false, true) if long && bar.h >= o.stop => Some(bar.o.max(o.stop)),
                        (false, true) if short && bar.l <= o.stop => Some(bar.o.min(o.stop)),
                        // Stop-limit: trigger on stop, fill at limit if
                        // reachable on this bar.
                        (true, true) if long && bar.h >= o.stop && bar.l <= o.limit => {
                            Some(bar.o.max(o.stop).min(o.limit))
                        }
                        (true, true) if short && bar.l <= o.stop && bar.h >= o.limit => {
                            Some(bar.o.min(o.stop).max(o.limit))
                        }
                        _ => None,
                    };
                    match fill {
                        Some(price) => st.fill_entry(o, price, i, bar.t, tick),
                        None => return true,
                    }
                }
            }
            false
        });

        // 2. Check active strategy.exit stop/limit/trailing brackets against bar.
        if self.pos.side == 0 || self.pos.exits.is_empty() {
            return;
        }
        let mut kept = Vec::with_capacity(self.pos.exits.len());
        let mut closed_entries = Vec::new();
        for mut x in std::mem::take(&mut self.pos.exits) {
            if self.pos.side == 0 {
                if self.has_pending_entry(&x.from_entry) {
                    kept.push(x);
                }
                continue;
            }
            let Some((matched, price)) = self.matched_lots(&x.from_entry) else {
                kept.push(x);
                continue;
            };
            let side = self.pos.side as f64;
            let long = self.pos.side > 0;
            let mut stop = x.stop;
            if !valid_price(stop) && x.loss > 0.0 {
                stop = price - side * x.loss * tick;
            }
            let mut limit = x.limit;
            if !valid_price(limit) && x.profit > 0.0 {
                limit = price + side * x.profit * tick;
            }
            // Trailing stop resolution.
            let mut trail = None;
            if x.trail_offset > 0.0 {
                let off = x.trail_offset * tick;
                if !x.trail_active {
                    let mut act = price;
                    if valid_price(x.trail_price) {
                        act = x.trail_price;
                    } else if x.trail_points >= 0.0 {
                        act = price + side * x.trail_points * tick;
                    }
                    if long && bar.h >= act {
                        (x.trail_active, x.trail_extreme, x.trail_stop) = (true, bar.h, bar.h - off);
                    } else if !long && bar.l <= act {
                        (x.trail_active, x.trail_extreme, x.trail_stop) = (true, bar.l, bar.l + off);
                    }
                } else if long {
                    if bar.l <= x.trail_stop {
                        trail = Some(bar.o.min(x.trail_stop));
                    } else if bar.h > x.trail_extreme {
                        (x.trail_extreme, x.trail_stop) = (bar.h, bar.h - off);
                    }
                } else if bar.h >= x.trail_stop {
                    trail = Some(bar.o.max(x.trail_stop));
                } else if bar.l < x.trail_extreme {
                    (x.trail_extreme, x.trail_stop) = (bar.l, bar.l + off);
                }
            }

            // Conservative order: stop checked before limit on same bar.
            let stopped = valid_price(stop) && if long { bar.l <= stop } else { bar.h >= stop };
            let target = valid_price(limit) && if long { bar.h >= limit } else { bar.l <= limit };
            let (fill, comment) = if stopped {
                let at = if long { bar.o.min(stop) } else { bar.o.max(stop) };
                (self.slip_price(at, !long, tick), &x.comment_loss)
            } else if let Some(at) = trail {
                (self.slip_price(at, !long, tick), &x.comment_trail)
            } else if target {
                (if long { bar.o.max(limit) } else { bar.o.min(limit) }, &x.comment_profit)
            } else {
                kept.push(x);
                continue;
            };
            let reason = [comment, &x.comment, &x.id].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
            let close_qty = part_of(matched, x.qty, x.qty_pct);
            if self.close_lots(&x.from_entry, close_qty, fill, i, bar.t, &reason) && !x.from_entry.is_empty() {
                closed_entries.push(x.from_entry.clone());
            }
        }
        self.pos.exits = kept;
        if self.pos.side == 0 {
            self.prune_exits_for_flat("", None);
        } else {
            for id in closed_entries {
                self.prune_exits_for_entry(&id);
            }
        }
    }

    /// Books bar i after the script ran on it.
    pub(crate) fn after_bar(&mut self, i: usize, bar: Bar, tick: f64) {
        if self.cfg.process_on_close {
            self.work_orders(|st, o| {
                match o.kind {
                    Order::Close => st.exec_close(&o.id, &o.comment, o.qty, o.qty_pct, i, bar.t, bar.c, tick),
                    Order::CloseAll => st.exec_close("", &o.comment, f64::NAN, f64::NAN, i, bar.t, bar.c, tick),
                    Order::Entry if !valid_price(o.limit) && !valid_price(o.stop) => {
                        st.fill_entry(o, bar.c, i, bar.t, tick);
                    }
                    Order::Entry => return true,
                }
                false
            });
        }
        let eq = self.equity(bar.c);
        if i > 0 {
            let prev = self.equity_curve[i - 1];
            if prev > 0.0 && !eq.is_nan() {
                let r = (eq - prev) / prev;
                self.pos.return_sum += r;
                self.pos.return_squares += r * r;
                self.pos.return_count += 1;
            }
        }
        self.equity_curve[i] = eq;
        self.pos_size_hist[i] = self.position_size();
        let p = &mut self.pos;
        if eq > p.peak_equity {
            p.peak_equity = eq;
        }
        let dd = p.peak_equity - eq;
        if dd > p.max_dd {
            p.max_dd = dd;
        }
        if p.peak_equity > 0.0 {
            let pct = (p.peak_equity - eq) / p.peak_equity * 100.0;
            if pct > p.max_dd_pct {
                p.max_dd_pct = pct;
            }
        }
    }

    /// The result of a run from bar from, reusing prev's storage.
    pub(crate) fn finalize(
        &mut self,
        bars: &[Bar],
        env: &Env,
        prev: Option<StrategyResult>,
        from: usize,
    ) -> StrategyResult {
        let equity = self.equity(bars.last().map_or(0.0, |b| b.c));
        let capital = self.cfg.initial_capital;
        let net = equity - capital;
        let p = &self.pos;
        let total = self.trades.len();
        let per = |sum: f64, n: i64| if n > 0 { sum / n as f64 } else { 0.0 };
        let profit_factor = if p.gross_profit <= 0.0 {
            0.0
        } else if p.gross_loss <= 0.0 {
            f64::INFINITY
        } else {
            p.gross_profit / p.gross_loss
        };
        // A kept result's equity history is this one's up to from.
        let curve = &self.equity_curve;
        let equity_curve = match prev {
            Some(prev)
                if from > 0
                    && prev.equity_curve.len() > from
                    && prev.equity_curve.len() <= curve.len()
                    && prev.equity_curve[from].to_bits() == curve[from].to_bits() =>
            {
                let mut c = prev.equity_curve;
                c.extend_from_slice(&curve[c.len()..]);
                c
            }
            _ => curve.clone(),
        };
        StrategyResult {
            initial_capital: capital,
            equity,
            cash: p.cash,
            net_profit: net,
            net_profit_pct: if capital > 0.0 { net / capital * 100.0 } else { 0.0 },
            gross_profit: p.gross_profit,
            gross_loss: p.gross_loss,
            total_trades: total as i64,
            winning_trades: p.winning_trades,
            losing_trades: p.losing_trades,
            win_rate: if total > 0 { p.winning_trades as f64 / total as f64 * 100.0 } else { 0.0 },
            profit_factor,
            max_drawdown: p.max_dd,
            max_drawdown_pct: p.max_dd_pct,
            sharpe_ratio: sharpe(p.return_count, p.return_sum, p.return_squares, env.interval_ms),
            avg_trade: per(p.sum_pnl, total as i64),
            avg_win: per(p.gross_profit, p.winning_trades),
            avg_loss: per(-p.gross_loss, p.losing_trades),
            pos_side: p.side,
            pos_size: self.position_size(),
            pos_avg_price: p.avg_price,
            pos_entry_bar: p.entry_bar,
            pos_entry_time: p.entry_time,
            pos_entry_id: p.entry_id.to_string(),
            trades: self.trades.clone(),
            signals: self.signals.clone(),
            equity_curve,
        }
    }
}

/// The annualized Sharpe ratio from per-bar equity returns.
fn sharpe(count: usize, sum: f64, sum_sq: f64, interval_ms: i64) -> f64 {
    if count < 2 {
        return 0.0;
    }
    let mean = sum / count as f64;
    let variance = (sum_sq - count as f64 * mean * mean) / (count - 1) as f64;
    if variance <= 1e-24 {
        return 0.0;
    }
    let mut bars_per_year = 252.0;
    if interval_ms > 0 {
        bars_per_year = 365.0 * 24.0 * 3600.0 * 1000.0 / interval_ms as f64;
    }
    mean / variance.sqrt() * f64::sqrt(bars_per_year)
}

// --- Pine compiler bindings for strategy() and strategy.* ---

const DECL_PARAMS: [&str; 30] = [
    "title", "shorttitle", "overlay", "format", "precision", "scale", "pyramiding",
    "calc_on_order_fills", "calc_on_every_tick", "max_bars_back", "backtest_fill_limits_assumption",
    "default_qty_type", "default_qty_value", "initial_capital", "currency", "slippage",
    "commission_type", "commission_value", "process_orders_on_close", "close_entries_rule",
    "margin_long", "margin_short", "explicit_plot_zorder", "max_lines_count", "max_labels_count",
    "max_boxes_count", "max_polylines_count", "risk_free_rate", "use_bar_magnifier",
    "fill_orders_on_standard_ohlc",
];

fn compile_strategy(c: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    if c.s.declared {
        return Err(err_at(&x.t, t("strategy 只能写一次")));
    }
    let get = |name: &str| {
        DECL_PARAMS.iter().position(|p| *p == name).and_then(|i| a.get(i)).cloned().unwrap_or_else(crate::compile::missing)
    };
    let (title, ok) = konst_str(&get("title"), "");
    if !ok || title.is_empty() {
        return Err(err_at(&x.t, t("strategy 的第一个参数要是策略名字，如 strategy(\"我的策略\")")));
    }
    let (short, _) = konst_str(&get("shorttitle"), "");
    let overlay_arg = get("overlay");
    let (overlay, ok) = konst_num(&overlay_arg, 0.0);
    if !ok {
        return Err(err_at(&overlay_arg.tok, t("overlay 要写 true 或 false")));
    }
    let s = &mut c.s;
    let (format, ok) = konst_str(&get("format"), "inherit");
    if ok {
        s.format = if format == "mintick" { "price".into() } else { format };
    }
    let (p, ok) = konst_num(&get("precision"), -1.0);
    if ok && p >= 0.0 {
        s.precision = (p as i64).min(10);
    }
    for (name, dst, most) in [
        ("max_labels_count", &mut s.max_labels, MAX_OBJECTS),
        ("max_lines_count", &mut s.max_lines, MAX_OBJECTS),
        ("max_boxes_count", &mut s.max_boxes, MAX_OBJECTS),
        ("max_polylines_count", &mut s.max_polylines, MAX_POLYLINES),
    ] {
        let (n, ok) = konst_num(&get(name), DEFAULT_OBJECTS as f64);
        if ok && !n.is_nan() {
            *dst = (n as i64).clamp(1, most as i64) as usize;
        }
    }

    let mut cfg = StrategyConfig {
        initial_capital: 10000.0,
        default_qty_type: "percent_of_equity".into(),
        default_qty_value: 100.0,
        commission_type: "percent".into(),
        ..StrategyConfig::default()
    };
    // A number given as a constant; None for one worked out by the bar.
    let number = |name: &str, def: f64| {
        let (v, ok) = konst_num(&get(name), def);
        ok.then_some(v)
    };
    if let Some(v) = number("initial_capital", 10000.0).filter(|&v| v > 0.0) {
        cfg.initial_capital = v;
    }
    let (kind, ok) = konst_str(&get("default_qty_type"), "percent_of_equity");
    if ok && !kind.is_empty() {
        cfg.default_qty_type = kind;
    }
    let default_qty = match cfg.default_qty_type.as_str() {
        "fixed" => 1.0,
        "cash" => 1000.0,
        _ => 100.0,
    };
    cfg.default_qty_value = number("default_qty_value", default_qty).filter(|&v| v > 0.0).unwrap_or(default_qty);
    let (kind, ok) = konst_str(&get("commission_type"), "percent");
    if ok && !kind.is_empty() {
        cfg.commission_type = kind;
    }
    if let Some(v) = number("commission_value", 0.0).filter(|&v| v >= 0.0) {
        cfg.commission_value = v;
    }
    if let Some(v) = number("slippage", 0.0).filter(|&v| v >= 0.0) {
        cfg.slippage = v.round() as i64;
    }
    if let Some(v) = number("pyramiding", 0.0).filter(|&v| v >= 0.0) {
        cfg.pyramiding = v.round() as i64;
    }
    if let Some(v) = number("process_orders_on_close", 0.0) {
        cfg.process_on_close = truth(v);
    }

    (s.title, s.short, s.overlay) = (title, short, truth(overlay));
    (s.is_strategy, s.strategy, s.declared) = (true, cfg, true);
    Ok(nothing())
}

fn opt_str(a: &Cx, func: &str, name: &str) -> CResult<StrFn> {
    if !given(a) || is_na_x(a) {
        return Ok(str_x("").text());
    }
    if a.k != VKind::Str {
        return Err(err_at(&a.tok, tf!("%s 的参数 %s 要是文字", func, name)));
    }
    Ok(a.text())
}

fn opt_num(a: &Cx, func: &str, name: &str) -> CResult<NumFn> {
    if !given(a) {
        return Ok(konst_x(f64::NAN).num());
    }
    if a.k != VKind::Float {
        return Err(err_at(&a.tok, tf!("%s 的参数 %s 要是数值", func, name)));
    }
    Ok(a.num())
}

/// The when argument, true when not given.
fn opt_when(a: &Cx, func: &str) -> CResult<NumFn> {
    if !given(a) {
        return Ok(konst_x(1.0).num());
    }
    opt_num(a, func, "when")
}

fn need_id(a: &Cx, x: &CallX) -> CResult<StrFn> {
    if !given(a) || a.k != VKind::Str {
        return Err(err_at(&x.t, tf!("%s 少了参数 %s", &*x.func, "id")));
    }
    Ok(a.text())
}

/// A strategy.* order: act on the backtest, where there is one and when holds.
fn order(when: NumFn, act: impl Fn(&mut Machine, &mut StrategyState) + Send + Sync + 'static) -> Cx {
    void_x(move |m| {
        if m.strat.is_none() || !truth(when(m)) {
            return;
        }
        let Some(mut st) = m.strat.take() else { return };
        act(m, &mut st);
        m.strat = Some(st);
    })
}

fn compile_entry(_: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    let id = need_id(&a[0], x)?;
    if !given(&a[1]) || a[1].k != VKind::Float {
        return Err(err_at(&x.t, tf!("%s 少了参数 %s", &*x.func, "direction")));
    }
    let qty = opt_num(&a[2], &x.func, "qty")?;
    let limit = opt_num(&a[3], &x.func, "limit")?;
    let stop = opt_num(&a[4], &x.func, "stop")?;
    let comment = opt_str(&a[7], &x.func, "comment")?;
    let when = opt_when(&a[10], &x.func)?;
    let direction = a[1].num();
    Ok(order(when, move |m, st| {
        let d = direction(m);
        let side = if d > 0.0 {
            1
        } else if d < 0.0 {
            -1
        } else {
            0
        };
        let id = id(m);
        let (qty, limit, stop) = (qty(m), limit(m), stop(m));
        let comment = comment(m);
        st.queue_entry(id, side, qty, limit, stop, comment, m.i);
    }))
}

fn compile_close(_: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    let id = need_id(&a[0], x)?;
    let comment = opt_str(&a[1], &x.func, "comment")?;
    let qty = opt_num(&a[2], &x.func, "qty")?;
    let qty_pct = opt_num(&a[3], &x.func, "qty_percent")?;
    let immediately = opt_num(&a[5], &x.func, "immediately")?;
    let when = opt_when(&a[7], &x.func)?;
    Ok(order(when, move |m, st| {
        let (id, comment) = (id(m), comment(m));
        let (qty, qty_pct) = (qty(m), qty_pct(m));
        if truth(immediately(m)) {
            let (bar, tick) = (m.bars[m.i], m.tick());
            st.exec_close(&id, &comment, qty, qty_pct, m.i, bar.t, bar.c, tick);
        } else {
            st.queue(Order::Close, id, comment, qty, qty_pct, m.i);
        }
    }))
}

fn compile_close_all(_: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    let comment = opt_str(&a[0], &x.func, "comment")?;
    let immediately = opt_num(&a[2], &x.func, "immediately")?;
    let when = opt_when(&a[4], &x.func)?;
    Ok(order(when, move |m, st| {
        let comment = comment(m);
        if truth(immediately(m)) {
            let (bar, tick) = (m.bars[m.i], m.tick());
            st.exec_close("", &comment, f64::NAN, f64::NAN, m.i, bar.t, bar.c, tick);
        } else {
            st.queue(Order::CloseAll, Text::default(), comment, 0.0, 0.0, m.i);
        }
    }))
}

fn compile_exit(_: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    let f = &x.func;
    let id = need_id(&a[0], x)?;
    let from_entry = opt_str(&a[1], f, "from_entry")?;
    let qty = opt_num(&a[2], f, "qty")?;
    let qty_pct = opt_num(&a[3], f, "qty_percent")?;
    let profit = opt_num(&a[4], f, "profit")?;
    let limit = opt_num(&a[5], f, "limit")?;
    let loss = opt_num(&a[6], f, "loss")?;
    let stop = opt_num(&a[7], f, "stop")?;
    let trail_price = opt_num(&a[8], f, "trail_price")?;
    let trail_points = opt_num(&a[9], f, "trail_points")?;
    let trail_offset = opt_num(&a[10], f, "trail_offset")?;
    let comment = opt_str(&a[12], f, "comment")?;
    let comment_profit = opt_str(&a[13], f, "comment_profit")?;
    let comment_loss = opt_str(&a[14], f, "comment_loss")?;
    let comment_trail = opt_str(&a[15], f, "comment_trailing")?;
    let when = opt_when(&a[21], f)?;
    Ok(order(when, move |m, st| {
        let exit = ExitOrder {
            id: id(m),
            from_entry: from_entry(m),
            qty: qty(m),
            qty_pct: qty_pct(m),
            profit: profit(m),
            limit: limit(m),
            loss: loss(m),
            stop: stop(m),
            trail_price: trail_price(m),
            trail_points: trail_points(m),
            trail_offset: trail_offset(m),
            comment: comment(m),
            comment_profit: comment_profit(m),
            comment_loss: comment_loss(m),
            comment_trail: comment_trail(m),
            placed_bar: m.i,
            ..ExitOrder::default()
        };
        st.register_exit(exit);
    }))
}

fn compile_cancel(_: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    let id = need_id(&a[0], x)?;
    let when = opt_when(&a[1], &x.func)?;
    Ok(order(when, move |m, st| st.cancel(&id(m))))
}

fn compile_cancel_all(_: &mut Compiler, a: &[Cx], x: &CallX) -> CResult {
    let when = opt_when(&a[0], &x.func)?;
    Ok(order(when, |_, st| st.cancel_all()))
}

/// A read-only number of the backtest, 0 where there is none.
fn state_var(r: &mut Registry, name: &str, f: fn(&StrategyState, &Machine) -> f64) {
    r.var(name, move |_| num_x(move |m| m.strat.as_ref().map_or(0.0, |st| f(st, m))));
}

/// One with its values of the bars before, too.
fn series_var(r: &mut Registry, name: &str, now: fn(&StrategyState, &Machine) -> f64, past: fn(&StrategyState) -> &[f64]) {
    r.var(name, move |_| {
        let mut v = num_x(move |m| m.strat.as_ref().map_or(0.0, |st| now(st, m)));
        v.hist = Some(std::sync::Arc::new(move |m: &mut Machine, k: i64| {
            let Some(st) = &m.strat else { return 0.0 };
            if k == 0 {
                return now(st, m);
            }
            if k > m.i as i64 {
                return f64::NAN;
            }
            past(st)[(m.i as i64 - k) as usize]
        }));
        v
    });
}

/// strategy(), strategy.*, their constants and variables.
pub(crate) fn register(r: &mut Registry) {
    r.func("strategy", Bfn::new(&DECL_PARAMS, compile_strategy).global());
    r.func(
        "strategy.entry",
        Bfn::new(
            &["id", "direction", "qty", "limit", "stop", "oca_name", "oca_type", "comment", "alert_message", "disable_alert", "when"],
            compile_entry,
        ),
    );
    r.func(
        "strategy.close",
        Bfn::new(
            &["id", "comment", "qty", "qty_percent", "alert_message", "immediately", "disable_alert", "when"],
            compile_close,
        ),
    );
    r.func(
        "strategy.close_all",
        Bfn::new(&["comment", "alert_message", "immediately", "disable_alert", "when"], compile_close_all),
    );
    r.func(
        "strategy.exit",
        Bfn::new(
            &[
                "id", "from_entry", "qty", "qty_percent", "profit", "limit", "loss", "stop",
                "trail_price", "trail_points", "trail_offset", "oca_name",
                "comment", "comment_profit", "comment_loss", "comment_trailing",
                "alert_message", "alert_profit", "alert_loss", "alert_trailing", "disable_alert", "when",
            ],
            compile_exit,
        ),
    );
    r.func("strategy.cancel", Bfn::new(&["id", "when"], compile_cancel));
    r.func("strategy.cancel_all", Bfn::new(&["when"], compile_cancel_all));

    r.var("strategy.long", |_| konst_x(1.0));
    r.var("strategy.short", |_| konst_x(-1.0));
    for (name, value) in [
        ("strategy.fixed", "fixed"),
        ("strategy.percent_of_equity", "percent_of_equity"),
        ("strategy.cash", "cash"),
        ("strategy.commission.percent", "percent"),
        ("strategy.commission.cash_per_order", "cash_per_order"),
        ("strategy.commission.cash_per_contract", "cash_per_contract"),
        ("strategy.oca.cancel", "cancel"),
        ("strategy.oca.reduce", "reduce"),
        ("strategy.oca.none", "none"),
        ("strategy.direction.all", "all"),
        ("strategy.direction.long", "long"),
        ("strategy.direction.short", "short"),
    ] {
        r.var(name, move |_| str_x(value));
    }

    series_var(r, "strategy.position_size", |st, _| st.position_size(), |st| &st.pos_size_hist);
    series_var(r, "strategy.equity", |st, m| st.equity(m.bars[m.i].c), |st| &st.equity_curve);
    r.var("strategy.position_avg_price", |_| {
        num_x(|m| match &m.strat {
            Some(st) if st.pos.side != 0 => st.pos.avg_price,
            _ => f64::NAN,
        })
    });
    state_var(r, "strategy.netprofit", |st, _| st.pos.cash - st.cfg.initial_capital);
    state_var(r, "strategy.openprofit", |st, m| st.open_profit(m.bars[m.i].c));
    state_var(r, "strategy.grossprofit", |st, _| st.pos.gross_profit);
    state_var(r, "strategy.grossloss", |st, _| st.pos.gross_loss);
    state_var(r, "strategy.closedtrades", |st, _| st.trades.len() as f64);
    state_var(r, "strategy.wintrades", |st, _| st.pos.winning_trades as f64);
    state_var(r, "strategy.losstrades", |st, _| st.pos.losing_trades as f64);
    state_var(r, "strategy.initial_capital", |st, _| st.cfg.initial_capital);
}

#[cfg(test)]
#[path = "tests/strategy.rs"]
mod tests;
