# Rewriting Stork Market for Ubuntu

This repository is the old, Windows-made version, kept as the reference for a rewrite. This page says what can be
taken over as it is, what has to be made anew, and in which order that is least work.

| To look up | Read |
|---|---|
| What each source file is for | [module-map.md](module-map.md) |
| Every price and data source: addresses, limits, quirks | [data-sources.md](data-sources.md) |
| Settings, kept bars, secrets, the Python service, the local API | [formats.md](formats.md) |
| What "cleaned" SEC figures means, rule by rule | [edgar-contract.md](edgar-contract.md) |
| Which Pine Script features exist | [pine-compatibility.md](pine-compatibility.md) |
| What is unfinished, and traps | [../HANDOVER.md](../HANDOVER.md) |

## Try the old version on Ubuntu first

It shows on your own screen what is worth keeping. The code has had Linux branches for folders, fonts, passwords
and opening files from the start, but it was written on Windows, and nobody has used it on a Linux desktop.
`.github/workflows/ubuntu.yml` builds it, runs all tests and takes a picture of the window on GitHub's Ubuntu: its
newest run says what works. The picture is made without a real desktop, so it says nothing about Wayland, file
dialogs, notifications or the keyring.

```sh
sh linux/deps.sh                                  # system packages, asks for sudo
# Rust: https://rustup.rs    uv: https://docs.astral.sh/uv/
(cd python && uv sync --compile-bytecode)
cargo run --release -p rustbar
```

## What to keep, what to write anew

| Part | Tied to Windows | Advice |
|---|---|---|
| `python/` | Nothing | Keep. Any language can drive it: JSON lines over stdin and stdout |
| `crates/net`, `lang`, `deriv`, `market`, `pine` | Nothing | Keep if the rewrite is in Rust. They know nothing of a window |
| `crates/core` | Which folder is used, one file replacement in the bar cache | Keep, or copy piece by piece |
| `crates/edgar` | A job object that ends Python with the app; elsewhere the closed stdin does it | Keep |
| `crates/secret` | Windows seals keys with DPAPI; Linux uses `secret-tool` | Keep |
| `crates/ui`, `crates/edgar-ui`, `crates/app` | Snap layouts, the check that a window is on a screen, the exe's icon, "show in folder" | The part to rewrite: about 46,000 of 160,000 lines |
| `crates/trading`, `crates/exness` | Nothing | Do not copy the orders. See the handover |

If the rewrite is in another language, the three things that took longest to get right are worth running as they are
at first: the Python SEC service; the Pine compiler, through `cargo run -p rb-pine --bin pinecheck script.pine`; and
the feeds, through the old app's local API.

## An order that shows something early

1. One chart with bars from one source without a key, live. Binance's public mirror is the simplest.
2. Settings, then the watchlist and several charts.
3. Company pages on the Python service. They need nothing from the charts.
4. More sources. Take the quirks from data-sources.md before the first request, not after the first ban.
5. Drawings, alerts, replay, paper trading.
6. Pine Script. It is the largest single part, about 19,000 lines, and everything else works without it.
7. The three windows under Tools. Each is one file in `crates/core/src` (`outlook.rs`, `stables.rs`, `rupiah.rs`)
   and one in `crates/app/src`.

## Tests to take along

They describe the behaviour better than any page does, and they all run offline.

- `python/tests/recorded`: real SEC answers of many companies, 26 MB. `test_independent_check.py` reads statements
  again by a second way and compares.
- `crates/market/src`: each source's tests hold real answers of that source, odd ones included.
- `crates/pine/src/tests`: scripts and the values they must give.
- `crates/core/tests`: replay, paper trading, order flow, saving under faults, the local API.

## Different on Ubuntu

- **Wayland** does not let a program place its own window, bring itself to the front, or read the pointer outside
  its windows. The app remembers its place and calls itself forward when started twice: plan for both to do nothing.
- **Windows off the screen are not drawn.** `--shot` used to hide its window that way and waited for ever on
  Linux; there it now shows the window while it takes the picture.
- **Title bar.** The app draws its own, with its own buttons and resize edges (`crates/ui/src/kit/window.rs`). On
  GNOME a system title bar is less work.
- **Fonts.** Widths were tuned to Segoe UI. Noto Sans is close, DejaVu Sans is wider and cuts labels off.
  `linux/deps.sh` installs Noto, with Chinese.
- **Passwords** need a running keyring (GNOME Keyring or KWallet) and `secret-tool`. Over SSH or on a server there
  is none.
- **File dialogs and notifications** go over D-Bus, through the desktop portal.
- **File names** care about upper and lower case. Python's SEC cache goes to `~/.cache/rustbar`, everything else to
  `~/.cache/RustBar`.
- **Links.** Linux will write through a symbolic link: the cache checks for links before it writes
  (`kline_cache_policy.rs`).

## Taking your data along

| On Windows | On Ubuntu |
|---|---|
| `%APPDATA%\RustBar` | `~/.config/RustBar` |
| `%LOCALAPPDATA%\RustBar` | `~/.cache/RustBar` |

Close the app, then copy the first folder: settings, drawings, notes, scripts, and in `history` the bars kept for
good, which no source gives again. The second folder is only a cache: leave it.

API keys do not move. Windows sealed them for one user on one computer: enter them again. Your SEC contact is in
`settings.json` and does move, so never put that file in a public repository.
