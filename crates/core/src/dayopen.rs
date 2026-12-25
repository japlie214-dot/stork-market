//! dayopen.go: the day's open the moves count from. Owner: chart math.
//!
//! Ported by the lead: `DayOpen`, `day_start`, `change`, `ask_day_opens`.

use rb_market as market;

use crate::model::Model;

/// A market's price as the day began: its first minute's open, 0 until it is
/// in. Binance's tickers count over the last 24 hours, and OANDA's prices
/// carry no open at all; the watchlist, the headline and OANDA's search rows
/// count from 一天的起点 instead.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DayOpen {
    /// When the day began, Unix ms.
    pub day: i64,
    pub price: f64,
    pub asked: i64,
}

impl Model {
    /// When the day holding `now` began, as 一天的起点 says.
    pub fn day_start(&self, now: i64) -> i64 {
        let zone = self.set.chart.break_loc();
        zone.ms(zone.at(now).date().and_time(chrono::NaiveTime::MIN))
    }

    /// `sym`'s move as a fraction: a Binance market's since the day began,
    /// `None` until that price is in; another's since the last close, as Yahoo
    /// and Eastmoney tell it.
    pub fn change(&self, sym: &str, q: &market::Ticker) -> Option<f64> {
        if market::is_biquote(sym) {
            return (q.open > 0.0).then(|| q.change()); // biquote tells the day's move itself
        }
        if market::is_listed(sym) {
            return Some(q.change());
        }
        let o = self.day_opens.get(sym)?;
        if o.price <= 0.0 || o.day != self.day_start(self.now()) {
            return None;
        }
        Some(q.last / o.price - 1.0)
    }

    /// Asks for the day's opening prices of the markets among `syms` that lack
    /// them, one at a time, and again a minute after one did not come.
    pub fn ask_day_opens(&mut self, syms: &[String]) {
        let day = self.day_start(self.now());
        let now = self.now();
        let mut want = Vec::new();
        for s in syms {
            let o = self.day_opens.get(s);
            if market::is_listed(s) || o.is_some_and(|o| o.day == day && (o.price > 0.0 || now - o.asked < 60_000)) {
                continue;
            }
            self.day_opens.insert(s.clone(), DayOpen { day, price: 0.0, asked: now });
            want.push((s.clone(), self.feed_of(s)));
        }
        if want.is_empty() {
            return;
        }
        let post = self.post.clone();
        self.spawn(async move {
            let ask = async {
                for (s, feed) in want {
                    let Ok(bars) = feed.klines(&s, "1m", day, 1).await else { continue };
                    let Some(b) = bars.first() else { continue };
                    // Nothing traded in the day's first minute: the price it
                    // began at.
                    let price = if b.t < day { b.c } else { b.o };
                    post.post(move |m| {
                        if let Some(o) = m.day_opens.get_mut(&s)
                            && o.day == day
                        {
                            o.price = price;
                        }
                    });
                }
            };
            let _ = tokio::time::timeout(std::time::Duration::from_secs(30), ask).await;
        })
        .detach();
    }
}
