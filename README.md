<p align="center"><img src="assets/icon/chrust-256.png" width="128" alt="Chrust icon"></p>

# Chrust

A fast, customizable browser with its shell written in Rust.

Chrust keeps Chromium's page engine (Blink, V8, Skia) for full web
compatibility and replaces everything around it, the tabs, toolbar, settings,
and the policy for when tabs live, sleep or die, with Rust. The engine sits
behind one narrow interface, so Servo can be plugged in later.

> **Status: Phase 1, early.** The shell, tab model, address bar, command
> palette, config file and session restore work. The Chromium engine is wired
> in through CEF and needs its first run on Windows; see
> [Known gaps](docs/architecture.md#known-gaps-in-phase-1).

## Try it

Windows (PowerShell), with [Rust](https://rustup.rs) installed:

```pwsh
git clone https://github.com/Whitie666/chrust
cd chrust
cargo run --release
```

The first build downloads the Chromium Embedded Framework (about 200 MB) and
takes a while. See [docs/building.md](docs/building.md) for faster rebuilds,
Linux, and troubleshooting.

To try the shell without Chromium (no download, nothing is drawn in pages):

```sh
cargo run --no-default-features -- --engine stub
```

## Using Chrust

| Keys | Action |
| --- | --- |
| Ctrl+T / Ctrl+W | New tab / close tab |
| Ctrl+Shift+T | Reopen closed tab |
| Ctrl+Tab, Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+1 … Ctrl+8, Ctrl+9 | Go to tab 1 to 8, last tab |
| Ctrl+L, Alt+D, F6 | Address bar |
| Ctrl+K | Command palette: every command, open tab, and the web |
| Ctrl+Shift+P | Settings (or the ⚙ button) |
| Ctrl+Shift+B | Switch between horizontal and vertical tabs |
| Alt+Left / Alt+Right | Back / forward |
| F5, Ctrl+R | Reload |

Double-click a tab to pin it. Middle-click closes it.

Settings (⚙ in the toolbar) covers start-up pages, search engine, theme, tab
layout, memory saving, the page engine and more. Every setting lives in `chrust.toml` (on Windows,
`%APPDATA%\Chrust\config\chrust.toml`). It is created with comments on first
run, and changes apply as soon as you save, including new key bindings:

```toml
[tabs]
layout = "vertical"

[keys]
"Ctrl+Shift+N" = "new-tab"
```

## Layout

| Crate | What it is |
| --- | --- |
| `crates/chrust` | The executable: window, tab strip, toolbar, palette (egui on wgpu) |
| `crates/chrust-core` | Engine-independent browser logic: tabs, commands, keymap, omnibox, config, sessions, tab lifecycle |
| `crates/chrust-engine` | The `Engine` trait every page engine implements |
| `crates/chrust-engine-cef` | Chromium through CEF; the only crate allowed `unsafe` |
| `crates/chrust-engine-servo` | Servo, the Rust web engine (experimental, `--features servo`) |
| `crates/chrust-native-view` | Native page windows with their own input, for Servo |
| `crates/chrust-engine-stub` | A fake engine for tests and for running without Chromium |

Design notes: [docs/architecture.md](docs/architecture.md).
