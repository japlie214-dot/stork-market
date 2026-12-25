//! paper.go: an account of play money and its trades. Owner: replay and
//! paper.
//!
//! Orders and positions of play money only: nothing here reaches a venue.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use rb_market::Bar;

pub const PAPER_DEFAULT_CAPITAL: f64 = 10000.0;
/// 0.04% of what changes hands, each side.
pub const PAPER_FEE_RATE: f64 = 0.0004;
pub const PAPER_MAINTENANCE: f64 = 0.005;
pub const PAPER_LEVERAGES: [f64; 8] = [1.0, 2.0, 3.0, 5.0, 10.0, 20.0, 50.0, 100.0];
pub const PAPER_SIZES: [f64; 4] = [0.1, 0.25, 0.5, 1.0];

/// Why a position closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaperExit(pub i8);
pub const EXIT_MANUAL: PaperExit = PaperExit(0);
/// Its stop-loss.
pub const EXIT_STOP: PaperExit = PaperExit(1);
/// Its take-profit.
pub const EXIT_TARGET: PaperExit = PaperExit(2);
pub const EXIT_LIQUIDATED: PaperExit = PaperExit(3);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OrderKind(pub i8);
pub const ORDER_LIMIT: OrderKind = OrderKind(0);
pub const ORDER_STOP: OrderKind = OrderKind(1);

fn zi(v: &i64) -> bool {
    *v == 0
}
fn zf(v: &f64) -> bool {
    *v == 0.0
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaperPosition {
    #[serde(rename = "ID", skip_serializing_if = "zi")]
    pub id: i64,
    /// The live account's market, "" the replay's.
    #[serde(rename = "Symbol", skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    #[serde(rename = "Side", skip_serializing_if = "zi")]
    pub side: i64,
    #[serde(rename = "Qty", skip_serializing_if = "zf")]
    pub qty: f64,
    #[serde(rename = "Entry", skip_serializing_if = "zf")]
    pub entry: f64,
    #[serde(rename = "Fee", skip_serializing_if = "zf")]
    pub fee: f64,
    /// Opened, Unix ms.
    #[serde(rename = "Time", skip_serializing_if = "zi")]
    pub time: i64,
    #[serde(rename = "SL", skip_serializing_if = "zf")]
    pub sl: f64,
    #[serde(rename = "TP", skip_serializing_if = "zf")]
    pub tp: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaperOrder {
    #[serde(rename = "ID")]
    pub id: i64,
    #[serde(rename = "Symbol", skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    #[serde(rename = "Kind")]
    pub kind: OrderKind,
    #[serde(rename = "Side")]
    pub side: i64,
    #[serde(rename = "Qty")]
    pub qty: f64,
    #[serde(rename = "Price")]
    pub price: f64,
    /// Unix ms.
    #[serde(rename = "Placed")]
    pub placed: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaperTrade {
    #[serde(rename = "ID")]
    pub id: i64,
    /// The live account's market; the replay's is the chart's.
    #[serde(rename = "Symbol", skip_serializing_if = "String::is_empty")]
    pub symbol: String,
    #[serde(rename = "Side")]
    pub side: i64,
    #[serde(rename = "Qty")]
    pub qty: f64,
    #[serde(rename = "Entry")]
    pub entry: f64,
    #[serde(rename = "Exit")]
    pub exit: f64,
    /// Both sides'.
    #[serde(rename = "Fee")]
    pub fee: f64,
    /// Net of the fees.
    #[serde(rename = "PnL")]
    pub pnl: f64,
    /// The price's move, in the position's favor.
    #[serde(rename = "ReturnPct")]
    pub return_pct: f64,
    #[serde(rename = "EntryTime")]
    pub entry_time: i64,
    #[serde(rename = "ExitTime")]
    pub exit_time: i64,
    #[serde(rename = "Why", skip_serializing_if = "is_manual")]
    pub why: PaperExit,
}

fn is_manual(e: &PaperExit) -> bool {
    *e == EXIT_MANUAL
}

/// An account of play money. `cash` is its balance: the initial money, less
/// every fee paid, with every closed trade's gain or loss; its equity at a
/// price adds the open positions'.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaperAccount {
    #[serde(rename = "Initial")]
    pub initial: f64,
    #[serde(rename = "Leverage")]
    pub leverage: f64,
    #[serde(rename = "Cash")]
    pub cash: f64,
    #[serde(rename = "Positions", skip_serializing_if = "Vec::is_empty")]
    pub positions: Vec<PaperPosition>,
    /// The one position of a file written before there were many; `fix` moves
    /// it into `positions`.
    #[serde(rename = "Pos", skip_serializing_if = "is_default_position")]
    pub legacy_pos: PaperPosition,
    #[serde(rename = "Orders", skip_serializing_if = "Vec::is_empty")]
    pub orders: Vec<PaperOrder>,
    #[serde(rename = "Trades", skip_serializing_if = "Vec::is_empty")]
    pub trades: Vec<PaperTrade>,
    #[serde(rename = "PeakEquity")]
    pub peak_equity: f64,
    #[serde(rename = "MaxDDPct", skip_serializing_if = "zf")]
    pub max_dd_pct: f64,
    #[serde(rename = "Curve")]
    pub curve: Vec<f64>,
    /// The last prices heard, by market, "" the replay's.
    #[serde(rename = "Marks", skip_serializing_if = "BTreeMap::is_empty")]
    pub marks: BTreeMap<String, f64>,
    /// The last order's or position's ID.
    #[serde(rename = "Seq", skip_serializing_if = "zi")]
    pub seq: i64,
    /// The one market of a file from before the account traded many, and its
    /// last price; `fix` gives them to its positions, orders and marks.
    #[serde(rename = "Symbol", skip_serializing_if = "String::is_empty")]
    pub legacy_symbol: String,
    #[serde(rename = "Last", skip_serializing_if = "zf")]
    pub legacy_last: f64,
    #[serde(skip)]
    pub report_open: bool,
}

fn is_default_position(p: &PaperPosition) -> bool {
    *p == PaperPosition::default()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaperStats {
    pub initial: f64,
    pub equity: f64,
    pub cash: f64,
    pub realized_pnl: f64,
    pub unrealized: f64,
    pub net_pnl: f64,
    pub net_pct: f64,
    pub total_trades: usize,
    pub wins: usize,
    pub losses: usize,
    pub win_rate: f64,
    pub profit_factor: f64,
    pub max_drawdown: f64,
    pub equity_curve: Vec<f64>,
}

pub fn valid_price(p: f64) -> bool {
    p > 0.0 && !p.is_infinite()
}

pub fn new_paper_account(initial: f64, leverage: f64) -> PaperAccount {
    let initial = if initial > 0.0 { initial } else { PAPER_DEFAULT_CAPITAL };
    let leverage = if PAPER_LEVERAGES.contains(&leverage) { leverage } else { 1.0 };
    PaperAccount { initial, leverage, cash: initial, peak_equity: initial, curve: vec![initial], ..Default::default() }
}

impl PaperAccount {
    /// Makes an account read from a file one to trade with.
    pub fn fix(&mut self) {
        if !(self.initial > 0.0) || !PAPER_LEVERAGES.contains(&self.leverage) || self.curve.is_empty() {
            *self = new_paper_account(self.initial, self.leverage);
            return;
        }
        if self.legacy_pos.side != 0 {
            self.seq += 1;
            let mut p = self.legacy_pos.clone();
            p.id = self.seq;
            self.positions.push(p);
        }
        self.legacy_pos = PaperPosition::default();
        if !self.legacy_symbol.is_empty() {
            let sym = self.legacy_symbol.clone();
            for p in &mut self.positions {
                if p.symbol.is_empty() {
                    p.symbol = sym.clone();
                }
            }
            for o in &mut self.orders {
                if o.symbol.is_empty() {
                    o.symbol = sym.clone();
                }
            }
            if valid_price(self.legacy_last) {
                self.marks = BTreeMap::from([(sym, self.legacy_last)]);
            }
        }
        (self.legacy_symbol, self.legacy_last) = (String::new(), 0.0);
    }

    /// The markets the live account has a position or an order in.
    pub fn markets(&self) -> Vec<String> {
        let mut out: Vec<String> = self.positions.iter().map(|p| p.symbol.clone()).chain(self.orders.iter().map(|o| o.symbol.clone())).collect();
        out.sort();
        out.dedup();
        out.retain(|s| !s.is_empty());
        out
    }
}

impl PaperPosition {
    /// What it gains at price, its fees aside.
    pub fn gain(&self, price: f64) -> f64 {
        self.side as f64 * self.qty * (price - self.entry)
    }

    /// The price's move at price, percent, in the position's favor.
    pub fn move_pct(&self, price: f64) -> f64 {
        if !(self.entry > 0.0) {
            return 0.0;
        }
        self.side as f64 * (price - self.entry) / self.entry * 100.0
    }
}

/// Whether `at` may be a stop-loss (`loss`) or take-profit of a position of
/// `side` with the price at `now`: a stop on the side it loses on, a target on
/// the side it gains on, so that neither fills the moment it is set.
pub fn stop_fits(side: i64, loss: bool, at: f64, now: f64) -> bool {
    let sign = if loss { -1.0 } else { 1.0 };
    valid_price(at) && (at - now) * side as f64 * sign > 0.0
}

impl PaperAccount {
    /// Starts the account over with its money and leverage, its report left as
    /// it is.
    pub fn reset(&mut self) {
        let open = self.report_open;
        *self = new_paper_account(self.initial, self.leverage);
        self.report_open = open;
    }

    /// Whether the account has a position or an order.
    pub fn busy(&self) -> bool {
        !self.positions.is_empty() || !self.orders.is_empty()
    }

    pub fn position(&self, id: i64) -> Option<&PaperPosition> {
        self.positions.iter().find(|p| p.id == id)
    }

    /// Whether the account has a position or an order in `sym`.
    pub fn holds(&self, sym: &str) -> bool {
        self.markets().iter().any(|s| s == sym)
    }

    /// The positions open in `sym`.
    pub fn in_market(&self, sym: &str) -> Vec<PaperPosition> {
        self.positions.iter().filter(|p| p.symbol == sym).cloned().collect()
    }

    /// The side every position open in `sym` is on, 0 with none or both.
    pub fn side(&self, sym: &str) -> i64 {
        let mut side = 0;
        for p in self.positions.iter().filter(|p| p.symbol == sym) {
            if side != 0 && p.side != side {
                return 0;
            }
            side = p.side;
        }
        side
    }

    pub fn qty_on(&self, sym: &str, side: i64) -> f64 {
        self.positions.iter().filter(|p| p.symbol == sym && p.side == side).map(|p| p.qty).sum()
    }

    /// The price `p` is worth with `sym` at `price`: `price` for a position in
    /// `sym`, the last heard in its market for another, its entry while none
    /// has been heard there.
    pub fn mark_of(&self, p: &PaperPosition, sym: &str, price: f64) -> f64 {
        if p.symbol == sym && valid_price(price) {
            return price;
        }
        match self.marks.get(&p.symbol) {
            Some(&m) if valid_price(m) => m,
            _ => p.entry,
        }
    }

    /// The open positions' gain with `sym` at `price`, their fees aside.
    pub fn unrealized(&self, sym: &str, price: f64) -> f64 {
        self.positions.iter().map(|p| p.gain(self.mark_of(p, sym, price))).sum()
    }

    pub fn equity(&self, sym: &str, price: f64) -> f64 {
        self.cash + self.unrealized(sym, price)
    }

    /// How much more, in money's worth, the account can open with its leverage.
    pub fn buying_power(&self, sym: &str, price: f64) -> f64 {
        let held: f64 = self.positions.iter().map(|p| p.qty * self.mark_of(p, sym, price)).sum();
        rb_lang::go::max(self.equity(sym, price) * self.leverage - held, 0.0)
    }

    /// The price of `sym` at which the account's equity falls to the
    /// maintenance margin of what it holds, and whether `sym`'s price gets
    /// there falling; 0 with nothing open in `sym`, or never. The equity is
    /// linear in the price, and so is the margin: they meet at one price.
    pub fn liquidation(&self, sym: &str) -> (f64, bool) {
        let (mut net, mut gross, mut basis) = (0.0, 0.0, 0.0);
        let (mut cash, mut worth) = (self.cash, 0.0);
        for p in &self.positions {
            if p.symbol != sym {
                let m = self.mark_of(p, sym, 0.0);
                cash += p.gain(m);
                worth += p.qty * m;
                continue;
            }
            let s = p.side as f64;
            net += s * p.qty;
            gross += p.qty;
            basis += s * p.qty * p.entry;
        }
        let slope = net - PAPER_MAINTENANCE * gross;
        if gross <= 0.0 || slope == 0.0 {
            return (0.0, false);
        }
        let at = (basis - cash + PAPER_MAINTENANCE * worth) / slope;
        if at <= 0.0 {
            return (0.0, false);
        }
        (at, slope > 0.0)
    }

    fn add(&mut self, sym: &str, side: i64, qty: f64, price: f64, t: i64) {
        let fee = qty * price * PAPER_FEE_RATE;
        self.cash -= fee;
        self.seq += 1;
        self.positions.push(PaperPosition { id: self.seq, symbol: sym.into(), side, qty, entry: price, fee, time: t, ..Default::default() });
    }

    /// Opens a position of its own for `size` of the buying power (买入 and
    /// 卖出); false when there is no buying power left.
    pub fn open(&mut self, sym: &str, side: i64, size: f64, price: f64, t: i64) -> bool {
        let qty = self.size_at(sym, size, price);
        self.fill(sym, side, qty, price, t)
    }

    /// Closes position `id` at `price` and records the trade.
    pub fn close(&mut self, id: i64, price: f64, t: i64, why: PaperExit) -> bool {
        let Some(p) = self.position(id).cloned() else { return false };
        if !valid_price(price) {
            return false;
        }
        let gross = p.gain(price);
        let fee = p.qty * price * PAPER_FEE_RATE;
        self.cash += gross - fee;
        self.trades.push(PaperTrade {
            id: self.trades.len() as i64 + 1,
            symbol: p.symbol.clone(),
            side: p.side,
            qty: p.qty,
            entry: p.entry,
            exit: price,
            fee: p.fee + fee,
            pnl: gross - p.fee - fee,
            return_pct: p.move_pct(price),
            entry_time: p.time,
            exit_time: t,
            why,
        });
        self.positions.retain(|q| q.id != id);
        self.curve.push(self.cash);
        self.mark(&p.symbol, price);
        true
    }

    /// Closes the positions in `sym` on `side`, every one there for side 0.
    pub fn close_all(&mut self, sym: &str, side: i64, price: f64, t: i64, why: PaperExit) -> bool {
        let mut closed = false;
        for p in self.in_market(sym) {
            if side == 0 || p.side == side {
                closed = self.close(p.id, price, t, why) || closed;
            }
        }
        closed
    }

    /// An order filling: no more than the buying power takes.
    pub fn fill(&mut self, sym: &str, side: i64, qty: f64, price: f64, t: i64) -> bool {
        if side != 1 && side != -1 || !valid_price(price) {
            return false;
        }
        let qty = rb_lang::go::min(qty, self.buying_power(sym, price) / (price * (1.0 + PAPER_FEE_RATE)));
        if qty * price < 1e-6 {
            return false;
        }
        self.add(sym, side, qty, price, t);
        self.mark(sym, price);
        true
    }

    /// The quantity `size`, a part of the buying power, buys at `price`.
    pub fn size_at(&self, sym: &str, size: f64, price: f64) -> f64 {
        if !valid_price(price) {
            return 0.0;
        }
        size * self.buying_power(sym, price) / (price * (1.0 + PAPER_FEE_RATE))
    }

    /// Closes what is open in `sym`, all on one side, and opens the other way.
    pub fn reverse(&mut self, sym: &str, price: f64, t: i64) -> bool {
        let side = self.side(sym);
        let qty = self.qty_on(sym, side);
        if side == 0 || !self.close_all(sym, side, price, t, EXIT_MANUAL) {
            return false;
        }
        self.fill(sym, -side, qty, price, t);
        true
    }

    /// Has an order wait for `price`, sized at `mark` now.
    #[allow(clippy::too_many_arguments)]
    pub fn place(&mut self, sym: &str, kind: OrderKind, side: i64, size: f64, price: f64, mark: f64, t: i64) -> bool {
        self.mark(sym, mark);
        let qty = self.size_at(sym, size, mark);
        if side != 1 && side != -1 || !valid_price(price) || qty <= 0.0 {
            return false;
        }
        self.seq += 1;
        self.orders.push(PaperOrder { id: self.seq, symbol: sym.into(), kind, side, qty, price, placed: t });
        true
    }

    pub fn cancel(&mut self, id: i64) {
        self.orders.retain(|o| o.id != id);
    }

    /// Sets position `id`'s stop-loss (`loss`) or take-profit, 0 clearing it;
    /// false where it does not fit.
    pub fn set_stop(&mut self, id: i64, loss: bool, at: f64, now: f64) -> bool {
        let Some(p) = self.positions.iter_mut().find(|p| p.id == id) else { return false };
        if at != 0.0 && !stop_fits(p.side, loss, at, now) {
            return false;
        }
        if loss {
            p.sl = at;
        } else {
            p.tp = at;
        }
        true
    }

    /// `price` heard in `sym`: keeps it, the peak equity and the deepest
    /// drawdown from it.
    pub fn mark(&mut self, sym: &str, price: f64) {
        if !valid_price(price) {
            return;
        }
        self.marks.insert(sym.into(), price);
        let eq = self.equity(sym, price);
        self.peak_equity = rb_lang::go::max(self.peak_equity, eq);
        if self.peak_equity > 0.0 {
            self.max_dd_pct = rb_lang::go::max(self.max_dd_pct, (self.peak_equity - eq) / self.peak_equity * 100.0);
        }
    }

    /// `sym`'s market moving through `b`: stop-losses, the liquidation,
    /// take-profits, then the orders waiting, each at its price or, where `b`
    /// opened past it, at its open. Within a bar the worse comes first.
    pub fn on_bar(&mut self, sym: &str, b: &Bar) -> bool {
        if !valid_price(b.c) {
            return false;
        }
        let mut filled = false;
        // The price reaching p falling (down) or rising, or opening past it.
        let reach = |falling: bool, p: f64| -> Option<f64> {
            if falling { (b.l <= p).then(|| rb_lang::go::min(b.o, p)) } else { (b.h >= p).then(|| rb_lang::go::max(b.o, p)) }
        };
        let (liq, falling) = self.liquidation(sym);
        for p in self.in_market(sym) {
            // A stop past the liquidation price is never reached.
            let past = liq > 0.0 && falling == (p.side > 0) && (p.sl - liq) * (p.side as f64) < 0.0;
            if p.sl > 0.0
                && !past
                && let Some(at) = reach(p.side > 0, p.sl)
            {
                filled = self.close(p.id, at, b.t, EXIT_STOP) || filled;
            }
        }
        let (liq, falling) = self.liquidation(sym);
        if liq > 0.0
            && let Some(at) = reach(falling, liq)
        {
            for p in self.positions.clone() {
                let price = self.mark_of(&p, sym, at);
                filled = self.close(p.id, price, b.t, EXIT_LIQUIDATED) || filled;
            }
        }
        for p in self.in_market(sym) {
            if p.tp > 0.0
                && let Some(at) = reach(p.side < 0, p.tp)
            {
                filled = self.close(p.id, at, b.t, EXIT_TARGET) || filled;
            }
        }
        for o in self.orders.clone() {
            if o.symbol != sym {
                continue;
            }
            let falling = (o.side > 0) != (o.kind == ORDER_STOP);
            let Some(at) = reach(falling, o.price) else { continue };
            self.cancel(o.id);
            if self.fill(sym, o.side, o.qty, at, b.t) {
                filled = true;
            }
        }
        self.mark(sym, b.c);
        filled
    }

    /// The newest time the account acted at: a replay steps back no further.
    pub fn locked_at(&self) -> i64 {
        let positions = self.positions.iter().map(|p| p.time);
        let trades = self.trades.iter().map(|t| t.exit_time);
        let orders = self.orders.iter().map(|o| o.placed);
        positions.chain(trades).chain(orders).fold(0, i64::max)
    }

    /// The account's performance with `sym` at `price`.
    pub fn stats(&self, sym: &str, price: f64) -> PaperStats {
        let unrealized = self.unrealized(sym, price);
        let equity = self.cash + unrealized;
        let mut st = PaperStats {
            initial: self.initial,
            equity,
            cash: self.cash,
            realized_pnl: self.cash - self.initial,
            unrealized,
            net_pnl: equity - self.initial,
            total_trades: self.trades.len(),
            max_drawdown: self.max_dd_pct,
            ..Default::default()
        };
        if self.initial > 0.0 {
            st.net_pct = st.net_pnl / self.initial * 100.0;
        }
        let (mut won, mut lost) = (0.0, 0.0);
        for t in &self.trades {
            if t.pnl > 0.0 {
                st.wins += 1;
                won += t.pnl;
            } else if t.pnl < 0.0 {
                st.losses += 1;
                lost -= t.pnl;
            }
        }
        if st.total_trades > 0 {
            st.win_rate = st.wins as f64 / st.total_trades as f64 * 100.0;
        }
        if won > 0.0 {
            st.profit_factor = if lost <= 0.0 { won } else { won / lost };
        }
        let peak = rb_lang::go::max(self.peak_equity, equity);
        if peak > 0.0 {
            st.max_drawdown = rb_lang::go::max(st.max_drawdown, (peak - equity) / peak * 100.0);
        }
        st.equity_curve = self.curve.clone();
        if !self.positions.is_empty() {
            st.equity_curve.push(equity);
        }
        st
    }
}
