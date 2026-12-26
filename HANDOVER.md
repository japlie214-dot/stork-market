# Handover, 26 December 2026

Where Stork Market stands, what is left, and what to know before changing it.
[README.md](README.md) says what the app does and how to run it.

This version is kept as the reference for a rewrite on Ubuntu. **Start with [docs/ubuntu.md](docs/ubuntu.md)**: what
to keep, what to write anew, and in which order.

## State

- Everything asked for so far is built. The last addition is Tools › Range & risk, Stablecoins and What rupiah buys.
- Tests, 25 and 26 December: Rust 1,509 passed, 0 failed; Python 522 passed, 4 skipped. All of them run offline.
- Statements were read a second time by separate code for 64 companies, about 23,400 figures: none differed.
- Made and used on Windows. No installer, no updater and no release on GitHub.
- On Ubuntu it builds, and all tests passed at the first try: Rust 1,507, Python the same as on Windows.
  `.github/workflows/ubuntu.yml` does that after each push. Nobody has used it on a Linux desktop yet.

## Left to do

Most useful first.

### Seen by tests only, never in the real app
- Getting back an unsaved script, and script alerts on another market than the chart's
- Liquidations, funding and dealer gamma with real data: Binance futures and Deribit could not be reached from
  the network this was made on, so the screens were only tried with made-up numbers
- Spot against futures; absorption and iceberg marks; Twelve Data, which was never connected
- A power cut or a slow sync folder while settings are saved

### Known gaps
- **SEC figures.** Most quarterly debt of Oracle and the junior debt of MetLife are blank. A few old years do not
  add up and are flagged on the page: Walmart's cash 2021 and 2022, MetLife's revenue 2014, Broadcom 2017, and
  cash changes that miss by the exchange-rate line. MetLife, JPMorgan and Realty Income report no capital
  spending of their own, and the app says so.
- **Stablecoins.** DefiLlama's revenue for Ethereum and Solana was far below another table it was compared with.
  Nobody has found out why. Do not rely on that column until somebody has.
- **What rupiah buys.** Tokocrypto's standard fees of 18 June 2026 are fixed in `crates/core/src/rupiah.rs`
  (`FEE_RUPIAH`, `FEE_USDT`). They do not update by themselves, and lower VIP rates are not offered.
- **History.** Bars are collected only while the app is open. Options, order flow, news and bars in seconds are
  not kept.
- **Session VWAP** on a busy pair takes minutes, because it pages in a day of trades. Bars carry no traded value,
  so a quick line would be an estimate.
- **Pine.** `s := s + s` in a loop eats memory without a limit.
- **Disk.** The SEC download cache of edgartools is never emptied.
- **Smaller parts of OpenBar that are missing** are marked in the code: search for `PORT-GAP`. About 450 of
  OpenBar's 2,767 texts are unused here, most of them about real trading and the updater.
  `python tools/ui_texts.py <OpenBar/work>` lists them.

### Real trading: do not connect it yet
`crates/trading` holds exchange code that nothing in the app uses, and `crates/core/tests/no_real_orders.rs` fails
if that changes. [A review](docs/trading-review.md) found faults in it that can lose money, and most are still open. Before it is connected
it needs at least:

1. Every reported fault repaired, with a test
2. An order's id saved before the order is sent, and a check for "did it happen?" that can answer "cannot tell"
3. A rule for a stop that could not be placed: close the position, or an alarm nobody can miss
4. Limits checked in one place: value of an order, total position, orders a minute, loss a day
5. One kill switch that survives a restart, and a dry run that refuses to send
6. A trial at each exchange on a demo account

## Things that are not obvious

- **Python is not inside the exe.** Company pages need `python/.venv` beside the project, made with
  `cd python && uv sync --compile-bytecode`. A copied exe alone has charts but no SEC figures.
- **Two names.** The product is Stork Market. The program, the crates and the settings folder
  (`%APPDATA%\RustBar`) still say RustBar; renaming the folder would lose everyone's settings.
- **SEC contact.** The SEC serves filing documents only to a client that names a real person. It comes from
  Settings › Data source. Never put one in the code, a test or a commit, and never invent one.
- **Text.** Screen text is keyed by its Chinese original: `t("设置")`, or `tf!("%d分", n)` with Go's `%` rules. Every
  new one needs its English in `crates/lang/src/en*.rs`; a test fails without it.
- **Time zones in tests.** The computer's own zone must not matter. One test passed only because the
  computer was on Indian time, and failed the day it was not. Set `set.chart.zone` in a test that reads times.
- **Network.** Only through `rb_net::Http`, passed in, so that tests can replace it. No test may reach a real host;
  a live check is `#[ignore]`d and its name starts with `live_`.
- **Locks.** `parking_lot` locks cannot be taken twice by one thread: the app freezes. `set_collected` in
  `bar_history.rs` did that once.
- **No advice.** Range & risk says "below usual" or "above usual", never buy or sell. That is on purpose.

## Trying a change in the real app

These switches keep a trial away from your own settings and data. Set the first two together:

| Variable | What it does |
|---|---|
| `RUSTBAR_HOME` | Folder for settings and saved data |
| `RUSTBAR_EDGAR_DIR` | Folder for the SEC data |
| `RUSTBAR_OPEN` | With `--shot`, opens a screen at the start: `company`, `strategy`, `api`, `tree` or `tabs` |
| `RUSTBAR_CLICK` | With `--shot`, clicks before the picture, one a second: `x,y`; `r:x,y` right; `2:x,y` double; `s:x,y,n` scroll; `t:words` type; `k:enter` key. Joined by `;` |
| `RUSTBAR_PYTHON` | Another Python for the SEC service |

`rustbar.exe --shot picture.png 1400 860 20` opens the window, does the clicks, saves a picture after 20 seconds and
closes. Clicks count in window points: pixels of the picture divided by the screen's scale.

Tests that write files need `TEMP` to be a folder they may write to. If the disk or the time is short,
`cargo test -p rb-edgar-ui -p rb-ui -p rb-lang` is the quick part.

## Older working notes

Written while the port was made, and kept as they were. Where they differ from this page, this page is newer.

- [docs/trading-review.md](docs/trading-review.md): every fault found in the order code, with where and what follows
- [docs/parity-status.md](docs/parity-status.md): which parts were tried in the real app, and how
- [PORTING.md](PORTING.md): how the Go code was turned into Rust

Git leaves out the helper scripts in `scratch/` and the built program in `outputs/`. Some notes name them. Nothing in
the project needs them to build or to pass its tests.
