# RustBar's app: how the Go root package maps to Rust

The Go root package is one `application` struct with 110 files of methods.
Here it is two crates:

- `rb-core`: `Model`, everything that can be true or done without a screen:
  settings, feeds, bars, indicators, drawings, alerts, replay, paper and real
  trading, strategies, caches, the local API, EDGAR state. No egui.
- `rustbar` (crates/app): `App { m: Model, … }`, painting, widgets, menus,
  dialogs, pointer and keys, with egui/eframe 0.38 (glow). `App` derefs to
  `Model`, so `a.foo()` reads as it did in Go.

A Go file with both halves (as `replay.go`) becomes `core/src/replay.rs` and
`app/src/replay.rs`. UI-only state (which menu is open, text being typed) lives
in the app crate's structs; whatever is saved, tested without a window, or
touched by background work lives in core.

## Model

- One owner, one thread. Background work never touches it: it sends
  `Box<dyn FnOnce(&mut Model) + Send>` through `model.post` (Go's `a.post`), and
  the frame runs them (`model.drain()`), after which the UI repaints. `Post` is
  Clone + Send; the app installs a waker (`egui::Context::request_repaint`).
- `model.spawn(future)` starts tokio work and returns a `Task` that aborts on
  drop (Go's cancel). In tests the spawner drops the future, as Go's testApp
  does; `Model::test()` is `testApp()`: offline HTTP, 600 fake BTCUSDT 1h bars,
  the same quotes and infos. Clocks go through `model.now()` so tests can set it.
- Cells: `tabs: Vec<Tab>`, each with `cells: Vec<Cell>` that have a stable
  `CellId`. Go's embedded `*cell` is `model.cur: CellId` with `c()` / `c_mut()`;
  `on(id, |m| …)` works on another cell and puts `cur` back as Go's does.
  `cells()` are the shown tab's.
- Bars are `Arc<Vec<Bar>>`: a shared feed merges into its page once and hands
  the `Arc` to every cell on it.
- Answers for an earlier symbol or interval carry the cell's `gen` and are
  dropped, as in Go.
- Effects that leave the window (notify, clipboard, file dialogs, open a link)
  are a `Host` trait object with a recording fake for tests.
- Settings: same JSON names as OpenBar's `settings.json`. RustBar's own folder is
  `%APPDATA%\RustBar` (macOS and Linux likewise), `RUSTBAR_HOME` overrides it
  for tests and trials. On first run it offers to copy OpenBar's settings (not
  its API keys); it never writes to OpenBar's folder. API credentials are in
  RustBar's own vault entries. The self-updater is not ported: its key and feed
  are OpenBar's, and it would replace RustBar with OpenBar.
- The local HTTP API and MCP listen on 127.0.0.1 only, off by default, same
  checks as Go; default port 19837 so both apps can run.

## App

- `kit/` holds the look: palette and theme (`draw.go`), fonts (Segoe UI /
  system, with a Chinese fallback found on the machine; digits tabular), SVG
  icons by the same bodies as Go tinted at draw time, and widgets: button, icon
  button, primary button, checkbox, segmented, select, number and text field,
  tabs, tooltip, popover, menu, dialog (scrim, Esc, focus kept inside), table
  with sortable headers, toast, scroll area. Nobody styles by hand what the kit
  has. Every control has an accessible name equal to Go's label or tooltip, as
  the ported tests find controls by it (egui_kittest + AccessKit).
- `Canvas` wraps `egui::Painter` for the chart: crisp pixel snapping, dashes,
  long polylines, gradient fills, text at start/center/end with cached layout,
  clipping per pane. Chart painting reads the model and changes nothing.
- Immediate mode replaces MyGo's signals: a frame rebuilds from the model, so
  signals, watches and revisions are not ported. Heavy work (indicators,
  layouts, text) is cached by revision; an idle window does not repaint; a tick
  repaints once. Target: 3,000 bars with 10 indicators under 4 ms a frame.
- Snapshots use the viewport screenshot command, cropped to the chart.

## EDGAR in the app (new)

For US-listed symbols (`US:…`), and any filer found by name:

- **Company window** (top-bar button and `Alt+F`): header (name, ticker, CIK,
  sector, fiscal year end, latest filing), then a left list: Overview, Income,
  Balance sheet, Cash flow, Ratios, Segments, Earnings, Filings, Insiders,
  Institutions, Large holders, Governance, Offerings, and by filer type Fund,
  BDC, ABS. Tables put periods across and lines down, newest first, annual /
  quarterly / trailing switch, change against a year before, a small chart of
  the selected line, and Copy / CSV. A cell's tooltip names its filing (click
  opens it at sec.gov) and what cleaning did. Failed checks and warnings show as
  one quiet line, never hidden. Loading, empty, offline and "not an SEC filer"
  states are designed, not blank.
- **On the chart**: earnings, filing and insider marks along the time axis
  (toggle), and indicator kinds that draw fundamentals under or over price:
  revenue, EPS, net income, free cash flow, margins, shares, debt, P/E, P/S, P/B,
  EV/EBITDA, dividend yield; stepped at the date each figure became public.
- **Institutions**: search any 13F filer, see its holdings and changes, open a
  holding's chart with a click.
- **Current filings and full-text search** window, filtered by form and watchlist.
- **Screener**: fundamental columns beside the technical ones.
- **Local API / MCP**: `GET /api/edgar/{method}` passes contract methods through.
- **Settings › Data source**: name and e-mail the SEC asks clients to send,
  cache size, state of the Python service.
