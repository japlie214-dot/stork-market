# Stork Market (rustbar): formats at the edges
This document was written from the code. Where it and the code differ, the code is right. Live order placing (`crates/trading`) is left out.

## 1. Where files live
Source: `crates/core/src/folders.rs`, `python/src/rustbar_edgar/env.py`.

| Folder | Windows | Linux | macOS |
|---|---|---|---|
| config | `%APPDATA%\RustBar` | `$XDG_CONFIG_HOME/RustBar`, else `~/.config/RustBar` | `~/Library/Application Support/RustBar` |
| cache | `%LOCALAPPDATA%\RustBar` | `$XDG_CACHE_HOME/RustBar`, else `~/.cache/RustBar` | `~/Library/Caches/RustBar` |
| SEC data | `%LOCALAPPDATA%\RustBar\edgar` | `$XDG_CACHE_HOME/rustbar/edgar`, else `~/.cache/rustbar/edgar` | `~/Library/Caches/RustBar/edgar` |

Switches. An empty value counts as unset.

- `RUSTBAR_HOME`: the config folder becomes `$RUSTBAR_HOME`. The cache becomes `$RUSTBAR_HOME/cache`.
- `RUSTBAR_EDGAR_DIR`: the SEC data folder. Failing that, `EDGAR_LOCAL_DATA_DIR` is used.
- `RUSTBAR_HOME` does not move the SEC data folder.
- On Linux the SEC data folder uses lowercase `rustbar`. The other two use `RustBar`.

OpenBar's config folder (`OpenBar`, or the older `Candle`, under the same base) is only read.

### Config folder
| Path | Written by | Content |
|---|---|---|
| `settings.json` | `core/src/settings.rs` | All settings, drawings, chart notes, alerts, paper account (section 2) |
| `settings.json.tmp`, `settings.json.damaged` | same | Short lived during a save; copy of a file that did not fully read |
| `OpenBar-backup.json` | `core/src/bundle.rs` | The setup as it was, before a bundle replaced it |
| `indicators/*.pine` | `custom.rs`, `mcp_scripts.rs`, `share.rs`, `bundle.rs`, `import_openbar.rs` | The user's Pine scripts |
| `indicators/README.md` | `custom.rs` | Help text, rewritten when its first line differs |
| `indicators/_status.json` | `custom.rs` | Compile state of each script |
| `indicators/backup/<name> <yyyymmdd-HHMMSS.ffffff>.pine` | `mcp_scripts.rs` | Version before an MCP save |
| `history/` | `bar_history.rs` | Bars kept for good (section 3) |
| `analysts/<TICKER>.json` | `analysts.rs` | What analysts expected, over time |
| `trading/auto-orders.json`, `auto-webhooks.json`, `auto-orders-archive/auto-orders-<date>.json` | `strategy_journal.rs` and the strategy code | Records of automatic strategy runs (on paper only), webhook pushes (newest 200), older records |
| `credentials.json` | `crates/secret/src/dpapi.rs` | Windows only (section 4) |
| `language` | `app/src/settings_view.rs` | Chosen language tag. Empty means the system's |
| `window.json` | `app/src/window_place.rs` | `{x,y,w,h,scale,maximized}` |
| `instance.lock`, `instance.port` | `app/src/window_place.rs` | One running copy per folder. A second start raises the window through the loopback port |

`_status.json` is `{"updated": RFC3339, "files": {"<name>.pine": {key, title, ok, error?, overlay, inputs?, plots?, warnings?, on_chart}}}`.
The script folder is read every 1.5 seconds. Names starting with `.` and subfolders are skipped. A script's key is `pine:<file name without extension>` (`core/src/custom.rs`).
Journals are pretty JSON arrays, written to a temp file, synced and renamed (mode 0600 on Unix). A journal that does not read, or is over 2 MiB, is never written over.

### Cache folder
All of it can be fetched again. Sources: `icons.rs`, `market_cache.rs`, `app_lists.rs`, `marketmap.rs`, `footprint_cache.rs`, `kline_cache*.rs` in `crates/core/src`.

| Path | Content |
|---|---|
| `klines/` | Bar cache and `policy.json` (section 3) |
| `icons/<name>-<8 hex>` | Coin icon bytes. The hex is a 32-bit FNV-1a of the icon's URL |
| `icons-v3.json` | Map of coin to icon URL (`icons.json` is an older one, read only) |
| `gate.json` | Gate's coin and perpetual information |
| `us-symbols.txt`, `nse-symbols.csv`, `psx-symbols.json`, `moex-symbols.json`, `tadawul-symbols.json` | Stock lists as fetched |
| `biquote-symbols.json`, `oanda-symbols-<account>.json` | Forex lists as fetched |
| `symbol-info.json` | `{cache, at, list}`: price steps and names |
| `search-all.json`, `search-perps.json`, `search-others.json` | `{cache, list}`: ticker lists for the search |
| `market-map-<board>.json` | Last market map snapshot |
| `footprint-<symbol>-<interval ms>-<step>.json` | `{v, step, ivMs, from, to, bars}`: closed footprint bars |

The daily trade archive download uses the system temp folder (`crates/market/src/archive.rs`).

### SEC data folder
Source: `python/src/rustbar_edgar/env.py`, `cache.py`, `guard.py`.
- `results.sqlite`: table `results(key TEXT PRIMARY KEY, value BLOB, size INTEGER, stored REAL, expires REAL)`. `value` is zlib-compressed JSON. It is capped near 512 MiB. A damaged one is rebuilt.
- `cache/`: edgartools' own HTTP cache.
- `sec-pace` with `sec-pace.lock`: time of the last request, shared by all processes.
- `sec-cooldown.json` with `sec-cooldown.json.lock`: back-off per host after a refusal.
- `rate-limit`: optional, read only. A number that slows every process sharing the folder.

## 2. settings.json
Source: `crates/core/src/settings.rs` and the types it uses in `crates/core/src`.

### Reading and writing
- Pretty-printed JSON. Names are OpenBar's, so an OpenBar file loads.
- The file is laid over the defaults. Objects merge. Arrays and other values replace.
- `null` keeps the default, except that it empties a list.
- Unknown fields are ignored on read and lost at the next save.
- A value of the wrong type keeps its default. Its neighbors are still read.
- If anything did not read, the whole original is first copied to `settings.json.damaged`.
- A missing or empty file gives the defaults.
- Saving: create the folder (0700), write `settings.json.tmp` (0600), `fsync`, rename over the file. A failed rename is retried after 10, 20, 40 and 80 ms. The folder itself is not synced.
  The app tries a failed save again after 5 seconds (`app.rs`). Modes apply on Unix only.
- Each save also writes top-level `Symbol`, `Interval` and `Indicators` (the active chart), for old versions.
- On load, a file with no `Charts` is built from those three.
- A legacy `"Unadjusted": true` with no `Adjustment` means `"raw"`.

On load, values are also repaired. At most 8 charts. A bad interval becomes `1h`. An empty symbol becomes `BTCUSDT`. `Active` and `Tab` are clamped. Bar positions are clamped to 0..1.
Drawings of unknown kind or wrong point count are dropped. Invalid alerts and empty notes are dropped. `KlineCacheMB` outside 1..1024 becomes 10. A port outside 1..65535 (other than 0) becomes 19837.

### Fields
`*` means the field is left out of the file when it is empty, false or zero. A default not given is empty, false or zero.

| JSON name | Type | Default | Meaning |
|---|---|---|---|
| `Layout`*, `Charts`, `Active`, `Sync` | string, [Chart], int, {Symbol, Interval, Crosshair, Time: bool} | one `BTCUSDT` `1h` chart, crosshair synced | The shown tab: layout (empty is one chart), charts, active chart, what they share |
| `Tabs`*, `Tab`*, `Splits`* | [{Layout*, Charts, Active, Sync, Splits*}], int, map to [[float] or null] | | Chart area tabs (none: the row above is the one tab), shown tab, dragged part sizes per layout |
| `Watch` | [string] | BTCUSDT ETHUSDT SOLUSDT BNBUSDT XRPUSDT DOGEUSDT SUIUSDT ADAUSDT | Watchlist by market |
| `WatchDecks`* | [{Name, Groups*: [{Name, Symbols*}], Folded*}] | | User's own lists |
| `ActiveDeck`*, `Sections`*, `Folded`*, `Flags`*, `FlagFilter`* | string, [string], [string], map symbol to string, string | | Shown list (empty is by market), section order, folded sections, colored flags, filter (empty, `any`, a flag) |
| `WatchSort`*, `WatchCols`* | {Col*, Desc*}, [{Key, Hidden*, W*}] | | Watchlist sort and number columns |
| `Chart` | Style | see below | Chart appearance |
| `Drawings` | map symbol to [Drawing] | | Drawings per market |
| `DrawColors`*, `DrawDefaults`* | [color], map kind to Drawing | | Saved colors, how each tool draws |
| `Magnet`, `StrongMagnet`*, `SnapIndicators`* | bool | Magnet true | Snap drawing points to prices, strongly, and to overlay values |
| `HideDrawings`*, `LockDrawings`*, `StayDrawing`* | bool | | Hide all, lock all, keep the tool after drawing |
| `DrawTools`* | bool | | Show the tool column |
| `TextTool`*, `BrushTool`*, `ShapeTool`*, `FibTool`*, `LineTool`*, `ProjTool`* | string | | Tool picked in each group |
| `FavTools` | [string] | trend hline rect fib long short | Favorite drawing tools |
| `FavBar`, `FavTop` | bool | true, false | Show the favorites bar, dock it in the top bar |
| `FavX`, `FavY` | float | 1.0, 0.01 | Favorites bar position, 0..1 |
| `DrawBarX/Y`, `PaperBarX/Y`, `ReplayBarX/Y`, `ReplaySpeed`* | float | 0.5/0, 0.5/1, 0.5/1, 0 | Floating bar positions, replay speed (0 acts as 1) |
| `AutoUpdate` | bool | true | Check for a new version now and then. The app does not update itself |
| `KlineCacheMB` | int | 10 | Size limit of each cache `data.json`, MiB |
| `NoHistory`* | bool | | Do not keep bars for good |
| `FuturesRTH`*, `StocksETH`* | bool | | Futures intraday in regular hours only, US stocks with extended hours |
| `Adjustment`*, `AShareSource`* | string | `""`, `""` | Price adjustment (`""` forward, `hfq`, `raw`), A-share source (`""` auto, `eastmoney`, `tencent`, `tdx`) |
| `TqUser`*, `TqPass`*, `TqPassIn`* | string | | TqSdk account for China futures (section 4) |
| `TwelveData`* | {Key*: string, First*: bool} | | User's Twelve Data key |
| `Oanda` | {Token*, Account*: string, Live*: bool} | | OANDA account for quotes |
| `SecContact`* | {Name*, Email*} | | Sent to the SEC as identity. Never filled by the app |
| `EdgarMarksOff`*, `AnalystLines`* | bool | | Hide SEC event marks, draw analyst targets |
| `SearchKind`*, `SearchExchange`* | string | | Symbol search filters |
| `Screener`*, `Rupiah`*, `Outlook`*, `Market`* | {Interval*, Filter*, SortCol*, SortDesc*}, {Amount*}, {Days*, Years*, List*, Lines*}, {Board, Size, List, Move, PE, Turn, SortCol, SortAsc} | | Choices of the screener, rupiah, outlook and market map views |
| `OrderBook`*, `GEX`*, `NotesAll`*, `AlertsEvery`* | bool | | Order book panel, options gamma panel, list notes or alerts of every market |
| `Keys`* | map command to key | | Rebound keys |
| `Templates`*, `Workspaces`*, `Workspace`* | [{Name, Indicators}], [{Name, Layout*, Charts, Active, Sync, Splits*}], string | | Indicator sets, saved layouts, the last one used |
| `FavIntervals`, `CustomIntervals`*, `FavKinds`* | [string] | 1m 5m 15m 1h 4h 1d 1w | Bar sizes in the top bar, own bar sizes, starred indicators |
| `Alerts`*, `Notes`* | [Alert], map symbol to [Note] | | Price alerts, chart notes |
| `LocalAPI`*, `LocalAPIPort`*, `LocalAPIKey`*, `AIScripts`* | bool, int, string, bool | off, 0 (acts as 19837), made when needed, off | Local API, its port, key for MCP script tools, let those save |
| `SyncDir`*, `SyncAt`* | string, RFC3339 | | Sync folder, stamp of the last bundle written or taken |
| `Paper` | {On*: bool, Size*: float, Acct: Account} | 10000 capital, 1x | Paper trading |

The struct also has fields used only for live orders (`AutoTrade`, `TradeNotify`, `OrderConfirm`, `RealBarX`, `RealBarY`, `RealTagsHidden`, `RealStopPresets`, `RealSizePresets`). They are not described here.

### Nested types
- Chart: `{Symbol, Interval, Indicators, Compares*: [{Symbol, Color, Hidden*}], IndCollapsed*, CompareAutoPct*}`.
- Indicator: `ID, Kind, Params [float], Colors, Downs, Widths, Hidden`, and omitted when empty: `Styles, PlotOff, Hide, HideOn, ShapeLocs, ShapeColors, DrawColors, NoLabels, NoStatusValues, LegendInputs, NoStatusInputs, Precision, Height, Source, Offset, Toggles, NoScale`.
- Color: `"#rrggbb"` or `"#rrggbbaa"`. `""` is unset and follows the theme.
- Drawing: `ID, Kind, Pts [{T: Unix ms, P: price}], Color, Width, Text, Size, Locked`, and omitted when default:
  `Hidden, Behind, Account, Risk, RiskAmt, Style, ExtL, ExtR, Back, Fill, Opacity, Mid, Labels, Stats, StartHead, EndHead, Color2, Border, TextColor, Bold, Italic, TextH, TextV, Levels [{V, C*, Off*}],
  OneColor, Reverse, LevelText, LabelSide, PriceLevels, TimeLevels, Diagonals, Trend, BandMult, HideOn`. Three-way switches are 0 (tool default), 1 (on), 2 (off).
- Drawing kinds are listed in `DRAW_TOOLS` (`drawing.rs`), each with a point count. 0 means a path of 2 or more.
- Alert (camelCase): `id, symbol, interval, price, cond (cross|up|down|liq, or for indicators cond|call), indKind, indParams, indSource, indItem, indLabel, note, noToast, noDesktop, webhook, webhookErr, expiresAt, once, active, triggeredAt, lastBarT`.
- Note (camelCase): `id, text, price, interval, author, createdAt`.
- Account: `Initial, Leverage, Cash, Positions, Orders, Trades, PeakEquity, MaxDDPct, Curve, Marks, Seq`.
  - Position: `ID, Symbol, Side, Qty, Entry, Fee, Time, SL, TP`.
  - Order: `ID, Symbol, Kind (0 limit, 1 stop), Side, Qty, Price, Placed`.
  - Trade: `ID, Symbol, Side, Qty, Entry, Exit, Fee, PnL, ReturnPct, EntryTime, ExitTime, Why` (0 manual, left out; 1 stop; 2 target; 3 liquidated).
  - `Pos`, `Symbol` and `Last` are legacy names.
- Style (`style.rs`), PascalCase of the Rust names, except `kind` which is `Type`. `Type` is `""` (candles), `hollow, heikin, renko, bars, line, area, baseline, footprint`.
  Defaults that are not empty, false or zero: `Body, Borders, Wick, Volume, Title, Values, Change, VolumeValue, Logo, IndTitles, IndInputs, IndLegendValues, NoOverlap, IndValues, Countdown,
  HighLowMarks, Weekday, VertGrid, HorzGrid, WatchDetail` are true. `Precision` -1, `DateFormat` `2006-01-02` (a Go layout), `BreakWidth` 1, `TextSize` 12, `TopMargin` 8,
  `BottomMargin` 22, `RightBars` 6, `WatchH` 220, `WatchDetailH` 212, `WatchW` the built-in width. `Zone` is an IANA name, empty for the machine's.

### Backups and the sync folder
Source: `crates/core/src/bundle.rs`. There is no periodic backup.
- Before any bundle replaces the setup, the current one goes to `OpenBar-backup.json`.
- The sync file is `<SyncDir>/OpenBar-sync.json` (mode 0644), written like settings.
- A change is pushed 2 seconds later. The folder is polled every 3 seconds.
- A file whose `saved` stamp differs from `SyncAt` is taken, and the window restarts on it.
- A missing sync file is written again.
- Choosing a folder that already holds a bundle asks which setup to keep.
- A probe file `.openbar-<pid>` tests that the folder is writable.

## 3. Kept bars and the bar cache
Sources: `crates/core/src/bar_history.rs`, `kline_cache.rs`, `kline_cache_policy.rs`, `crates/market/src/market.rs`.

### Shared path scheme
```
<root>/<source>/<market>/<symbol>-<hash>/<n>-<unit>/<profile>/
```

- Each part keeps ASCII letters, digits, `-` and `_`. Every other byte becomes `~xx` (lowercase hex).
- An empty part or a Windows device name gets a leading `_`.
- `<symbol>` is cut to 64 characters. `<hash>` is the first 8 bytes of SHA-256 of the raw symbol, 16 hex.
- `<unit>` is `second, minute, hour, day, week` or `month`, for example `5-minute`.
- `source` is the feed (`Binance`, `Yahoo`, `TwelveData`, `Eastmoney`, `OANDA` and others).
- `market` is `spot`, `perpetual`, `forex`, `cfd`, `futures`, the symbol's prefix in lowercase, and so on.
- `profile` is `default, regular-hours, extended-hours, user-key, adjusted, unadjusted, backward-adjusted, live` or `practice`.
- The mapping from symbol to these three is `Model::kline_profile` in `kline_cache.rs`.

### Kept bars: `history/bars/...`
Files in the profile folder:

| File | Content |
|---|---|
| `YYYY-MM.bars` | One UTC month, for bar sizes under one hour |
| `all.bars` | Everything, for one hour and longer |
| `splits.json` | `[{"before": ms, "ratio": float}]` |
| `collected.json` | One integer: Unix ms up to which the source was read without a gap |
| `<name>.damaged-<ms>` | A file that did not read, set aside |

A `.bars` file:

1. One line of JSON ending in `\n`: `{"version":1,"key":{"Source","Market","Symbol","Interval","Profile"},"from":ms,"to":ms,"bars":N}`
2. One zlib stream. Unpacked it is exactly `56 * N` bytes.

The unpacked bytes are seven columns, each `N` values of 8 bytes, little-endian:

| Offset | Column | Type |
|---|---|---|
| `0` | open time, Unix ms | i64 |
| `8N` | open | f64 |
| `16N` | high | f64 |
| `24N` | low | f64 |
| `32N` | close | f64 |
| `40N` | volume | f64 |
| `48N` | taker buy volume (0 where unknown) | f64 |

A reader rejects a wrong key, a wrong length, or times that do not strictly increase.

What is kept:

- Only closed bars with finite numbers, time above 0 and close above 0, in rising order.
- Not the profiles `adjusted` or `backward-adjusted`, not the `MT5` source, not second bars.
- Nothing is ever deleted by the app.

Merge rules:

- Bars merge by open time. The new bar wins.
- Split detection compares closes at equal times. If more than half differ by over 2%, the price basis changed.
  It is accepted as a split if there are at least 3 pairs, 90% lie within 0.5% of the median ratio, and the page is the source's newest. Otherwise the whole page is dropped.
- A split adds a `splits.json` entry. On reading, bars with `t < before` have prices multiplied by `ratio` and volumes divided by it. Several splits multiply. Writing does the inverse.

Collection: while the app is open, watchlist symbols from Yahoo or a crypto exchange are fetched once a day (1m, 5m, 1h, 1d; pages of 1000).

### Bar cache: `<cache>/klines/.../data.json`
```json
{"version":1,
 "key":{"Source":"…","Market":"…","Symbol":"…","Interval":"…","Profile":"…"},
 "bars":[{"T":0,"O":0.0,"H":0.0,"L":0.0,"C":0.0,"V":0.0,"Buy":0.0}],
 "coverage":[{"from":0,"to":0}]}
```

- `coverage` lists time spans known to have no gaps.
- Written through a `.kline-<pid>-<n>.tmp` file and a rename. No `fsync`.
- Over `KlineCacheMB`, the oldest bars are dropped.
- A damaged file is a miss and is replaced.
- New bars merge by time. If they reprice a closed cached bar (any but the last), the old content is discarded.
- A span is added to `coverage` only when the page came back full. Touching spans join.

`klines/policy.json`:

```json
{"Version":1,
 "Entries":[{"Identity":{"Source":"…","Market":"…","Symbol":"…"},"Deadline":"0001-01-01T00:00:00Z"}],
 "Removed":{"SYMBOL":"RFC3339"}}
```

- Only watchlist markets are saved. One taken off stays 24 hours more.
- The zero time means the market is still listed.
- A policy file that does not read is left as it is, and the cache is not used.
- Links inside the cache tree are refused.

## 4. Secrets
Sources: `crates/secret/src/lib.rs`, `dpapi.rs`, `keychain.rs`, `secrettool.rs`, `exec.rs`, `crates/core/src/settings.rs`.
Keys are 1 to 200 characters of ASCII letters, digits and `: . _ -`.

| System | Store | Layout |
|---|---|---|
| Windows | DPAPI, current user | `credentials.json` in the config folder: `{"<key>":"dpapi:<base64>"}` |
| macOS | login Keychain via `/usr/bin/security -i` | service `RustBar`, account = key, value base64 |
| Linux | Secret Service via `secret-tool` | attributes `service RustBar key <key>`, label `RustBar <key>`, value base64 |

- Secrets travel to the tools on stdin, never as arguments. A tool call times out after 60 seconds.
- Linux has no store when `secret-tool` is missing or no Secret Service answers. The secret then stays as plain text in `settings.json`.

Outside live trading, only the TqSdk password uses the store, under key `tq-pass`.

- On save it goes to the store. `TqPass` is left empty and `TqPassIn` names the store (`dpapi`, `keychain`, `secret-service`).
- A plain `TqPass` found on load is moved to the store at once.
- If the store cannot give it back, `TqPassIn` is kept, so a save does not delete the entry.
- A save with both fields empty deletes `tq-pass`.
- On macOS and Linux `RUSTBAR_HOME` does not separate the secrets: a trial sees the same ones.

These stay as plain text in `settings.json`: the OANDA token, the Twelve Data key, the local API key and alert webhook URLs.

## 5. The Python SEC service
Sources: `crates/edgar/src/transport.rs`, `client.rs`, `error.rs`, `python/src/rustbar_edgar/__main__.py`, `server.py`, `registry.py`, `errors.py`, `env.py`.
Methods and datasets: see `docs/edgar-contract.md`.

### Starting
The app runs `<python> -m rustbar_edgar serve` as a child with piped stdin, stdout and stderr. It looks for Python in this order:

1. `RUSTBAR_PYTHON`.
2. `python/.venv/bin/python` (Windows: `python\.venv\Scripts\python.exe`), in or above the program's folder, then the working folder.
3. `uv run --frozen --no-dev --project <dir>/python python`, for the first `python/pyproject.toml` found the same way.

It sets `PYTHONUTF8=1`, `PYTHONUNBUFFERED=1`, removes `PYTHONDONTWRITEBYTECODE`, and passes `EDGAR_IDENTITY`, `RUSTBAR_EDGAR_DIR` and `EDGAR_RATE_LIMIT_PER_SEC` when set.
The service defaults the identity to `RustBar Desktop` and caps the rate at 5 a second. The package needs Python 3.13 and `edgartools==6.7.0` (`python/pyproject.toml`).

### Framing
UTF-8 JSON, one object per line, newline ended. No length prefix.

| Direction | Line |
|---|---|
| request | `{"id":7,"method":"…","params":{…}}` |
| cancel | `{"id":7,"cancel":true}` |
| progress | `{"id":7,"event":"progress","done":3,"total":12,"note":"…"}` |
| success | `{"id":7,"ok":true,"result":…}` |
| failure | `{"id":7,"ok":false,"error":{"kind":"…","message":"…","retry_after":600}}` |

- `id` is an integer or text, unique among running requests.
- Answers may come out of order. Up to 16 requests run at once. A line is at most 1 MiB.
- A line with no usable id is answered with `"id":null`.
- A cancel is answered with kind `internal`, message `cancelled`.
- `refresh: true` in `params` skips the cache.
- stdout carries only the protocol. Logs go to stderr.
- At end of input the service gives running requests a few seconds, then exits.

Example. This one makes no network request:

```
-> {"id":1,"method":"nope","params":{}}
<- {"id":1,"ok":false,"error":{"kind":"bad_request","message":"unknown method 'nope'"}}
```

`hello` answers `result` as `{protocol: 1, edgartools, python, methods: [{name, title, params, forms}]}`. Each parameter is `{name, type, required, default, choices, description}`.

### Error kinds
| Kind | Meaning | HTTP status in the local API |
|---|---|---|
| `not_found`, `no_data` | No such thing; it exists but has no data | 404 |
| `bad_request` | Bad method or parameter | 400 |
| `rate_limited` | SEC limit, see `retry_after` seconds | 429 |
| `network`, `parse`, `internal` | Transport or SEC failure; could not parse; anything else, also cancel | 502 |
| `identity` | SEC wants a contact name and e-mail | 503 |
| `unavailable` | Added by the client: cannot start, or stopped | 503 |
| `timeout` | Added by the client: silence too long | 504 |

The client waits 60 s of silence for `hello`, 1800 s for `bulk_download`, 300 s otherwise. Progress restarts the wait. A dead service is restarted after 0.5 s, doubling to 30 s.

### Running it alone on Linux
From the repository root, with `uv` installed:

```sh
printf '{"id":1,"method":"hello"}\n' |
  uv run --frozen --no-dev --project python python -m rustbar_edgar serve

uv run --frozen --no-dev --project python python -m rustbar_edgar call forms
```

`call <method> name=value …` also takes `--json '{…}'` and `--compact`. It prints the result on stdout. Errors go to stderr as `{"ok":false,"error":…}` with exit code 1.
Read "Being a good client" in `docs/edgar-contract.md` before asking for anything from the SEC.

## 6. Local API and MCP server
Sources: `crates/core/src/agent_api.rs`, `agent_edgar.rs`, `mcp.rs`, `mcp_scripts.rs`.
- Off by default (`LocalAPI`). Plain HTTP/1.1 on `127.0.0.1`, port 19837. The settings page accepts 1024..65535.
- The HTTP routes need no key. Any local process can use them.
- Refused with 403: any `Origin` header, a `Sec-Fetch-Site` other than `none` or `same-origin`, or a `Host` that is not `127.0.0.1`, `localhost` or `[::1]`.
- One request per connection. At most 16 connections. Bodies up to 1 MiB.
- POST needs `Content-Type: application/json`, else 415.
- Errors are `{"error":"…"}`. 503 means the chart did not answer in 5 seconds.

### Routes
| Route | Parameters | Answer |
|---|---|---|
| `GET /api/state` | | `{symbol, interval, chartType, scale, lastPrice, barCount, replayActive, watchlist, indicators, compares, alertsCount, drawingsCount, notesCount}` |
| `GET /api/bars` | `limit` (200, clamped 1..5000) | `{symbol, interval, count, bars:[{t,o,h,l,c,v}]}` |
| `GET /api/export.csv` | | CSV of the active chart (section 7) |
| `GET /api/snapshot.png` | | PNG of the active chart |
| `GET /api/edgar` | `method`, `company` | The service's result. Errors add `kind` |
| `POST /api/chart` | `symbol?`, `interval?` (one needed) | `{ok, symbol, interval}` |
| `POST /api/alert` | `price` (>0), `symbol?`, `cond?` (`cross`; also `up`, `down`, `liq`), `note?`, `once?` (true) | `{ok, id, symbol, price, cond}` |
| `POST /api/drawing` | `kind` (`hline`, `text`, `trend`), `price` (>0), `time?` ms, `text?`, `color?`; trend: `price2`, `time2?` | `{ok, id, kind}` |
| `GET /api/notes` | `symbol?` (`*` for all) | `{symbol, notes:[…]}` |
| `POST /api/notes` | `text`, `symbol?`, `author?` (`agent`) | `{ok, note}` |
| `POST /mcp` | JSON-RPC 2.0, one message or a batch | See below. Other methods get 405 |

`method` for `/api/edgar` is one of: `company, filings, financials, ratios, segments, facts, key_stats, insiders, planned_sales, institution, large_holders, events, earnings, offerings, tender_offers, correspondence, proxy, auditor, chart_events, notes, verify`. The wait is 60 seconds. No other parameters are passed on.

### MCP
- Streamable HTTP without sessions or server streams. Server name `rustbar`.
- Protocol versions `2025-06-18`, `2025-03-26`, `2024-11-05`.
- Methods: `initialize`, `ping`, `tools/list`, `tools/call`. Notifications get 202.
- Error codes: -32700, -32600, -32601, -32602, -32603. A tool failure is a result with `isError: true`.
- Only `pine_read` and `pine_write` need `Authorization: Bearer <LocalAPIKey>`. The key is 26 base32 characters.
- The settings page gives the command: `claude mcp add --transport http rustbar http://127.0.0.1:19837/mcp --header "Authorization: Bearer <key>"`

| Tool | Parameters |
|---|---|
| `chart_state` | none |
| `chart_bars`, `footprint` | `chart_bars`: `limit?` 1..5000 (200). `footprint`: `time?` bar open ms, needs a footprint chart |
| `gex_report`, `derivatives` | `gex_report`: `coin?` `BTC` or `ETH`. `derivatives`: `symbol?`, a Binance perpetual such as `BTCUSDT.P` |
| `liquidations` | `symbol?`, `minutes?` 1..1440 (60), `limit?` 0..500 (50) |
| `liquidation_levels` | `symbol?`, `window?` `12h, 24h, 3d, 7d` (`24h`) |
| `pine_read` | `name?` without `.pine`. Without it, lists all |
| `pine_write` | `name`, `source` (up to 256 KiB), `check_only?` |
| `edgar` | `method`, `company` (as above) |

`pine_write` saves only if the script compiles and `AIScripts` is on. It refuses a script that an automatic run follows, one whose signals go to a webhook, or one open in the editor.

## 7. Files imported and exported
### Watchlists (`crates/core/src/watchimport.rs`)
- Text file, TradingView style. A `###Name` line starts a section. Codes are split by lines, commas, spaces or `;`. They are upper-cased and de-duplicated.
- Import accepts forms such as `BTCUSDT`, `BINANCE:BTCUSDT.P`, `NASDAQ:AAPL`, `600519`, `00700`. Unknown codes are reported.
- Export writes `###Name`, then one symbol per line. The file is `<list name>.txt` or `watchlist.txt`.

### Setup bundle (`bundle.rs`)
`OpenBar-<yyyymmdd>.json`, the same shape as the sync file:

```json
{"app":"OpenBar","version":1,"saved":"RFC3339","settings":{…},"scripts":{"Name.pine":"source"}}
```

- Never carried, and kept from the receiving machine: `TqUser, TqPass, TqPassIn, Oanda, LocalAPI, LocalAPIPort, LocalAPIKey, AIScripts, SyncDir, SyncAt, SecContact, TwelveData.Key,
  TradeNotify.Webhook, AutoTrade.SignalWebhook`.
- Script names must be plain `.pine` file names, not starting with a dot.
- Import drops `Tab` and `Tabs`, overwrites scripts of the same name, and restarts the window.

Layouts have no file of their own. They are `Workspaces` inside the settings.

### Chart snapshot and share link (`share.rs`)
`OpenBar-<symbol>-<interval>.json`:

```
{"app":"OpenBar","kind":"chart","version":1,"symbol","interval","type"?,
 "indicators"?,"scripts"?,"drawings"?,"notes"?}
```

- The link is `openbar://chart/v1/` + base64url without padding of the gzipped compact JSON.
- Limits: 512 KiB of link body, 4 MiB unpacked, symbol up to 64 characters without spaces.
- Opening it replaces the active chart's market, size, type and indicators. It adds drawings and notes. An existing script of the same name is kept.

### First-run copy from OpenBar (`import_openbar.rs`)
Offered when Stork Market has no `settings.json`. Copies the settings and `indicators/*.pine`. It drops `TqPass, TqPassIn, Oanda, LocalAPI, LocalAPIKey, AIScripts, SyncDir, SyncAt, AutoTrade, TradeNotify` and `TwelveData.Key`.

### CSV
| What | Source | Header and rules |
|---|---|---|
| Bars | `agent_api.rs` | `time,timestamp_ms,open,high,low,close,volume`. Time is ISO 8601 in the chart's zone, with offset or `Z`. LF |
| Strategy inputs (in and out) | `strategy_inputs.rs` | `parameter,value`. BOM if not ASCII. A value starting `= + - @ '`, tab or CR gets a leading `'`, removed on import. Import needs UTF-8 |
| Automatic run records | `strategy_runs.rs` | `time,symbol,interval,strategy,signal,signal_key,action,side,amount,price,entry,pnl,pnl_currency,fee,cumulative_pnl,account,status,params,size_basis,hook_on,hook_state,hook_status,hook_payload`. LF |
| SEC tables | `crates/edgar/src/format.rs` | `key` then column labels. Raw values. CRLF. Formula-like text gets a leading `'` |

Strategy input import also accepts the Excel report's inputs sheet saved as CSV.

### xlsx (`xlsx.rs`, `strategy_export.rs`, `app/src/replay_report.rs`)
Export only. Inline strings, a bold header row, no formulas. Sheet names follow the interface language.

| File | Sheets |
|---|---|
| `backtest-<name>-<interval>-<yyyymmdd-HHMMSS>.xlsx` | summary, trades, signals, equity curve, inputs |
| `paper-trades-<stamp>.xlsx`, `replay-trades-<stamp>.xlsx` | summary, trades, open orders, open positions, equity curve |

### Other
- Chart pictures are saved as PNG or copied to the clipboard (`app/src/settings_view.rs`, `app/src/host.rs`).
- Pine scripts come in from the folder, the clipboard (`custom.rs`), or an http(s) link of up to 1 MiB to a raw file, GitHub file or Gist (`script_import.rs`).
