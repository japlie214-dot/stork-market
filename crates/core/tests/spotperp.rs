//! spotperp_test.go.

use std::{any::Any, sync::Arc, time::Duration};

use async_trait::async_trait;
use rb_core::{
    Model,
    indicator::{Series, kind_of},
    spawn::Spawner,
    spotperp::*,
};
use rb_market::{self as market, Bar, Feed, OnBar, OnTicker, OnTrade, Trade, TradeFeed};

fn tr(price: f64, qty: f64, buy: bool, t: i64) -> Trade {
    Trade { id: 0, t, price, qty, buy }
}

/// Spot and perpetual flow kept apart in quote notional, a late trade in its
/// own second, the perpetual's price first, six hours kept.
#[test]
fn spot_perp_bars() {
    let mut s = SpotPerp::default();
    s.add(&[tr(100.0, 5.0, true, 1_000)], false);
    s.add(&[tr(100.0, 3.0, false, 1_200), tr(100.0, 1.0, true, 2_100)], true);
    assert!(s.bars.len() == 2 && s.bars[0].spot == 500.0 && s.bars[0].perp == -300.0 && s.bars[1].perp == 100.0, "{:?}", s.bars);
    let mut s = SpotPerp::default();
    s.add(&[tr(100.0, 0.1, true, 1_000), tr(100.0, 0.1, true, 3_000)], false);
    s.add(&[tr(100.0, 0.05, false, 2_500)], true);
    assert!(s.bars.len() == 3 && s.bars[1].t == 2_000 && s.bars[1].perp == -5.0, "a late trade: {:?}", s.bars);
    let mut s = SpotPerp::default();
    s.add(&[tr(101.0, 1.0, true, 1_000)], true);
    s.add(&[tr(99.0, 1.0, true, 1_100)], false);
    assert_eq!(s.bars[0].price, 101.0, "want the perpetual's");
    let mut s = SpotPerp::default();
    for i in 0..(SP_KEEP as i64 + 5) {
        s.add(&[tr(1.0, 1.0, true, i * 1000)], false);
    }
    assert!(s.bars.len() == SP_KEEP && s.bars[0].t == 5_000, "{} bars from {}", s.bars.len(), s.bars[0].t);
}

/// A market leads with half again the other's net flow; a side a tenth of the
/// larger's is noise; only the window counts.
#[test]
fn summarizes_spot_perp() {
    let bar = |t, spot, perp| SpBar { t, spot, perp, ..Default::default() };
    for (bars, leader, none, div) in [
        (vec![bar(0, 900.0, 100.0)], 1, false, false),
        (vec![bar(0, 100.0, 900.0)], -1, false, false),
        (vec![bar(0, 500.0, 450.0)], 0, false, false),
        (vec![bar(0, 500.0, -400.0)], 0, false, true),
        (vec![bar(0, 500.0, -40.0)], 1, false, false),
        (vec![], 0, true, false),
        (vec![bar(0, 1000.0, 0.0), bar(SP_WINDOW_MS * 2, 5.0, -5.0)], 0, false, true),
    ] {
        let s = summarize_spot_perp(&bars, SP_WINDOW_MS);
        assert_eq!((s.leader, s.none, s.diverging), (leader, none, div), "{bars:?}");
    }
}

/// Its newest trade streamed, then what the test sends.
#[derive(Clone)]
struct Tape(Trade);

#[async_trait]
impl TradeFeed for Tape {
    async fn trades_before(&self, _: &str, _: i64) -> anyhow::Result<Vec<Trade>> {
        Ok(Vec::new())
    }
    async fn trades_from(&self, _: &str, _: i64) -> anyhow::Result<Vec<Trade>> {
        Ok(Vec::new())
    }
    async fn day_trades(&self, _: &str, _: i64, _: OnTrade<'_>) -> anyhow::Result<()> {
        Err(market::archive::NoArchive.into())
    }
    async fn stream_trades(&self, _: &str, f: OnTrade<'_>) -> anyhow::Result<()> {
        f(self.0);
        std::future::pending().await
    }
}

#[async_trait]
impl Feed for Tape {
    async fn klines(&self, _: &str, _: &str, _: i64, _: usize) -> anyhow::Result<Vec<Bar>> {
        anyhow::bail!("offline")
    }
    async fn stream(&self, _: &str, _: &str, _: OnBar<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    async fn symbols(&self, _: &[String]) -> anyhow::Result<Vec<market::Symbol>> {
        anyhow::bail!("offline")
    }
    async fn watch(&self, _: &[String], _: OnTicker<'_>) -> anyhow::Result<()> {
        anyhow::bail!("offline")
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn trade_feed(&self) -> Option<&dyn TradeFeed> {
        Some(self)
    }
}

/// The kind streams the paired market's trades beside the chart's own, and
/// draws both CVDs, saying who leads.
#[tokio::test]
async fn spot_perp_kind() {
    let mut m = Model::test();
    let bars = m.c().unwrap().bars.clone();
    let last = Trade { id: 5, t: bars.last().unwrap().t + 1000, price: 100.0, qty: 2.0, buy: true };
    m.spawner = Spawner::Tokio(tokio::runtime::Handle::current());
    m.feed_override = Some(Arc::new(move |_| Arc::new(Tape(last)) as Arc<dyn Feed>));
    let id = m.add_indicator("spcvd").unwrap();
    m.sync_chart();
    for _ in 0..300 {
        m.drain();
        let done = m.c().unwrap().sp.as_ref().is_some_and(|s| s.bars.first().is_some_and(|b| b.spot_vol > 0.0 && b.perp_vol > 0.0));
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(m.c().unwrap().sp.as_ref().expect("no flow").paired, "BTCUSDT.P");
    let ind = m.c().unwrap().indicators.iter().find(|i| i.id == id).unwrap().clone();
    let kind = kind_of("spcvd").unwrap();
    let mut s = Series::default();
    s.update(&kind, &ind.params, "", &bars, 0, Default::default(), "", Some(&mut m));
    let (v, n) = (200.0, bars.len() as i64);
    assert!((s.at(0, n - 1) - v).abs() <= 1e-6 && (s.at(1, n - 1) - v).abs() <= 1e-6 && s.at(0, n - 2).is_nan(), "CVDs {}, {}", s.at(0, n - 1), s.at(1, n - 1));
    m.c_mut().unwrap().sp.as_mut().unwrap().add(&[tr(last.price, 50.0, true, last.t + 1000)], false);
    let since = m.set.chart.loc().at(m.c().unwrap().sp.as_ref().unwrap().since).format("%H:%M").to_string();
    let want = rb_lang::tf!("近 5 分钟%s · %s · 记录自 %s", rb_lang::t("现货领先"), rb_lang::t("同向"), since);
    assert_eq!(kind.live.unwrap().status(&m).0, want, "the legend does not say spot leads");
    m.remove_indicator(id);
    m.sync_chart();
    assert!(m.c().unwrap().sp.is_none(), "the paired market streams on with the kind gone");
}
