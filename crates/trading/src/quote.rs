use anyhow::{Result, bail};
use rb_net::Request;

use crate::{
    client::{Client, decode_json, obj, str_of, values},
    types::*,
};

impl Client {
    /// The public Binance perpetual mark used by deferred entry protection. It
    /// follows this client's live/demo host and sends no private headers.
    pub async fn mark_price(&self, symbol: &str) -> Result<String> {
        if self.cfg.exchange != Exchange::Binance || self.cfg.market != Market::Perpetual {
            bail!("Public mark preflight requires a Binance perpetual account");
        }
        self.validate_symbol(symbol)?;
        let url = format!("{}/fapi/v1/premiumIndex?{}", self.host, values(&[("symbol", symbol)]).encode());
        let Ok(resp) = self.send(Request::get(url)).await else {
            bail!("Could not verify the Binance mark price; no entry was submitted");
        };
        if resp.status != 200 {
            bail!("Binance mark price request was rejected; no entry was submitted");
        }
        if resp.body.len() <= 1024 * 1024
            && let Some(v) = decode_json(&resp.body)
        {
            let row = obj(&v);
            let mark = str_of(row, "markPrice");
            if str_of(row, "symbol") == symbol && positive(&mark) {
                return Ok(mark);
            }
        }
        bail!("Invalid Binance mark price response")
    }
}
