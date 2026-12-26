# Parity checkpoint, 25 Dec 2026 09:01 IST

`outputs/Stork Market.exe` (09:45, renamed from RustBar, published at github.com/japlie214-dot/stork-market; 1,457 tests pass, 0 fail, 21 ignored; Python suite green) is the last checked build; its source is `scratch/good/source-0818.tgz`, the build before it `scratch/good/RustBar-previous.exe`. Commit a5e6d2d is pushed. OpenBar's folder is read only and unchanged. No live orders: `crates/trading` is not connected.

| Area | State |
| --- | --- |
| Font test | Fixed, tolerance unchanged |
| EDGAR links, blanks, restatements | Used in the app: a click on Apple's revenue lists its four filings. `tools/edgar_links.py` (04:01): 36,537 of 36,537 directly reported figures match, no wrong or missing link; all 4,546 blanks have a reason. sec.gov pages not opened. Seen by pointing (08:42 to 08:46): PLTR's blank debt says why; GE's FY2023 revenue shows 35.3bn restated, 68.0bn first reported and both filings |
| EDGAR debt | TSM 1,018.3bn TWD and JPM 531.5bn USD checked against the raw facts. O, BRK-B, PLTR blank with a reason. Open: most Oracle quarterly debt, MetLife junior debt; mismatches that are flagged: Walmart cash 2021 and 2022, MetLife revenue 2014, Broadcom 2017. Fixed 04:15 with tests (`test_mislabelled.py`): Oracle's Q4 revenue 2018 to 2022 showed the whole year's; the warning for quarters that miss the year names the true cause |
| Interim figures of foreign filers | TSM and BABA 2020 to 2021 half-years, TM quarters to March 2021, as far as SEC's data go; the others say why there are none |
| Compare page | Used in the app: company added by click and by Enter |
| Local API, MCP | Used with curl. MCP name `rustbar` on purpose (Go: `openbar`).  |
| Order flow | Order book panel rebuilt like Go's 07:33. Footprint, streamed book, heatmap, OBI seen with real data. Liquidations, funding, GEX with made-up data only (fapi.binance.com and Deribit cannot be reached here). Spot against futures: tests only |
| Bar cache | First bars 1541 ms without, 11 to 19 ms with |
| Paper trading, alerts | Used in the app: an alert on MA was created and fired |
| Saved layouts, dark theme | Used in the app |
| Measured, saved build, four live charts | Window after 1.07 s the first time and 0.15 s the second; 180 MB; 3% of one core (machine 68% busy with a build at the time) |
| Stability, four charts, order book, API | 39 minutes: memory 178 to 183 MB without growth, 4.5% of one core on average, no failed API call |
| Volume delta, VolZ, big trades | Seen in the app. Session VWAP on BTCUSDT still loads trades after 75 s; absorption and iceberg marks: tests only |
| Screen tests | Five rounds (drawings, settings, panes, replay, legend, input, watchlist, news, calendar, screener, market map, indicators, script editor); `rustbar` 400 pass. Left: legend switches, bell and strategy pill, trading bar dragging, scale buttons, gear icon, picture-only tests, tests needing a real account |
| Drawing settings | All tabs, colour opacity, custom colours, pen, pinned tools: seen in the app |
| Script editor, history, CSV and Excel export | Editor, templates page seen in the app; history recovery and other-market alerts tests only |
| Strategy signals and runs | Paper only. Run on BTCUSDT 1m in the app: six paper orders in the journal, Stopped after a restart. `crates/core/tests/no_real_orders.rs` fails if any code of the app makes an exchange client. Used by clicks at 06:17: stop and target set, webhook received, ran on minimized, Stopped after a restart. Not ported: tests that need a real account |
| Pine drawing | Most types seen in the app |
| Window features | Seen in the app; dragging tabs only tested |
| Trading safety review | `docs/trading-review.md`. Finding 1 confirmed by reading; finding 2 (redirects) and most of 4 (server errors reported as rejections) 3 (Bybit leverage) and 7 (demo that trades live) fixed with tests; the rest open |

Pointing without a click: `s:x,y,0`. Pictures of screens: `RUSTBAR_CLICK="x,y;r:x,y;2:x,y;t:text;k:enter"` and `RUSTBAR_OPEN=company|strategy|api|tree|tabs` with `--shot`.

## Next

1. Look at what only tests have seen: script recovery, other-market script alerts, a power cut or slow sync folder.
2. Session VWAP: 1.2 million trades a day on BTCUSDT take minutes to page in, as in Go. Bars carry no traded value, so an instant line would be an estimate: left as it is.
3. Trading review findings 3 to 17 in `crates/trading`; keep trading disconnected.
4. No agents at work. `tools/ui_texts.py <OpenBar/work>` lists OpenBar's texts RustBar never uses: 448 of 2,767 (`scratch/ui_texts_after.txt`), mostly real trading and the updater, off on purpose; the rest some tips and search messages. Go through that list next, and compare each window side by side with Go's: the order book panel was a bare table until 07:33 though its tests passed.
   Done since: order book panel, chart sharing, Twelve Data settings (never connected), session and delay tips and tool tips (seen, 08:43), any open window holds the keys.
   Measured on the saved build: API answers 1.0 to 1.2 s after start; 8 minutes with four charts, order book, API: 0 failed calls, 7.3% of one core, no growth; nothing left running after a kill.
   Reliability review done: fixed with tests: one bad value threw away all drawings, alerts, notes or the paper account; damaged settings overwritten; power cut; any web page could start SEC requests; hung Python service; growing cache; PSX crash; backup taken after scripts were replaced; no banner when settings do not save. Fixed without its own test: reload could cut the settings short.
   Sync writes now run away from the window (`push_away`, tested with a held write; choosing a folder still writes at once). Open: Pine `s := s + s` in a loop eats memory (also in Go); edgartools' HTTP cache is never pruned.
5. SEC contact set by the user (25 Dec). Notes page built. Checked 25 Dec against raw XBRL: 24,275 statement figures of 44 companies (17 foreign), 5,767 text blocks of 71 filings, 50 earnings releases. Release figures are now read by `clean/headings.py`, not from edgartools' table frames (it puts figures under wrong headings: ExxonMobil, Deere, MetLife). Open: old years' cash checks that miss by exchange-rate lines.
   Since (25 Dec, afternoon): capital spending under a company's own line is read (`clean/own_lines.py`; MetLife, JPMorgan and Realty Income have no such line and the app says so); in 50 releases no figure is without a heading; `verify` rereads the filings (64 companies, 23,000 figures, none differ); bars kept for good (`bar_history.rs`); calendar and stretches of time.
6. Assay is on for this repository (identity saved, run card in draft). Tests in a fresh copy need TEMP in a folder they may write to.

Deadline reached. A 13-minute run of the saved build until 09:00: 0 failed calls, 5.3% of one core, memory 194 to 189 MB.
