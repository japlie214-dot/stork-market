# Porting OpenBar (Go) to RustBar (Rust + Python)

Source of truth: `C:\Projects\OpenBar\work` (Go, read only: never write there,
never run git commands that change it). The port lives in `C:\Projects\RustBar`.
There is no Go compiler on this machine; the Go tests are the specification.

## What "ported" means

- Same behaviour, not same text: every branch, constant, edge case, retry,
  back-off, unit and rounding rule of the Go code, written as idiomatic Rust.
- No `todo!()`, `unimplemented!()`, silent stubs, or "simplified" versions. If
  something truly cannot be ported, leave a `// PORT-GAP: why` comment and
  report it. An honest gap is fine; a hidden one is not.
- Port the package's Go tests that check behaviour (not Go plumbing). Never
  weaken an expected value to make a test pass: fix the port.
- Keep the Go comments that explain *why*; drop those that restate the code.
- Credit stays: ported code keeps any third-party notice the Go file has.

## Layout

| Go | Rust |
|---|---|
| `market/` | `crates/market` (`rb-market`) |
| `trading/`, `exness/`, `deriv/`, `secret/`, `signalbot/`, `pine/`, `lang/` | the crate of the same name (`rb-*`) |
| root package, no drawing or widgets | `crates/core` (`rb-core`) |
| root package, painting and widgets | `crates/app` (`rustbar`), on `crates/ui` (`rb-ui`: kit and canvas) |
| new: EDGAR screens | `crates/edgar-ui` (`rb-edgar-ui`) |
| new: edgartools | `python/rustbar_edgar` + `crates/edgar` (`rb-edgar`) |

One Go file becomes one Rust module of the same name (`yahoo.go` → `yahoo.rs`),
split further only when that is clearly better. Tests go in a `#[cfg(test)]`
module or `crates/x/tests/`.

## Conventions

- Names: Go `fooBar` → `foo_bar`; types keep their Go names. Struct fields of
  one letter keep their meaning in lower case (`Bar { t, o, h, l, c, v, buy }`).
- Errors: `anyhow::Result` across crates; a typed error (as `StatusError`)
  where the Go code inspects one. Error text a user sees stays the same.
- Network: only through `rb_net::Http`, passed in. Never build a reqwest
  client elsewhere. Tests use `rb_net::Stub` / `ws_pair`; **no test may reach a
  real host**. A live check must be `#[ignore]`d and named `live_*`.
- `context.Context`: dropping a future cancels it, so there is no ctx argument.
  Never hold a lock across `.await`.
- Goroutines → tokio tasks; channels → `tokio::sync::mpsc`.
- Time: Unix milliseconds as `i64`, zones with `chrono_tz::Tz`.
- Floats: keep Go's NaN handling exactly. `f64::max/min` ignore NaN, Go's
  `max/min` return it: use `rb_lang::go::{max, min}` where NaN can occur.
- Go `%v %g %.2f` formatting and `strconv.FormatFloat`: `rb_lang::go`.
- Maps whose order shows: `BTreeMap`, or `serde_json` with `preserve_order`.
- Persisted JSON keeps the Go field names (`#[serde(rename_all = "PascalCase",
  default)]` plus explicit renames) so an OpenBar `settings.json` loads.
- User-visible text stays keyed by the Chinese original: `t("设置")`,
  `tf!("%d分", n)`. Every new string needs its English in `crates/lang`.
- `unsafe` only for the Windows API.
- Money: orders are built from exact decimal strings as in Go, never from a
  re-formatted float. **Nothing may ever send a real order while developing**;
  trading tests are stubbed.

## Working in parallel

- Edit only the files you were given. Need a change elsewhere? Say so in your
  report; add nothing to another owner's file.
- All cargo commands share one target folder and wait for each other. Always
  scope them: `cargo check -p rb-market`, `cargo test -p rb-market yahoo`.
  Never run `cargo clean`, never build the whole workspace, never `--release`.
- Errors in a file you do not own are its owner's: carry on.
- Add dependencies only if needed: `cargo add -p <crate> <dep>`, small and
  well known ones. Read a crate's real API in `~/.cargo/registry/src` instead of
  guessing; versions here are newer than you may remember.
- Do not commit, push, publish, or write outside `C:\Projects\RustBar` and temp.
