# Outside data sources

This was written from the code. No request was made to any source to check it, so it says what the app does, not what a source does today. Dates and measurements quoted here are the code comments' own.

Order endpoints (crates/trading and the order calls of crates/exness) are left out on purpose.

`market/` means `crates/market/src/`, and `core/` means `crates/core/src/`. Keys and tokens are not copied here. Where a source needs a fixed public one, the file that holds it is named.

## Overview

| Source | Markets | Live stream | Key | File |
|---|---|---|---|---|
| Binance spot | crypto spot | WebSocket | no | market/binance.rs |
| Binance USD-M | perpetuals | WebSocket | no | market/perp.rs |
| Binance daily archive | past trades | no | no | market/archive.rs |
| Bybit | spot, perpetuals | WebSocket | no | market/bybit.rs |
| MEXC | spot, perpetuals | WebSocket | no | market/mexc.rs, mexcperp.rs |
| Bitget | spot, perpetuals | WebSocket | no | market/bitget.rs |
| Gate | spot, perpetuals | WebSocket (book is polled) | no | market/gate.rs |
| Hyperliquid | perpetuals | WebSocket | no | market/hyperliquid.rs |
| Bitstamp | spot, perpetuals | polled | no | market/bitstamp.rs |
| Deribit | BTC, ETH options | polled | no | market/deribit.rs |
| Yahoo Finance | CME, US, Europe, Asia, FX | polled | no | market/yahoo.rs |
| Yahoo analysts and news | US stocks, news | no | cookie and crumb | market/analyst.rs, core/news.rs |
| Sina, Naver, Cboe | backup for Yahoo | polled | no | market/backup.rs |
| Eastmoney | A shares, Hong Kong | polled | site token for search | market/eastfeed.rs, eastmoney.rs, snapshot.rs |
| Tencent | A shares, Hong Kong | polled | no | market/tencent.rs |
| TDX | A shares | polled, raw TCP | no | market/tdx*.rs |
| Shinnytech (TqSdk) | China futures | WebSocket | free account | market/tqsdk.rs |
| MOEX ISS | Moscow | polled | no | market/moex.rs |
| PSX Data Portal | Pakistan | polled | page key | market/psx.rs |
| CNBC | Saudi (Tadawul) | polled | no | market/tadawul.rs |
| OANDA | FX, metals, CFDs | HTTP stream | user token | market/oanda.rs |
| biquote.io | FX, indices, commodities | SignalR | no | market/biquote*.rs |
| Twelve Data | FX, Europe, Tokyo, Seoul, B3 | polled | user key | market/twelvedata.rs |
| Exness | account's instruments | WebSocket | user key pair | market/exness.rs, crates/exness |
| MT5 bridge | terminal's symbols | WebSocket | no (local) | market/mt5.rs |
| TradingView scanner | heatmap, extended hours | polled | no | market/tvscan.rs |
| Symbol lists | search | no | no | market/usdir.rs, nsedir.rs and others |
| Icons | coins, stocks | no | no | market/icons.rs, gatecoins.rs |
| DefiLlama | stablecoins | no | no | core/stables.rs |
| Faireconomy | economic calendar | no | no | core/calendar.rs |
| GitHub | script import | no | no | core/script_import.rs |
| Telegram | signal bot | long poll | bot token | crates/signalbot |
| SEC | filings | no | name and e-mail | python/src/rustbar_edgar |

## Shared rules

### HTTP and WebSocket transport (crates/net/src/lib.rs, crates/net/src/real.rs, crates/net/Cargo.toml)

- Default request timeout 30 s. Connect timeout 15 s.
- A streamed body is bounded only until its headers arrive.
- The system proxy is used for HTTP and WebSocket alike. A WebSocket is an HTTP/1.1 upgrade made by the same HTTP library. gzip and brotli are on.
- `no_redirect` is for signed requests and script import.
- Server WebSocket pings are answered automatically.

### Common GET, throttles and host rest (market/market.rs, market/rest.rs)

These rules apply to requests sent through `get` and `send`.

- Default `User-Agent: Mozilla/5.0`. Yahoo answers 429 to curl's and Go's default agents.
- A URL with `.eastmoney.com/` or `/api/qt/` also gets `Referer: https://quote.eastmoney.com/`.
- Any status other than 200 is an error. The first 300 characters of the body are kept.
- A throttle is 429, 418 (Binance ban), or 403 with "access too frequent" (Bybit).
- A throttled host rests for `Retry-After`, at least 60 s, or at least 600 s after Bybit's 403. Meanwhile requests fail locally with code 429.
- There is no general retry.
- Hyperliquid, Yahoo analysts, OANDA, Sina/Naver/Cboe, Twelve Data and others call the transport directly, so this rest does not guard them.

### WebSocket reading (market/ws.rs)

- A stream silent for 60 s is treated as dead.
- Where a ping message is given, it is sent every 15 s. Bybit and MEXC close after 30 to 60 s without one.
- A message over 4 MiB is an error.

### Reconnect pauses
The pause starts at 1 s and doubles.

| Stream | Cap | Reset | File |
|---|---|---|---|
| Chart bars, quote watch | 30 s | after any data | core/app.rs |
| Order book | 30 s | after a book arrives | core/book.rs |
| Compare, script securities | 30 s | after data | core/compare.rs, security_feed.rs |
| Footprint trades | 30 s | first trade | core/footprint.rs |
| Liquidations | 60 s | stream lived over 60 s | core/liqs.rs |
| biquote hub | 10 s | after a connect | market/biquote_signalr.rs |

A chart refetches its bars after each reconnect. Funding is asked every 30 s. Quotes are batched for 500 ms (core/app.rs). Missed trades are refetched by id (core/footprint.rs).

### Request pacing (core/footprint.rs)

- aggTrades pages: 100 ms apart for spot, 600 ms for perpetuals, shared by all charts. The comment gives weight 4 of 6000 a minute (spot) and 20 of 2400 (perpetual).
- Failure wait doubles up to 30 s. On a throttle it waits `Retry-After`, at least 60 s, and holds the pacer.

### Bars, grouping, caching (market/interval.rs, core/kline_cache*.rs, core/bar_history.rs, core/market_cache.rs)

- A bar is open time in Unix ms, OHLC, volume, and taker-buy volume (Binance only). Feeds return oldest first. `end` is inclusive by open time, and 0 means now.
- Sizes a source lacks are grouped from the longest size that divides them.
- Disk cache: bars of watchlist markets only, default 10 MB, maximum 1024 MB. A market removed from all lists is kept one more day. MT5 is not cached.
- History store: closed bars are kept for good, a month per file below 1 h. Watchlist collection starts after 45 s, takes at most 12 pages of 1m and 20 of 5m, 1h and 1d (1000 bars a page), pauses 1.5 s between requests, and runs once a day per series.
- Symbol information is fresh for 24 h. Symbol lists and Gate coin data are kept 7 days. A failed list or icon is retried after 10 min.

## Crypto exchanges

### Names (market/exchange.rs)

The app follows TradingView names. `.P` marks a perpetual. Binance has no prefix.

| App symbol | Source symbol |
|---|---|
| `BTCUSDT`, `BTCUSDT.P` | `BTCUSDT` |
| `BYBIT:BTCUSDT[.P]` | `BTCUSDT` |
| `MEXC:BTCUSDT` / `MEXC:BTCUSDT.P` | `BTCUSDT` / `BTC_USDT` |
| `BITGET:BTCUSDT[.P]` | `BTCUSDT` |
| `GATE:BTC_USDT[.P]` | `BTC_USDT` |
| `HYPERLIQUID:BTCUSDC.P` | `BTC` (case matters: `kPEPE`) |
| `BITSTAMP:BTCUSD[.P]` | `btcusd` / `btcusd-perp` |

### Binance spot (market/binance.rs, book.rs, trades.rs, depth.rs, archive.rs)

- REST `https://data-api.binance.vision`. It needs no proxy from mainland China. Spot only.
  - `/api/v3/time`: used to measure the clock offset.
  - `/api/v3/klines?symbol&interval&limit&endTime`: max 1000, oldest first, ms. Page back with first open minus 1.
  - `/api/v3/exchangeInfo?symbol=` or `symbols=["A","B"]`: one unknown name fails all. The full list is 6 MB.
  - `/api/v3/ticker/24hr?type=MINI`: includes delisted markets. The app keeps those closed in the last 48 h with volume.
  - `/api/v3/depth?symbol&limit` (max 5000).
  - `/api/v3/aggTrades?symbol&fromId&limit=1000`: pages forward only.
- WebSocket `wss://data-stream.binance.vision`, subscribed by URL: `/ws/<sym lower>@kline_<iv>`, `@depth@100ms`, `@aggTrade`, and `/stream?streams=a@miniTicker/b@miniTicker`. No app ping. Binance drops each connection after 24 h.
- Intervals: 1s 1m 3m 5m 15m 30m 1h 2h 4h 6h 8h 12h 1d 1w 1M.
- Local book: read diffs first, then a 1000-level snapshot. A spot diff must start at the last update id plus 1 or earlier for the first one. A gap means a new snapshot.

### Binance perpetuals (market/perp.rs, derivs.rs, book.rs, trades.rs)

- REST `https://fapi.binance.com`. There is no mirror. It needs a proxy from mainland China.
  - `/fapi/v1/klines` (as spot), `/fapi/v1/exchangeInfo` (all at once), `/fapi/v1/ticker/24hr`, `/fapi/v1/depth` (limit must be 5, 10, 20, 50, 100, 500 or 1000), `/fapi/v1/aggTrades`.
  - `/fapi/v1/premiumIndex?symbol`: mark, index, funding rate, next time.
  - `/fapi/v1/fundingInfo`: lists only symbols not on 8 h. The default is 8.
  - `/fapi/v1/openInterest?symbol`: polled every 5 s.
  - `/futures/data/openInterestHist?symbol&period&limit&endTime`: max 500, oldest first, only 30 days kept. Periods 5m 15m 30m 1h 2h 4h 6h 12h 1d.
- WebSocket `wss://fstream.binance.com`: `/market/ws/<sym>@kline_<iv>`, `@aggTrade`, `@forceOrder`, `/market/stream?streams=`, and `/public/ws/<sym>@depth@100ms`. The old `/ws` and `/stream` routes accept a connection but send nothing.
- Liquidations: at most one a second per market, and no history. Perpetual book diffs chain by `pu`.
- No 1s bars. Quarterly contracts (with `_`) are filtered out. Contract types `PERPETUAL` and `TRADIFI_PERPETUAL` are kept.

### Binance daily trade archive (market/archive.rs)

- `https://data.binance.vision/data/spot/daily/aggTrades/<SYM>/<SYM>-aggTrades-YYYY-MM-DD.zip`, perpetuals under `/data/futures/um/daily/aggTrades/`.
- 404 means not published yet (today, and early hours for yesterday).
- CSV, header optional. Time is ms, or microseconds in newer files. Timeout 600 s, size limit 1 GiB.

### Bybit (market/bybit.rs, depth.rs)

- REST `https://api.bybit.com`, always with `category=spot` or `linear`.
  - `/v5/market/kline?symbol&interval&limit&end`: max 1000, newest first, ms.
  - `/v5/market/instruments-info`: `limit=1000` and `cursor` for linear.
  - `/v5/market/tickers` (also funding), `/v5/market/orderbook` (limit max 500 linear, 200 spot).
- Intervals: 1 3 5 15 30 60 120 240 360 720 D W M.
- Errors arrive with HTTP 200 and `retCode`. 10006 and 10018 are throttles.
- WebSocket `wss://stream.bybit.com/v5/public/<category>`. Send `{"op":"subscribe","args":["kline.60.BTCUSDT"]}` or `tickers.<SYM>`, at most 10 topics a message. Ping `{"op":"ping"}`.
- Linear ticker pushes hold only changed fields, so merge them. Only `LinearPerpetual` USDT contracts are kept.
- Proxy needed from mainland China.

### MEXC spot (market/mexc.rs)

- REST `https://api.mexc.com`: `/api/v3/klines?symbol&interval&limit&startTime&endTime` (500 a page), `/api/v3/exchangeInfo?symbol=` or `symbols=A,B`, `/api/v3/ticker/24hr`.
- MEXC reads a window forward from `startTime`. A window wider than a page loses the newest bars.
- REST intervals: 1m 5m 15m 30m 60m 4h 1d 1W 1M. Stream and perpetual names: Min1 Min5 Min15 Min30 Min60 Hour4 Day1 Week1 Month1.
- WebSocket `wss://wbs-api.mexc.com/ws`. Send `{"method":"SUBSCRIPTION","params":[...]}` with `spot@public.kline.v3.api.pb@BTCUSDT@Min60` or `spot@public.miniTicker.v3.api.pb@BTCUSDT@24H`. Ping `{"method":"PING"}`.
- Data frames are protobuf only. Replies are JSON. "Not Subscribed" is an error. 30 subscriptions a connection (comment). No closed flag.

### MEXC perpetuals (market/mexcperp.rs)

- REST `https://contract.mexc.com/api/v1/contract`: `/detail[?symbol=]`, `/kline/<SYM>?interval&start&end` (seconds, columns, oldest first, max 2000), `/ticker`, `/funding_rate/<SYM>`.
- Replies carry `success`. Volume is in contracts: multiply by `contractSize`. Trading contracts have `state` 0.
- WebSocket `wss://contract.mexc.com/edge`. `{"method":"sub.kline","param":{"symbol":"BTC_USDT","interval":"Min60"}}` or `sub.ticker`. Ping `{"method":"ping"}`. `rs.error` is an error.

### Bitget (market/bitget.rs)

- REST `https://api.bitget.com/api/v2`. Oldest first, ms. Success is `code` "00000".
  - `/spot/market/candles` and `/mix/market/candles` (`productType=USDT-FUTURES`) keep bars opened by `endTime`.
  - `/spot/market/history-candles`, `/mix/market/history-candles` keep bars closed by `endTime`, so the app asks one bar past the end.
  - `/spot/public/symbols`, `/mix/market/contracts`, `/spot/market/tickers`, `/mix/market/tickers` (ignores `symbol`), `/mix/market/current-fund-rate`.
- `granularity` differs: spot `1min 1h 4h`, futures `1m 1H 4H`. Both use `6Hutc 12Hutc 1Dutc 1Wutc 1Mutc`, since plain ones open at 16:00 UTC. 2h is grouped.
- `/candles` reaches back about 30 days (perpetual 1d only 90 bars). Older ends go to history.
- History max is 200 (more gives 40020 spot, 40053 futures). A span over about 90 days gives 40017, so the app caps it at 89.
- WebSocket `wss://ws.bitget.com/v2/ws/public`. `{"op":"subscribe","args":[{"instType":"SPOT" or "USDT-FUTURES","channel":"candle1H" or "ticker","instId":"BTCUSDT"}]}`, 10 args a message. Channel sizes use the futures spelling even for spot.
- Ping is the plain text `ping`. A JSON ping gets error 30002 and the stream closes. The pong is plain text.

### Gate (market/gate.rs, gatecoins.rs)

- REST `https://api.gateio.ws/api/v4`.
  - `/spot/candlesticks?currency_pair&interval&limit&to`, `/futures/usdt/candlesticks?contract&...`: seconds, max 1000.
  - `/spot/currency_pairs[/<p>]`, `/futures/usdt/contracts[/<c>]`, `/spot/tickers`, `/futures/usdt/tickers`, `/spot/currencies`.
  - `/spot/order_book?currency_pair&limit=100&with_id=true`, `/futures/usdt/order_book?contract&limit=100`.
- Spot row order: time, quote volume, close, high, low, open, base volume.
- Futures rows give quote volume (`sum`, or `a` live). Base volume is quote divided by close.
- About 10000 bars back. A page starting earlier gets 400, so the app stays within 9990. A futures answer with `to` can hold one bar over `limit`.
- Intervals 1m 5m 15m 30m 1h 4h 8h 1d, week `7d` spot and `1w` futures (futures `7d` opens Thursdays), month `30d` spot. Futures months are made of days.
- Futures book sizes are contracts: multiply by `quanto_multiplier` (cached 10 min). The book is re-read every 400 ms.
- WebSocket spot `wss://api.gateio.ws/ws/v4/`, futures `wss://fx-ws.gateio.ws/v4/ws/usdt`. `{"time":<s>,"channel":"spot.candlesticks","event":"subscribe","payload":["1m","BTC_USDT"]}`, also `futures.candlesticks`, `spot.tickers`, `futures.tickers`. Ping `{"channel":"spot.ping"}` or `futures.ping`. Gate closes after a silent minute. Ticker error code 2 (delisted pair) is ignored.

### Hyperliquid (market/hyperliquid.rs)

- REST `POST https://api.hyperliquid.xyz/info`. The body `type` is `candleSnapshot` (`req`: coin, interval, startTime, endTime in ms), `perpDexs`, or `metaAndAssetCtxs` (optional `dex`).
- Keeps only the last few thousand bars per size. Rows opening after `endTime` are dropped, so the app sends end plus 1.
- Intervals 1m 3m 5m 15m 30m 1h 2h 4h 8h 12h 1d 1w 1M. 6h is grouped.
- Builder dexes use coins like `xyz:XYZ100`. All dexes are asked at once, and only the first may fail the call. Skip delisted coins and names starting `@`.
- Price tick: 5 significant figures, at most 6 minus `szDecimals` decimals, never above 1. Funding is hourly, margin is USDC.
- WebSocket `wss://api.hyperliquid.xyz/ws`: `{"method":"subscribe","subscription":{"type":"candle","coin":"BTC","interval":"1h"}}` or `activeAssetCtx`. Ping `{"method":"ping"}`. The server drops a connection silent for a minute.

### Bitstamp (market/bitstamp.rs)

- REST `https://www.bitstamp.net`: `/api/v2/ohlc/<market>/?step&limit&end` (seconds, 1000 a page), `/api/v2/markets/`, `/api/v2/ticker/`.
- No bar stream: bars every 2 s, tickers every 5 s.
- Steps 60 180 300 900 1800 3600 7200 14400 21600 43200 86400. Weeks and months are made of days.
- Ticker volume is in the base asset: multiply by last. Bitcoin bars go back to 18 August 2011.

### Deribit (market/deribit.rs, core/gex_view.rs)

- `GET https://www.deribit.com/api/v2/public/get_book_summary_by_currency?currency=BTC|ETH&kind=option`, one request for the whole chain.
- Names `BTC-10DEC26-90000-C`, expiry 08:00 UTC, `d` is a decimal point in strikes. `mark_iv` is a percent. Open interest is in coins.
- Polled every 60 s while shown, 20 s timeout.

## Stocks, futures and FX

### Names (market/instrument.rs, listed.rs, europe.rs, cnfutures.rs)

| App symbol | Source |
|---|---|
| `CME:NQ` | Yahoo `NQ=F` |
| `US:BRK-B` | Yahoo `BRK-B` |
| `KRX:000660`, `TSE:7203` | Yahoo `000660.KS`, `7203.T` |
| `NSE:RELIANCE`, `BMFBOVESPA:PETR4` | Yahoo `RELIANCE.NS`, `PETR4.SA` |
| `FX:EURUSD` | Yahoo `EURUSD=X` |
| `XETR:SAP` | Yahoo `SAP.DE`. Suffixes: EURONEXT `.PA`, XAMS `.AS`, XBRU `.BR`, XLIS `.LS`, LSE `.L`, SIX `.SW`, MIL `.MI`, BME `.MC`, BVB `.RO` |
| `TVC:SPX`, `CBOE:VIX` and other indices | per table in market/listed.rs (`^GSPC`, `^VIX`, `DX-Y.NYB`) |
| `SSE:600519`, `SZSE:000001`, `HKEX:00700` | Eastmoney `1.600519`, `0.000001`, `116.00700` |
| `SHFE:au`, `SHFE:au2606` | TqSdk `KQ.m@SHFE.au`, `SHFE.au2606` |
| `MOEX:SBER`, `PSX:HBL`, `TADAWUL:2222` | `SBER`, `HBL`, CNBC `2222-SA` |

Feeds are chosen in core/app.rs. With a Twelve Data key set, Twelve Data takes precedence for the markets it serves (core/twelve.rs).

### Yahoo Finance (market/yahoo.rs, core/news.rs)

- Unofficial endpoints of Yahoo's pages. They can change or throttle. Mainland China needs a proxy.
- `https://query1.finance.yahoo.com/v8/finance/chart/<ticker>?interval&period1&period2&events=div,split&includeAdjustedClose=true[&includePrePost=true]`. Seconds, oldest first.
- `/v8/finance/spark?symbols=a,b&range=1d&interval=1d`: 20 symbols a request.
- `https://query2.finance.yahoo.com/v1/finance/search?q&quotesCount=12&newsCount=0&listsCount=0`.
- News: the same search with `newsCount=20&quotesCount=0`. Cached 5 min, 12 s timeout, 4 MiB limit. Coins are asked as `BASE-USD`.
- History: 1m 30 days, 7 days a request (app uses 29). 5m, 15m, 30m 60 days (59). 1h 730 days (729). 1d, 1wk, 1mo all.
- Bars are polled every 5 s. Other sizes are grouped from the session open. CME data is 10 min late.
- Quirks:
  - One retry after a transport error.
  - "Data doesn't exist" (400) means before the first day: treat as empty.
  - It may return coarser bars than asked. Check `dataGranularity`.
  - The bar holding `period1` has no volume, so ask from 1 s earlier.
  - Adjust OHLC by `adjclose/close`.
  - While trading, the last row is a quote at its own time: fold it into its bar.
  - After the close an extra zero-volume bar appears at the session end.
  - B3's latest rows may carry only the close.
  - Currency pair days close at the previous day's close, so days are built from hours, midnight London (730 days). Spark rounds pairs to 4 decimals.
  - No pre or post price in the chart heading, and the quote endpoint wants a sign-in. Extended price is the newest 1m bar. No bars 20:00 to 04:00 New York, and no volume outside regular hours.
- After a failed request on a market the backup has, Yahoo rests 15 min and the backup answers (below).

### Yahoo analysts (market/analyst.rs, core/analysts.rs)

- Get a cookie from `https://fc.yahoo.com/` (it answers 404 and still sets it), then a crumb from `https://query2.finance.yahoo.com/v1/test/getcrumb`.
- `/v10/finance/quoteSummary/<ticker>?modules=financialData,earningsTrend,earningsHistory,calendarEvents,recommendationTrend,upgradeDowngradeHistory&crumb=`.
- `User-Agent: Mozilla/5.0 (RustBar)`, 15 s timeout. 401 or 403 renews the session once. 404 means no coverage. 429 means wait.
- Fresh for 6 h, 15 min rest after a failure. Forecasts are kept in a local file per company.

### Sina, Naver, Cboe (backup) (market/backup.rs)

- Used only when Yahoo fails. Polled every 10 s.
- Covers US stocks, main CME contracts NQ ES YM GC SI CL (not micros), FX, KRX, TSE, VIX, Nikkei.
- Sina quotes `https://hq.sinajs.cn/list=gb_aapl,hf_NQ,fx_seurusd`, GBK text. It answers 403 without `Referer: https://finance.sina.com.cn`. A desktop Chrome user agent is sent.
- Sina bars are JSONP:
  - US: `stock.finance.sina.com.cn/usstock/api/jsonp.php/...US_MinKService.getMinK?symbol&type=<min>` and `getDailyK`.
  - Futures: `gu.sina.cn/ft/api/jsonp.php/...GlobalService.getMink`, `stock2.finance.sina.com.cn/futures/api/jsonp.php/...getGlobalFuturesDailyKLine`.
  - FX: `vip.stock.finance.sina.com.cn/forex/api/jsonp.php/...NewForexService.getMinKline?scale&datalen=1000` and `getDayKLine` (order: date, open, low, high, close).
  - Adjustment factors: `finance.sina.com.cn/us_stock/company/reinstatement/<code>_qfq.js`, kept 1 day (failure 10 min).
- Sina stamps bars at their end. Futures and FX stamps are Beijing time. FX has no volume.
- Naver (`Referer: https://m.stock.naver.com/`): `api.stock.naver.com/chart/{domestic/item|foreign/item|foreign/index}/<code>/day?startDateTime&endDateTime` (3 years), Korean minutes `.../domestic/item/<code>/{minute|minute5|minute15|minute60}` (about 6 days kept), `api.stock.naver.com/index/<code>/basic`, `polling.finance.naver.com/api/realtime/{worldstock|domestic}/stock/<codes>`, search `ac.stock.naver.com/ac?q&target=worldstock`.
- Cboe, only if Naver fails for VIX: `cdn.cboe.com/api/global/us_indices/daily_prices/.VIX_History.csv`.

### Eastmoney (market/eastfeed.rs, eastmoney.rs, snapshot.rs)

- Bars `https://push2his.eastmoney.com/api/qt/stock/kline/get?secid&fields1=f1,f2,f3&fields2=f51..f56&klt&fqt&end=YYYYMMDD&lmt`. `end=20500101` means latest.
  - `klt`: 1 5 15 30 minutes, 101 day, 102 week, 103 month. 3m is made of 1m, hours of 5m.
  - `fqt`: 0 raw, 1 forward adjusted, 2 backward.
  - Row: time, open, close, high, low, volume. Minutes are stamped at the end, Beijing time. Weeks and months carry the last trading day's date.
  - A share volume is in lots of 100. Hong Kong is in shares.
  - Minute `lmt` caps: 400 (1m), 2500 (5m), 900 (15m), 500 (30m). Asking more than exists looks like scraping.
- Quotes `https://push2.eastmoney.com/api/qt/ulist.np/get?fltt=2&secids=&fields=f2,f12,f13,f18`, 50 a request. "-" means none.
- Symbol `.../api/qt/stock/get?secid&fltt=2&fields=f57,f58,f59`.
- Board list `.../api/qt/clist/get`, `pz=100` (the maximum), sorted by `f20`. Filters: US `m:105,m:106,m:107`, China `m:1+t:2,m:1+t:23,m:0+t:6,m:0+t:80`, Hong Kong `m:116+t:3,m:116+t:4`. Skip names ending `-R` and US rows with no sector.
- Search `https://searchapi.eastmoney.com/api/suggest/get?input&type=14&token&count`. The token is the site's fixed one (see eastmoney.rs). Market numbers: 105 to 107 US, 1 Shanghai, 0 Shenzhen, 116 Hong Kong, 177 Korea, 176 Tokyo.
- No stream. Polled every 5 s, and 12 times slower when markets are closed. A shares are about 3 s late.
- It bans addresses that ask too much, for an hour or more. After a failure a server rests 60 s, doubling to 15 min. Requests to one server are 200 ms apart. push2 and push2his rest separately, and push2 hangs up more often.

### Tencent (market/tencent.rs)

- Fallback for Eastmoney, or chosen by the user. Codes `sh600795`, `sz399001`, `hk00700`, `hkHSI`.
- Days: `https://web.ifzq.gtimg.cn/appstock/app/fqkline/get` (Hong Kong `hkfqkline/get`) `?param=code,day|week|month,,date,n,qfq|hfq|`. 640 rows max.
- A share minutes: `https://ifzq.gtimg.cn/appstock/app/kline/mkline?param=code,m1|m5|m15|m30|m60,before,800`. Asking more than 800 gets 320. At most 8 pages. A page holds bars stamped before `before`.
- Hong Kong has no intraday bars, only `appstock/app/day/query?code=` (price each minute, 5 days, cumulative volume).
- Quotes `https://qt.gtimg.cn/q=code1,code2`, 50 a request, `~` separated, names in GBK, so find the price after the code.
- Use the two hosts as listed: `ifzq` trips a 501 WAF on `fqkline`, and `web.ifzq` redirects `mkline` to a dead host.
- A share volume is in lots of 100. Hong Kong index volume is meaningless and is set to 0.
- Depth (measured 2026-12-09): about 4 weeks of 1m, 6 months of 5m, a year of 30m and 60m.

### TDX (market/tdx.rs, tdx_quotes.rs, tdx_history.rs)

- Raw TCP, binary, little endian. It does not go through the HTTP proxy code. Servers: `110.41.147.114:7709`, `124.70.199.56:7709`, `180.153.18.170:7709`.
- Two setup packets on connect. 16-byte response header. Body is zlib when packed and unpacked sizes differ. 5 s timeout. A failed frame closes the connection.
- Bars request opcode `0x052d`: market 1 Shanghai or 0 Shenzhen, code, category, start offset from newest, count up to 800. Categories 8=1m, 0=5m, 1=15m, 2=30m, 3=60m, 9=day, 5=week, 6=month.
- Quote request opcode `0x053e`, 80 codes a batch. Price divisor depends on the code prefix (table in tdx_quotes.rs). Unknown types get no price. An unknown code returns some other record.
- Prices are signed varints, deltas, in thousandths. Day volume is in lots, minute volume in shares, index volume is not shares (set to 0). No adjustment.
- Used for older A share minutes in auto mode, or as the chosen source (polled every 15 s).

### China futures (Shinnytech TqSdk) (market/tqsdk.rs, cnfutures.rs)

- Needs the user's free account.
- Login: password grant, form POST to `https://auth.shinnytech.com/auth/realms/shinnytech/protocol/openid-connect/token` with the public tqsdk-python client id and secret (constants in tqsdk.rs). 401 or 403 means wrong password.
- Then `GET https://api.shinnytech.com/ns?stock=true&backtest=false` with the bearer token, which returns `mdurl`, the WebSocket address.
- The handshake must send the bearer token and `Sec-WebSocket-Extensions: permessage-deflate`, or it is refused.
- One socket, DIFF protocol: merge each `rtn_data` into one JSON document (null deletes), then send `{"aid":"peek_message"}`.
- `{"aid":"set_chart","chart_id","ins_list","duration":<ns>,"view_width"[,"focus_datetime":<ns>,"focus_position"]}`. An empty `ins_list` drops the chart. Width up to 10000.
- `{"aid":"subscribe_quote","ins_list":"a,b"}` replaces the whole list.
- Free servers (URL has `/nfmd/` or `free-api`) close if `focus_datetime` is sent.
- Times are ns. No bars over 28 days, so weeks and months are made of days. "-" means no value. Change is measured from the previous settlement.
- Ping every 20 s. The app does not wait for the pong, so a silent loss is seen only when a write fails.
- Zhengzhou months use one year digit (`SR605`).

### MOEX ISS (market/moex.rs)

- `http://iss.moex.com/iss`, plain HTTP on purpose: the certificate is signed by a Russian root that other systems do not trust.
- `/engines/stock/markets/shares/boards/TQBR/securities/<code>/candles.json?interval=1|10|60|24|7|31&iss.reverse=true&till=&iss.meta=off`. 500 a page, newest first. `till` is Moscow time, to the second.
- Indices use `/engines/stock/markets/index/securities/...`.
- Quotes and symbols from `.../securities.json` with `iss.only` and column filters.
- Polled every 20 s while trading, 6 times slower otherwise. Shares are 15 min late.

### PSX (Pakistan) (market/psx.rs)

- `https://dps.psx.com.pk`. Data requests need `X-Req-Id`, read from the home page (`window.__ps._k`), and `X-Requested-With: XMLHttpRequest`. The id changes every few minutes: on 403 refetch once.
- `POST /historical` (form `symbol=`): HTML table of days, about 10 years, newest first.
- `GET /timeseries/int/<sym>`: trades of the last session only (seconds, price, shares). `GET /timeseries/eod/<sym>`: daily closes. `GET /symbols`: list.
- Trades arrive in batches every 5 to 6 min. Intraday bars cover one session. Polled every 30 s while trading, 4 times slower otherwise.

### Tadawul (CNBC) (market/tadawul.rs)

- `https://ts-api.cnbc.com/harmony/app/bars/<code-SA or .TASI>/<1M|5M|1D|1W|1MO>/<from>/<to>/adjusted/EST5EDT.json`. Stamps `YYYYMMDDHHMMSS` at UTC-5.
- Minutes are stamped 15 min late and are moved back. About 100 days of minutes (app asks 120 at most). Its own 10m, 30m and 1h bars are not used.
- Days lag a session, so recent days are built from 5m bars. Minute volumes are lower than day volumes.
- `-9999401` means no price.
- It sometimes answers 503 after 10 s. The app tries 3 times with a slightly different address, because a failed address stays failed for a while. A status under 500 is not retried.
- Polled every 30 s while trading (Sunday to Thursday).

## FX and CFD brokers

### OANDA (market/oanda.rs)

- Symbols `Oanda:XAUUSD` become `XAU_USD`. Old `OANDA:` names are still read. The user supplies token and account.
- REST `https://api-fxtrade.oanda.com` (live) or `https://api-fxpractice.oanda.com`. `Authorization: Bearer`, `Accept-Datetime-Format: RFC3339`.
  - `/v3/instruments/<code>/candles?granularity&count&price=M&to&dailyAlignment&alignmentTimezone&weeklyAlignment`. The app pages 1000 (limit 5000).
  - `/v3/accounts/<id>/instruments`, `/v3/accounts/<id>/pricing?instruments=`.
- Days align to midnight London, spot CFDs to their session open. Weeks start Monday.
- Stream `https://stream-fx{trade,practice}.oanda.com/v3/accounts/<id>/pricing/stream?instruments=`: one JSON per line, up to 4 prices a second, heartbeat every 5 s. 60 s of silence is dead.
- Price is the bid/ask mid. Volume is tick count and comes from REST, not the stream.
- If the stream fails: bars every 2 s, quotes every 5 s.
- A demo account of pairs lists no gold, but `XAU_USD` and `XAG_USD` still have bars. An unknown name gets 404 on lookup.

### biquote.io (market/biquote.rs, biquote_signalr.rs, spot.rs)

- Symbols `Biquote:XAUUSD` (old `BQ:`). No key.
- REST `https://biquote.io`: `/api/<sym>/ohlc?interval&limit&to` (500 a page, newest first in the answer), `/api/latest?symbols=a&symbols=b`, `/api/symbols?quotedWithinDays=7`, `/api/symbols/<sym>`.
- Intervals 1m 5m 15m 30m 1h 4h 1d. Volume is often 0, so `tickVolume` is used.
- Days open at UTC midnight. Metals and index CFDs are re-cut from hours at 18:00 New York where hours reach.
- Kept types: Forex, Index, Commodity. Drop sources `haremaltin`, `hakandoviz` (repeats) and names like `_X100` (levered).
- SignalR: POST `/hubs/tick/negotiate?negotiateVersion=1`, then `wss://biquote.io/hubs/tick?id=<token>`. Send `{"protocol":"json","version":1}`, wait for `{}`, then invoke `Subscribe`. The code can also invoke `SubscribeCandles`, but no caller asks for candles. Records end with byte 0x1E. Ticks arrive as `ReceiveTick`.
- Ping `{"type":6}` every 15 s. Dead after 45 s. Handshake timeout 10 s.
- biquote asks not to be polled while ticks flow. REST is used every 5 s only when the hub is down.
- A closed market re-pushes its last quote. Ticks older than 2 min do not move the bar.

### Twelve Data (market/twelvedata.rs, core/twelve.rs)

- `https://api.twelvedata.com`, key in the `apikey` parameter. Registration page: `https://twelvedata.com/register`.
- `/time_series?symbol&interval&outputsize(max 5000)&timezone=UTC[&mic_code][&end_date]`, `/quote`, `/symbol_search?symbol&outputsize=30`, `/api_usage` (costs no credits).
- FX as `EUR/USD`, shares as symbol plus MIC (`SAP`, `XETR`). Intervals 1min 5min 15min 30min 45min 1h 2h 4h 8h 1day 1week 1month.
- Errors come in the body, sometimes with HTTP 200: 401 key, 403 or 404 "plan", 429 credits, 400 "No data" (empty result).
- No stream. Bars every 15 s, quotes every 60 s to save credits. FX quotes batch into one request, shares go one each.

### Exness (market/exness.rs, crates/exness/src/lib.rs)

- User gives Gateway address, account id, API key and Ed25519 signing key. Symbols `EXNESS:XAUUSD`.
- Headers `EXN-API-KEY`, `EXN-IDEMPOTENCY-KEY` (empty but present on reads), `EXN-TIMESTAMP` (ms), `EXN-SIGN-VERSION: 1`, `EXN-DATA` (base64url JSON of key, idempotency key, time, version, method, path with query, body SHA-256), `EXN-SIGN`. `User-Agent: OpenBar`.
- First `GET <gateway>/v1/trading/access-point?account_id=`. It is rate limited, so cache it for the run. All else goes to that access point.
- `/v1/market-data/accounts/<id>/candles?instrument&timeframe&from&count` with negative `count` (bars before `from`), 1000 max. Bid prices.
- Timeframes S1 S5 S15 M1 M3 M5 M10 M15 M30 H1 H2 H4 D1 W1 MN.
- `/v1/configuration/accounts/<id>/instruments?tradable_only=true` and `.../instruments/<code>/conditions`.
- WebSocket (signed handshake) `/v1/server-events/accounts/<id>/ws/ticks`. Send `{"id","subscribe":{"event":"ticks","instruments":[...],"send-last-ticks-on-subscribe":true}}`. The app sends no ping.

### MT5 bridge (market/mt5.rs, core/mt5_feed.rs)

- Local server `http://127.0.0.1:8765` beside the MetaTrader 5 terminal. The server, mt5_bridge.py, is not in this repository; core/mt5_feed.rs links to it in the OpenBar repository on GitHub.
- Symbols `MT5:<terminal name>`, broker suffixes kept.
- `/candles?symbol&tf&count(max 5000)&to`, `/symbols`, `/symbol?name=`. Times are ms UTC.
- WebSocket `/ws/bars?symbol&tf` and `/ws/quotes?symbols=a,b`. Subscribed by URL, no app ping.
- Bid prices (last where there is no bid), tick volume. Frames M1 to MN1. Hours above 1 are built from H1 because the broker's day is not UTC's.

## Heatmap, lists, icons and other

### TradingView scanner (market/tvscan.rs, core/marketmap.rs, extended.rs)

- `POST https://scanner.tradingview.com/{america|china|hongkong|coin}/scan?label-product=heatmap-stock` (or `watchlist`), JSON body with `columns`, `sort`, `filter`, `range`, `options.lang=zh`. `Origin: https://www.tradingview.com`.
- Not a published API. Fallback: Eastmoney boards, or Binance tickers for coins. Board refreshed every 60 s.
- `BRK.B` there is `BRK-B` in the app. Hong Kong codes are padded to 5 digits. Stablecoins and wrapped coins are filtered by name.
- Extended hours: one request for the whole watchlist, `premarket_*` or `postmarket_*` columns. Skip `OTC:` rows.
- Logos `https://s3-symbol-logo.tradingview.com/<logoid>--big.svg`, 1 MiB max. A comment in core/marketmap.rs says they are not fetched or drawn.

### Symbol lists (market/usdir.rs, nsedir.rs, psx.rs, moex.rs, tadawul.rs, core/app_lists.rs)

- US: `https://www.nasdaqtrader.com/dynamic/SymDir/nasdaqtraded.txt` (pipe separated, about 1 MB). Drop test issues, warrants, units, rights, preferreds. Fewer than 1000 rows is rejected.
- India: `https://nsearchives.nseindia.com/content/equities/EQUITY_L.csv`. Same 1000 floor.
- Saudi: `https://stockanalysis.com/list/saudi-stock-exchange/__data.json` (SvelteKit flattened JSON). Send `User-Agent: OpenBar`: Cloudflare challenges `Mozilla/5.0`.
- PSX `/symbols`, MOEX TQBR list, OANDA and biquote lists as above.
- Europe, China futures, Bucharest, popular US and FX are built-in tables.

### Icons (market/icons.rs, gatecoins.rs, core/icons.rs)

- Binance: `https://www.binance.com/bapi/asset/v2/public/asset/asset/get-all-asset` (needs a proxy from mainland China).
- CoinMarketCap: `https://api.coinmarketcap.com/data-api/v3/map/all?listing_status=active`, images `https://s2.coinmarketcap.com/static/img/coins/64x64/<id>.png`. Best rank wins a shared code. Tokenized stocks are skipped.
- US stock logos: `https://financialmodelingprep.com/image-stock/<code>.png`.
- Gate tokenized stocks and leveraged tokens are identified from `/spot/currencies` and futures contracts.
- https only, 1 MiB max, 4 downloads at once, 30 s timeout.

### DefiLlama (core/stables.rs)

- `https://stablecoins.llama.fi/stablecoinchains`, `https://stablecoins.llama.fi/stablecoins?includePrices=true`, `https://api.llama.fi/overview/fees?excludeTotalDataChart=true&excludeTotalDataChartBreakdown=true&dataType=dailyRevenue`.
- 40 s timeout, 40 MiB limit, fresh 1 h, retry after 60 s on failure. Revenue may fail alone.

### Economic calendar (core/calendar.rs)

- `https://nfs.faireconomy.media/ff_calendar_thisweek.json`, this week only. `date` is RFC3339, `country` is the currency.
- `User-Agent: Mozilla/5.0 (RustBar)`, 12 s timeout, 4 MiB limit, fresh 30 min.

### Derived features that reuse feeds
- Rupiah compare (core/rupiah.rs): Binance depth of USDTIDR, USDCIDR, BTCIDR, ETHIDR (500 levels) and USDCUSDT, BTCUSDT, ETHUSDT (100), every 5 s. Fees are constants in the file.
- Outlook (core/outlook.rs): daily bars, 1000 a page, up to 4 pages, 4 markets at once, 40 s timeout.
- Screener (core/screener.rs): 120 bars a market, 4 at once, 12 s timeout.

### Script import (core/script_import.rs)

- Any http or https link the user pastes. `github.com/.../blob/...` becomes `raw.githubusercontent.com`. Gists use `https://api.github.com/gists/<id>`.
- Refuses loopback, private and link-local hosts, checked on each redirect (at most 5). 1 MiB max, 15 s timeout, `User-Agent: RustBar`.

### Telegram (crates/signalbot/src)

- `https://api.telegram.org/bot<token>/`, token read from a local file. Methods `getUpdates` (long poll, 5 s), `sendPhoto`, `sendMediaGroup`, `sendMessage`, `editMessageCaption`, `answerCallbackQuery`.
- Errors must not show the URL because it holds the token. Retry after 5 s.
- The scanner reads Binance `ETHUSDC.P` 5m bars (1500) shortly after each 5 min boundary.

### Alert webhooks (core/alerts.rs)

- POST to the user's URL. `application/json` if the message parses as a JSON object or array, else `text/plain`. 15 s timeout. Any 2xx is success.

## SEC (EDGAR) through Python (python/src/rustbar_edgar: guard.py, env.py; crates/edgar)

The protocol, data rules and client rules are in docs/edgar-contract.md.

- Hosts: `data.sec.gov`, `www.sec.gov`, `efts.sec.gov`, asked through the edgartools library.
- `www.sec.gov` and `efts.sec.gov` are not asked until the user sets an identity (name and e-mail) other than the default `RustBar Desktop`.
- One pace across processes, at most 5 requests a second. A 403 or 429 starts a cool-down per host, from 10 minutes, doubling.
- Read "Being a good client" in docs/edgar-contract.md before any request.

Analyst data is not part of the Python service. It is the Yahoo analyst source above, written in Rust.
