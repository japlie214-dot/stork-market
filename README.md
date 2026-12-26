<p align="center"><img src="assets/logo/stork-market-256.png" width="128" alt="Stork Market logo: a stork delivering a price candle"></p>

# Stork Market

A native desktop charting app in Rust, with company figures from SEC EDGAR
cleaned by a Python service built on [edgartools](https://github.com/dgunning/edgartools).

It is a port of [OpenBar](https://github.com/margbug01/OpenBar) (Go, MIT) with EDGAR added.

## What it does

- Live charts for crypto, US stocks and more, several to a window, with drawings, alerts and replay
- Order flow: order book, footprint, volume delta
- Range & risk: a price against its usual range, its expected move, and how often it really moved that far
- Stablecoins by chain: how much each holds, how that changes, what the chain earns, and whether each coin keeps its peg (DefiLlama)
- What rupiah buys: USDT, USDC, BTC and ETH ranked by what an amount gets after Tokocrypto's fees
- Pine Script indicators and strategies, with an editor
- Company pages: statements, ratios and a comparison of several companies. Point at a figure to see the
  filing it is from, what it was before a restatement, or why it is blank
- A second reading of the statements: the newest filings are read again by separate code, and the page says how
  many figures match
- The notes to a company's statements, with their tables, to read and search, back through older reports
- Bars kept for good: what a chart loads and, once a day while the app is open, the watchlist's, since sources
  forget them (Yahoo has minutes for a month). Settings › History shows them and switches it off
- What analysts expect of a US stock, from Yahoo Finance: price targets, ratings, and how forecasts moved
- Paper trading, by hand or by a strategy
- A local API and MCP server, for scripts and AI tools

## What it does not do yet

- **No trading on real accounts.** The exchange code is in `crates/trading`, but nothing in the app
  connects to it, and a test keeps it so. It has known faults: do not use it for real orders.
- Statements were checked against the filings themselves for 64 companies, foreign ones included: every figure
  found there was the same. The app's own check covers the newest three filings of a table; figures it worked out
  itself are only marked as calculated.
- Figures of earnings releases are read from the page's layout: check them before relying on one. The app says
  so when a later report states the same figure.
- History is kept only while the app is open. Not kept: options, order flow, news, bars in seconds.
- Made and used on Windows. Nobody has used it on Linux or macOS yet. This version is the reference for a
  rewrite on Ubuntu: see [docs/ubuntu.md](docs/ubuntu.md).

## Run

Needs Rust 1.90 or newer and [uv](https://docs.astral.sh/uv/).

```sh
cd python && uv sync --compile-bytecode && cd ..
cargo run --release -p rustbar
```

The SEC serves filing documents only to clients that name a contact: enter a name and e-mail under
Settings › Data source. Company figures and lists of filings work without it.

The project was called RustBar while it was made, and the program, its crates and its settings folder
still are.

## Parts

| Folder | What |
|---|---|
| `crates/app` | the window |
| `crates/core` | everything the app does without a screen |
| `crates/ui`, `crates/edgar-ui` | widgets and chart canvas; the EDGAR screens |
| `crates/market`, `pine`, `trading`, … | feeds, Pine Script, exchange accounts |
| `crates/edgar`, `python/` | the client and the EDGAR service |

- [HANDOVER.md](HANDOVER.md): where the project stands, what is left, and what is not obvious
- [docs/edgar-contract.md](docs/edgar-contract.md): what "cleaned" means, rule by rule
- [docs/app-design.md](docs/app-design.md): how the app is built
- [docs/pine-compatibility.md](docs/pine-compatibility.md): which Pine Script features work, kept true by a test
- [python/COVERAGE.md](python/COVERAGE.md): every SEC form and what serves it

## Test

```sh
cargo test --workspace
cd python && uv run pytest
```

## Licence

MIT, see [LICENSE](LICENSE). [licenses](licenses/README.md) names the work of others in it.

Nothing here is investment advice. Figures can be wrong: check them against the filing.
