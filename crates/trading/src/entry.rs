use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::{
    client::{Client, Row, close_side, str_of},
    types::*,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct EntryResult {
    pub order: Order,
    pub protection: Vec<Order>,
    pub pending: bool,
}

impl Client {
    /// Attaches exchange-hosted protection where supported. `pending` means
    /// the caller must persist the confirmed entry and protect its observed
    /// fills, using stable protection client IDs.
    pub async fn place_entry(&self, mut r: OrderRequest, stop_loss: &str, take_profit: &str) -> Result<EntryResult> {
        self.validate_order(&r)?;
        let protected = !stop_loss.is_empty() || !take_profit.is_empty();
        if protected {
            if self.cfg.market != Market::Perpetual {
                bail!("Entry stop loss and take profit require a perpetual account");
            }
            if r.reduce_only {
                bail!("Attached entry protection cannot be used on a reduce-only order");
            }
            for v in [stop_loss, take_profit] {
                if !v.is_empty() && !positive(v) {
                    bail!("Trigger prices must be positive decimals");
                }
            }
            if r.position_side == "long" && r.side != "buy" || r.position_side == "short" && r.side != "sell" {
                bail!("Protected entry side must open the selected hedge position");
            }
            if !stop_loss.is_empty() && !take_profit.is_empty() {
                let comparison = compare(stop_loss, take_profit);
                if r.side == "buy" && comparison >= 0 || r.side == "sell" && comparison <= 0 {
                    bail!("Stop loss and take profit must follow the entry direction");
                }
            }
            let wrong_side = |side: &str, price: &str| {
                let at = |v: &str| (!v.is_empty()).then(|| compare(v, price));
                let (sl, tp) = (at(stop_loss), at(take_profit));
                side == "buy" && (sl.is_some_and(|c| c >= 0) || tp.is_some_and(|c| c <= 0))
                    || side == "sell" && (sl.is_some_and(|c| c <= 0) || tp.is_some_and(|c| c >= 0))
            };
            if r.kind == "limit" && wrong_side(&r.side, &r.price) {
                bail!("Stop loss and take profit must be on the correct side of the limit entry price");
            }
            if self.cfg.exchange == Exchange::Binance && r.kind == "market" {
                let mark = self.mark_price(&r.symbol).await?;
                if wrong_side(&r.side, &mark) {
                    bail!("Stop loss and take profit must be on the correct side of the current Binance mark price");
                }
            }
            // Only venues whose `place` attaches TP/SL to the entry order may
            // carry them in `attached`. Kraken Futures and Coinbase
            // International turn those into a stop order TYPE, which replaces
            // the entry itself. Every other venue must defer protection until
            // the entry fills, and say so with `pending`.
            if exchange_attaches_entry_protection(self.cfg.exchange) {
                r.attached = Attached { stop_loss: stop_loss.into(), take_profit: take_profit.into() };
            } else if r.position_side.is_empty() || r.position_side == "net" {
                let entry_side = if r.side == "sell" { "short" } else { "long" };
                for p in self.positions(&r.symbol).await? {
                    if p.symbol == r.symbol && p.position_side == "net" && p.side != entry_side {
                        bail!("Close the opposing net position before placing a protected entry");
                    }
                }
            }
        }
        let request = r.clone();
        let mut o = complete_order(self.place(r).await?, &request);
        o.stop_loss = stop_loss.into();
        o.take_profit = take_profit.into();
        let pending = !exchange_attaches_entry_protection(self.cfg.exchange) && protected;
        Ok(EntryResult { order: o, protection: Vec::new(), pending })
    }

    /// Keeps the old exits until every replacement is acknowledged.
    pub async fn replace_protection(
        &self,
        p: &Position,
        old: &[Order],
        stop_loss: &str,
        take_profit: &str,
    ) -> Result<Vec<Order>> {
        if self.cfg.exchange == Exchange::Exness {
            return self.exness_protect(p, stop_loss, take_profit).await; // the sltp order changes in place
        }
        for o in old {
            if !o.algo
                || !is_protection_type(&o.kind)
                || o.symbol != p.symbol
                || o.id.is_empty() && o.client_id.is_empty()
            {
                bail!("Only selected protective orders for this position may be replaced");
            }
            if !o.side.is_empty() && o.side != close_side(p)
                || !o.position_side.is_empty()
                    && normalized_position_side(&o.position_side) != normalized_position_side(&p.position_side)
            {
                bail!("Selected protection belongs to another position direction");
            }
            if p.position_side != "net" && o.position_side.is_empty() {
                bail!("Hedge protection must identify its position side");
            }
        }
        let accepted = self.protect(p, stop_loss, take_profit).await?;
        let mut seen = std::collections::HashSet::new();
        for o in old {
            let key = if o.id.is_empty() { format!("client:{}", o.client_id) } else { o.id.clone() };
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Err(e) = self.cancel(o).await {
                let context = format!("Replacement protection accepted but old exit {key} was not confirmed canceled");
                return Err(PartialError { succeeded: accepted, cause: e.context(context) }.into());
            }
        }
        Ok(accepted)
    }
}

/// Which venues accept preset TP/SL on the entry order itself. The others must
/// place protection after the fill; passing preset exits to their `place`
/// either drops them or rewrites the entry into a trigger order.
pub(crate) fn exchange_attaches_entry_protection(x: Exchange) -> bool {
    matches!(x, Exchange::OKX | Exchange::Bitget | Exchange::Bybit | Exchange::Exness)
}

pub(crate) fn normalized_position_side(s: &str) -> String {
    let s = s.to_lowercase();
    if s == "both" { "net".into() } else { s }
}

pub(crate) fn complete_order(mut o: Order, r: &OrderRequest) -> Order {
    let fill = |have: &mut String, want: &str| {
        if have.is_empty() {
            *have = want.to_owned();
        }
    };
    fill(&mut o.client_id, &r.client_id);
    fill(&mut o.symbol, &r.symbol);
    fill(&mut o.side, &r.side);
    fill(&mut o.kind, &r.kind);
    fill(&mut o.amount, &r.amount);
    fill(&mut o.price, &r.price);
    if !r.position_side.is_empty() {
        o.position_side = r.position_side.clone();
    }
    o.reduce_only |= r.reduce_only;
    if !r.attached.stop_loss.is_empty() {
        o.stop_loss = r.attached.stop_loss.clone();
    }
    if !r.attached.take_profit.is_empty() {
        o.take_profit = r.attached.take_profit.clone();
    }
    o
}

pub(crate) fn positive_text(s: &str) -> String {
    if positive(s) { s.into() } else { String::new() }
}

pub(crate) fn cancel_identity_matches(row: &Row, id_key: &str, client_key: &str, target: &Order) -> bool {
    if !target.id.is_empty() {
        return str_of(row, id_key) == target.id;
    }
    !target.client_id.is_empty() && str_of(row, client_key) == target.client_id
}

pub(crate) fn is_protection_type(kind: &str) -> bool {
    matches!(
        kind.to_lowercase().as_str(),
        "stop_loss"
            | "take_profit"
            | "stop_market"
            | "take_profit_market"
            | "stop"
            | "loss_plan"
            | "profit_plan"
            | "pos_loss"
            | "pos_profit"
            | "tpsl"
    )
}

/// Names a resting exit that venues report only as a trigger order. A sell
/// closing a long takes profit when it fires on a rise and stops out on a
/// fall; a buy closing a short is the other way round.
pub(crate) fn exit_kind(side: &str, on_rise: bool) -> &'static str {
    if side.eq_ignore_ascii_case("sell") == on_rise { "take_profit" } else { "stop_loss" }
}

pub(crate) fn set_exit_trigger(o: &mut Order) {
    match o.kind.to_lowercase().as_str() {
        "stop_loss" | "stop_market" | "stop" | "loss_plan" | "pos_loss" => {
            o.stop_loss = positive_text(&o.trigger_price)
        }
        "take_profit" | "take_profit_market" | "profit_plan" | "pos_profit" => {
            o.take_profit = positive_text(&o.trigger_price)
        }
        _ => {}
    }
}
