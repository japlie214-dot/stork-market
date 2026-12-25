<p align="center"><img src="assets/logo/stork-market-256.png" width="128" alt="Stork Market logo: a stork delivering a price candle"></p>

# Stork Market

A native desktop charting app in Rust, with company figures from SEC EDGAR
cleaned by a Python service built on [edgartools](https://github.com/dgunning/edgartools).

It is a port of [OpenBar](https://github.com/margbug01/OpenBar) (Go, MIT) with EDGAR added.

## What it does

- Live charts for crypto, US stocks and more, several to a window, with drawings, alerts and replay
- Order flow: order book, footprint, volume delta
- Pine Script indicators and strategies, with an editor
- Company pages: statements, ratios and a comparison of several companies. Point at a figure to see the
  filing it is from, what it was before a restatement, or why it is blank
- The notes to a company's statements, with their tables, to read and search
- What analysts expect of a US stock, from Yahoo Finance: price targets, ratings, and how forecasts moved
- Paper trading, by hand or by a strategy
- A local API and MCP server, for scripts and AI tools

## What it does not do yet

- **No trading on real accounts.** The exchange code is in `crates/trading`, but nothing in the app
  connects to it, and a test keeps it so. It has known faults: do not use it for real orders.
- Statements and notes were compared with the filings themselves for 44 companies, 17 of them foreign.
  Figures of earnings releases are read from the page's layout: check them before relying on one.
- Built and used on Windows only. macOS and Linux have never been tried.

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

- [docs/edgar-contract.md](docs/edgar-contract.md): what "cleaned" means, rule by rule
- [docs/app-design.md](docs/app-design.md): how the app is built
- [python/COVERAGE.md](python/COVERAGE.md): every SEC form and what serves it

## Test

```sh
cargo test --workspace
cd python && uv run pytest
```

## Licence

MIT, see [LICENSE](LICENSE). [licenses](licenses/README.md) names the work of others in it.

Nothing here is investment advice. Figures can be wrong: check them against the filing.
