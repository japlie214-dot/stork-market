# Review of `crates/trading` (Rust port of OpenBar's exchange order code)

Date: 2026-12-25. Review only: no source file was changed and no exchange was called.

**Verdict: do not connect live trading yet.** Findings 1 to 8 can each lose real money. Most are copied faithfully from the Go app, so several are live risks in OpenBar today, above all finding 1.

## How to read this

- Ranked by possible loss, largest first.
- **Confirmed: reading** means the code path was traced by eye. No finding was confirmed by a test. Proving most of them needs new tests, which a review may not add. The existing test run was started and stopped before it produced output.
- **Exchange assumption** marks a finding that also depends on how an exchange behaves. That behaviour comes from knowledge of the exchange's API documentation and was not checked against the exchange. Check it before fixing.
- Rust paths are under `C:\Projects\RustBar\crates\`; Go paths under `C:\Projects\OpenBar\work\`.
- The Rust app layer does not send orders yet (`core/src/real_trading.rs` has empty hooks), so "Go app" sequences show what happens if it is ported as written.

## Findings

### 1. A stop loss / take profit on the entry is silently never placed (Gate, Hyperliquid, Kraken Futures, Coinbase International)

- Rust: `trading/src/entry.rs:65-81, 132-134` returns `pending: true`, meaning "the entry was sent bare, the caller must protect it".
- Go: `trading/entry.go` (`exchangeAttachesEntryProtection`, same list); `real_trading.go:860-868` writes a protection record **only for Binance**; `real_trading.go:963` uses `Pending` only if that record exists. Nothing else reads it.
- Sequence: Gate perpetual, user (or a strategy with `strategy.exit`) buys with a stop at -2%. The entry fills. The app says the order was submitted. No stop is ever sent, no warning is shown (the dialog warning at `real_trading_view.go:1467` is Binance only). Price falls 30%; the position runs to liquidation.
- Go has the same fault: **yes, live today**. The crate reports `pending` correctly; the app contract is what fails.
- Confirmed: reading.

### 2. The real network transport follows redirects (Rust only)

- Rust: `net/src/real.rs:20-28` builds `reqwest::Client` with no redirect policy; reqwest 0.13.5 defaults to following 10. So the 3xx guards at `trading/src/client.rs:265-271` and `trading/src/exness.rs:103-110` never see a 3xx with the real transport. Stub tests cannot catch this.
- Go: `trading/client.go:120` disables redirects.
- Sequence: an exchange edge node, CDN or proxy answers an order POST with 307 to another host. reqwest sends the same body again to that host with the headers. On a cross-host hop it strips only `Authorization`, `Cookie`, `Proxy-Authorization` and `WWW-Authenticate`, so `X-MBX-APIKEY`, `OK-ACCESS-KEY`/`PASSPHRASE`/`SIGN`, `ACCESS-*`, `X-BAPI-*`, Gate `KEY`/`SIGN`, Kraken and Exness key headers go along. 301/302/303 turn the order POST into a GET whose answer is then read as the order's answer.
- Go has the same fault: no.
- Confirmed: reading, including reqwest's `redirect.rs` in the local cargo registry.

- **Fixed in RustBar 25 Dec, with a test:** signed requests use a client that follows no redirect.

### 3. Bybit percent sizing uses the instrument's maximum leverage, not the account's

- Rust: `trading/src/bybit.rs:254-271` reads `leverageFilter.maxLeverage` and reports it as the configured leverage. The test fixture at `bybit.rs:807` expects this.
- Go: `trading/bybit.go:417-443`; used at `strategy_runs.go:645-665` and `real_trading_view.go:65-95, 170-213`.
- Sequence: account set to 20x, no open position, size 10% of free funds. The app reads 100x. Order value is 10 x free funds instead of 2 x. Bybit accepts it (margin at 20x is 50% of funds). The position is 5 times what was asked.
- Go has the same fault: yes.
- Confirmed: reading.

- **Fixed in RustBar 25 Dec:** the set leverage is read off `/v5/position/list`; when it is not told, nothing is returned and sizing falls back to 1x. The ported test expected 100 (the fault) and was changed on purpose. That Bybit returns rows for a flat symbol is from its documentation and Go's own comment, not tried on an account.

### 4. Failures that may have executed are reported as definite rejections, so the next try places a second order

"Unknown outcome" is the error that tells the app not to resend. These cases return an ordinary rejection instead:

| Venue | Case | Rust | Go |
|---|---|---|---|
| Coinbase | any non-2xx on a write, including 500/502/504 and HTML gateway pages; oversized body | `trading/src/coinbase.rs:196-212` | `coinbase.go:155-167` |
| Exness | HTTP 5xx on a write (only transport errors are "unknown") | `exness.rs:263-271` | `exness.go:243-252` |
| Hyperliquid | 5xx with a JSON body | `hyperliquid.rs:265-267` | `hyperliquid.go:355-357` |
| Coinbase Intl | 5xx with a JSON `error` object | `coinbaseint.rs:255-264` | same design |
| Bybit, Binance | codes missing from the list: Bybit 10000, 10016, 170007, 170146, 170147; Binance -1006 (exchange assumption) | `client.rs:493-497` | `client.go:386` |
| Kraken spot | `EService` / internal error on HTTP 200 (exchange assumption) | `kraken.rs:205-217` | `kraken.go:135-150` |

- Sequence: a market buy reaches Coinbase, the gateway returns 502. The app shows "rejected". The user clicks again, or a strategy's next signal fires. A new client id is used, so the exchange cannot deduplicate. Twice the position.
- Related: on Hyperliquid any 2xx body without `status: "err"` (including `null` or `{}`) counts as success (`hyperliquid.rs:257-276`), so a stop can be reported accepted when nothing was confirmed.
- Go has the same fault: yes.
- Confirmed: reading.

- **Fixed in RustBar 25 Dec, with tests:** Coinbase, Exness and Hyperliquid report a server error (5xx) on a write, and an answer that says nothing, as unknown. Coinbase International was left as it is: the ported tests hold a coded error in a 5xx to be definite. Still open: the Bybit, Binance and Kraken codes, which rest on unverified exchange behaviour.

### 5. After an unknown outcome, the check says "the order did not happen" when it may have (Hyperliquid, Exness)

- Rust: Hyperliquid order rows carry the derived `0x...` cloid, never the app's `ob...` id (`hyperliquid.rs:574-589, 623`). Exness order rows carry no client id at all (`exness.rs:467-492`).
- Go: `hyperliquid.go:371-389, 507`; `exness.go:187-203`; the comparison is `o.ClientID == clientID` at `strategy_live.go:962-975`.
- Sequence: a strategy entry times out but fills. The app halts the run, queries, matches nothing, logs that the order "did not take effect", and resumes. The next entry signal adds a second position.
- Also: `close()` creates its client id inside the call (`client.rs:686-688, 732-749`), so the app cannot save it before sending. A crash mid-close leaves nothing to look up. The halted state is not kept across a restart (`strategy_runs.go:1226-1259`).
- Go has the same fault: yes.
- Confirmed: reading.

- **In RustBar since 25 Dec, with a test:** `Client::fate_of` answers Found, Absent or CannotTell (Hyperliquid by its derived id, Exness never Absent). The part that will run live trading must use it, and go on by itself only on Absent. The id made inside `close()` and the halt kept across a restart stay open.

### 6. When protection fails, the position is left open with no stop

- Rust: `client.rs:805-835` sends the stop, then the target, and only returns an error. Nothing in the crate closes the position. If the stop fails, the target is not attempted. Prices are not rounded to the exchange's price step anywhere except Hyperliquid, and `place` does not check quantity against step, minimum or notional.
- Go: `real_trading.go:1336-1350` marks the record `unknown_protection`; `1250-1264` then marks it `blocked` and only notifies. Auto stops are formatted at full float precision (`strategy_live.go:795-800`).
- Sequence: Binance, strategy stop computed as `61234.56789012`. The entry fills, the stop is refused for precision (exchange assumption) or because price already passed it. One notification; the position stays open and unprotected. The same happens if the app is closed or crashes before the fill, since only the running app places Binance stops.
- OKX, Bitget, Bybit: exits are attached to the entry and never verified afterwards (`EntryResult.protection` is empty).
- Go has the same fault: yes.
- Confirmed: reading.

### 7. "Demo" accounts on Coinbase, Kraken spot and Coinbase International trade live

- Rust: `client.rs:235-241` has one host for these and ignores `demo`; `Config::validate` (`types.rs:438-504`) accepts it. OKX and Bitget correctly use demo headers on the live host.
- Go: same hosts; `trading_view.go:1230-1239` offers the demo switch for every exchange.
- Sequence: a user picks demo on Coinbase with their key, to try the strategy bot. Every order is real.
- Go has the same fault: yes.
- Confirmed: reading.

- **Fixed in RustBar 25 Dec, with a test:** `Config::validate` refuses `demo` on these three. The account dialog, once ported, should not offer the switch there.

### 8. Hyperliquid: one failed lookup makes an agent wallet look empty until restart

- Rust: `hyperliquid.rs:182-197` stores the key's own address as the account even when the `userRole` request failed. The comment says nothing is cached until the answer is in; a failed request still caches.
- Go: `hyperliquid.go:216-235`.
- Sequence: first request drops. For the client's life, balances, positions and orders are read from the agent address and come back empty. An exit signal finds "no position" and does not close; existing stops are invisible; the user may open again.
- Go has the same fault: yes.
- Confirmed: reading.

### 9. Coinbase International converts sizes wrongly

- Rust: `coinbaseint.rs:278-307` (protect uses it at `573-580`).
- Go: `coinbaseint.go:186-232`.
- Sequences:
  - Linear symbol, quantity unit `quote`: the quote number is returned as **base coins** when no price is available, and linear means `_USDC-` only. "10" USD becomes 10 BTC. The Go app never sends `quote` on a perpetual, so only a new caller reaches this.
  - Inverse symbol (USD-sized): the base size is converted at the **trigger** price. Long 0.01 BTC entered at 100,000 (1,000 USD) with a stop at 80,000 sends 800 USD, leaving 200 USD unprotected. If the price lookup fails on a close, the BTC number is sent as USD and almost nothing closes, reported as success. Amounts are not rounded to the contract size.
- Go has the same fault: yes.
- Confirmed: reading.

### 10. Bybit: "isolated" is ignored (exchange assumption)

- Rust: `bybit.rs:176-180` puts `marginMode` in the order; v5 order create has no such field. `bybit.rs:119` reads `marginMode` from positions, so they show as cross.
- Go: `bybit.go:335, 281`.
- Sequence: user selects isolated to cap the loss at the margin. The account is in cross mode; the whole balance backs the position.
- Go has the same fault: yes.
- Confirmed: reading.

### 11. Gate: a cancel can name no order, and a failed stop query looks like "no stops"

- Rust: `gate.rs:228-247` guards an empty id only for spot. An algo order with only a client id produces `DELETE .../price_orders/`; `gate.rs:82-85` drops errors from the `price_orders` query.
- Go: `gate.go:388-412`, `gate.go:228`.
- Sequence: if Gate routes the trailing-slash path to "cancel all price orders" (exchange assumption), every stop on the account is removed and success is returned. Ids from Gate normally exist, so this needs a caller building the order from a client id. Separately: the stop query fails, the list looks complete and empty, and a replace leaves the old stops live.
- Go has the same fault: yes.
- Confirmed: reading.

### 12. Exness: `reduce_only` is ignored

- Rust: `exness.rs:303-318` sends only instrument, side and volume.
- Go: `exness.go:295-314`.
- Sequence: a caller reduces a long with a reduce-only sell. A new short opens beside it. The current Go UI closes through `close`, so only a new caller reaches this.
- Also: an operation still `pending` after the wait is returned as success (`exness.rs:272-299`); it can still be rejected, including a stop.
- Go has the same fault: yes.
- Confirmed: reading.

### 13. Closing does not remove the position's stops

- Rust: `client.rs:732-749`.
- Go: `real_trading.go:908-911`. The strategy path only pauses while old stops remain (`strategy_live.go:520-529`); the manual path does nothing.
- Sequence: close a long by hand; its reduce-only stop stays. Later open a new long in the same symbol; the old stop closes it at the old level. Whether a venue expires such orders itself differs (exchange assumption).
- Go has the same fault: yes.
- Confirmed: reading.

### 14. Lists are not paged

- Rust: Bybit positions and open orders take the default page of 20 (`bybit.rs:69, 105-111`); Bybit history asks 100 where the maximum is 50 (exchange assumption); OKX, Bitget and Coinbase stop at one page. Only Bitget unified regular orders follow the cursor.
- Sequence: the 21st Bybit position reads as "no longer open" and cannot be closed; stops past the page are missed by replace and cancel.
- Go has the same fault: yes.
- Confirmed: reading.

### 15. Partial fills are reported as the full amount

- Rust: `place` returns the requested amount. Hyperliquid ignores the filled size and prices market orders 0.1% through the book, so a close or stop can fill partly and report success. Gate treats a cancelled order with a partial fill as accepted in full.
- Sequence: a close fills half; the strategy believes it is flat until the next position read.
- Go has the same fault: yes.
- Confirmed: reading.

### 16. Hyperliquid coins with lower-case letters cannot be closed from the app

- Rust: `hyperliquid.rs:551-569` upper-cases the name, so `kPEPE` and `kSHIB` are not found.
- Go: same. Sequence: a position opened on the website shows here but close and protect fail.
- Confirmed: reading.

### 17. Smaller items

- No handling of HTTP 429/418 or `Retry-After` on any venue; exits can fail during a burst. Go same.
- Lot sizes and contract sizes are a fixed table in `spec*.rs`; a changed OKX or Gate contract size mis-sizes by that factor. Go same.
- `spec.rs:378-405` `percent_amount` has no guard for price 0 and can return a result with no error. Go same; today's callers check the price first.
- Several Rust order queries return only an error where Go also returns the rows already fetched (for example `binance.rs:134`). Port callers accordingly.
- Secrets: debug output hides keys. The Coinbase place rejection message is not passed through `redact` (`coinbase.rs:274-286`; Go same). Keys stay in plain text if the vault refuses, and Windows gets no file permission restriction (`store.rs:181-186, 208-211`; Go `store.go` not compared).
- No panic on exchange answers was found beyond a theoretical stack overflow on extremely deep JSON (`client.rs:118-139`).

## Before live trading is connected

### What Go does, and the Rust app should keep

- A confirmation dialog per manual order by default; the user can switch it off per action or altogether (`real_trading.go:729-748`).
- Automatic orders are **never** confirmed one by one. Starting a run is the only consent; runs come back stopped after a restart.
- One write at a time; no automatic resend; 12-second freshness limit on account data before an entry.
- A record saved before sending protected Binance entries; if it cannot be saved, the order is not sent.
- A strategy run halts on an unknown outcome until the exchange can be queried.

### What Go has for limits, kill switch and dry run

- Limits: only "maximum entries per run", default unlimited. Default size is 50% of free funds times leverage. No maximum order value, position size, daily loss or price check.
- Kill switch: "stop" disarms all runs; closing the live toolbar blocks further automatic orders. Neither cancels orders nor closes positions; a write already sent finishes.
- Dry run: none. Only the demo switch, which finding 7 shows is not reliable.

### Must exist before connecting (required, mostly beyond Go)

1. Redirects disabled in the real transport, with a test that goes through that transport (finding 2).
2. A saved protection record and guardian for **every** venue that returns `pending`, not only Binance (finding 1). Until then, refuse entry stops on those venues.
3. The app sets the client id and saves it before every write, including close and cancel. The crate needs a way to pass one to `close`.
4. Unknown-outcome check that works per venue (finding 5), survives restart, and stays halted when it cannot tell. Fix finding 4 first.
5. A decided rule for failed protection: close the position, or a blocking alarm that cannot be missed. Round prices to the price step before sending.
6. Never drop or time out a write future from outside; a dropped call loses the answer.
7. Confirmation on by default, plus an explicit confirmation to arm a strategy that states account, live or demo, and size.
8. Hard limits checked in one place for manual and automatic orders: value per order, total position, orders per minute, daily loss, maximum price age. Default entry limit above zero.
9. One kill switch checked immediately before every entry, kept across restart, with a separate "cancel orders and close positions" action. Exits stay allowed.
10. A dry-run transport that logs signed requests with secrets removed and refuses all writes. Refuse `demo` on venues without a demo.
11. Block Bybit percent sizing (finding 3), Hyperliquid caching (finding 8) and Coinbase International quote sizing (finding 9) until fixed.
12. One trial per venue on a demo account or the smallest possible size, checking the exchange assumptions above.

## Coverage

**Exchange adapters read fully (Rust and Go):** Binance, OKX, Bitget classic and unified, Bybit, Gate, Hyperliquid, Coinbase Advanced, Kraken spot, Kraken Futures, Coinbase International, Exness.

**Rust read fully:** `client.rs`, `lib.rs`, `types.rs`, `entry.rs`, `leverage.rs`, `position_mode.rs`, `spec*.rs`, `store.rs`, `profiles.rs`, `quote.rs`, `coinbase_key.rs`, `hyperliquid_sign.rs`, every adapter, `Cargo.toml`, `net/src/lib.rs`, `net/src/real.rs`.

**Rust not read:** `tests.rs`, `hyperliquid/tests.rs` (test names only), `testutil.rs` (searched only). `crates/exness` only the request and signing section (lines 125-304).

**Go `trading/` not read:** `store.go`, `profiles.go`, `quote.go`, `coinbase_key.go`.

**Go app files read only in part:** `real_trading.go` (from line 150), `real_trading_view.go`, `strategy_live.go`, `strategy_runs.go`, `trading_view.go` (the order, sizing, confirmation, protection and recovery sections; not the drawing code). Their tests were not read.
