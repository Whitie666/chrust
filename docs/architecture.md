# Chrust architecture

## One process owns the policy

```text
┌──────────────────────────── chrust (Rust, browser process) ───────────────────────────┐
│  egui + wgpu window: tab strip, toolbar, address bar, command palette                 │
│        │ Commands                                                                      │
│  chrust-core::Browser: tabs, keymap, omnibox, config, session, lifecycle policy        │
│        │ Engine trait (chrust-engine)                                                  │
│  chrust-engine-cef  │  chrust-engine-stub  │  (later) chrust-engine-servo               │
└────────┼───────────────────────────────────────────────────────────────────────────────┘
         │ CEF C API
   Chromium: renderer, GPU, network and utility processes, sandboxed as in Chrome
```

- **The shell owns the window and every decision.** Which tab is shown, when a
  background tab is unloaded, which keys are shortcuts: all of it lives in
  `chrust-core`, which knows nothing about Chromium.
- **Engines only show pages.** An engine creates page views inside a
  rectangle of the shell's window, loads URLs, and reports what happened as
  `EngineEvent`s. The `Engine` trait in `chrust-engine` is the whole contract.
- **Swapping engines is one line** in `crates/chrust/src/app.rs`
  (`start_engine`). The stub engine proves the contract: all of
  `chrust-core`'s tests run against it.

## Chromium through CEF

- Each tab is one CEF browser in a native child window of the Chrust window.
  Hidden tabs keep their renderer; unloaded (discarded) tabs have none and
  reload from their URL.
- On Windows and Linux, CEF's browser-process UI thread runs on its own thread
  (`multi_threaded_message_loop`). Compositing, input and video never wait for
  the shell's UI, and the shell only redraws when the engine reports
  something. Browsers are created asynchronously and bound to their view in
  `on_after_created`; anything the shell asked for meanwhile (bounds,
  visibility, a navigation, a close) is applied then. Window moves are posted
  to CEF's thread (`SWP_ASYNCWINDOWPOS`, `ShowWindowAsync`) so neither thread
  waits on the other. macOS has no such mode, so there the shell pumps CEF
  (`external_message_pump`).
- Chromium re-runs `chrust.exe` with `--type=renderer` (and others) for its
  helper processes. `main` calls `chrust_engine_cef::run_subprocess()` first
  and exits with its code in those processes.
- Closing Chrust never blocks the UI thread. Closing a page destroys its
  window on CEF's thread, which sends messages to Chrust's window, so the
  shell hides its window, asks every page to close, and keeps its event loop
  running until they have (at most 5 seconds) before shutting CEF down.
- `chrust.exe` carries a Windows application manifest. Without its
  `supportedOS` entries Windows reports itself to Chromium as Windows 8, and
  Chromium then holds back GPU compositing and video features.
- Shortcuts typed while a page has focus are caught in CEF's
  `on_pre_key_event`, so Ctrl+T, Ctrl+L and Ctrl+K work everywhere.
- Links that open in a new tab become Chrust tabs. Real popups
  (`window.open` with a size, such as "Sign in with Google") keep their own
  window so `window.opener` keeps working.
- `unsafe` code is limited to `chrust-engine-cef/src/native.rs`: moving,
  showing, hiding and destroying page windows.

## Servo (experimental)

Builds with `--features servo` can draw pages with Servo instead
(Settings > Page engine, or `--engine servo`). Servo runs every page in the
browser process, so there are no per-tab processes at all; many sites don't
work yet, and this build has no video, audio or extensions.

Each Servo page is a native child window (`chrust-native-view`) with its own
OpenGL context (`WindowRenderingContext`). Unlike Chromium, Servo doesn't
read the OS's input itself: the child window's procedure queues mouse,
wheel and keyboard messages, and `ServoEngine::pump` turns them into Servo
input events, checking key presses against the shell's shortcuts first.
`target=_blank` links and `window.open` open in a hidden popup just long
enough to learn the URL, which then opens as a normal tab.

Windows only for now; the native-view crate returns an error elsewhere.

## Tab lifecycle

Four states: Active (selected), Background (hidden, running), Frozen
(hidden, paused) and Discarded (no page process; reloads when selected).

- **Pause** (`pause_background_after_mins`, default 5): the engine sets the
  page's web lifecycle state to "frozen" over the in-process DevTools
  protocol, as Chrome does for background tabs. Scripts, timers and fetches
  stop; the page stays in memory and shows again instantly. Just before
  pausing, a script checks for audible media, picture-in-picture or camera
  and microphone streams; such pages are left running and asked again later.
- **Unload** (`discard_background_after_mins`, default 30): only paused tabs
  are unloaded, so the media check protects playing tabs here too.
- **Unload background tabs** (palette, Settings, or a click on the toolbar
  memory figure) pauses then unloads every tab except the selected and
  pinned ones, again skipping tabs that play media.
- Pinned and loading tabs are never paused or unloaded. Restored sessions
  load lazily: only the selected tab loads at start.
- **Crashes**: a background tab whose page process dies is unloaded and
  reloads when selected; the selected tab shows a message and reloads on
  Reload.

## Memory

The toolbar shows how much memory Chrust and its Chromium processes use,
measured every 5 seconds (working set on Windows, resident memory
elsewhere; shared pages count once per process, so it reads a little high).

What Chrust does to keep it down:

- **`--process-per-site`**: tabs on the same site share one page process
  instead of one each.
- **No spare page process**: Chromium normally keeps one warm for the next
  tab (`SpareRendererForSitePerProcess`), costing tens of MB all the time.
- **No background downloads**: `--disable-background-networking` and
  `--disable-component-update` stop field trials and component updates that
  an embedded Chromium doesn't use.
- **Page-process cap**: `[memory] max_page_processes` sets
  `--renderer-process-limit`. Off by default, because tabs that share a
  process slow each other down.
- **Low memory mode** (`low_memory_mode`, off by default): Chromium's
  low-end-device mode, V8's `--optimize-for-size`, and at most 4 page
  processes unless set otherwise.
- **Breakdown**: Settings > Memory lists memory by process kind (pages,
  GPU, network, ...), read from each Chromium process's `--type` switch.
- **Lean shell GPU setup**: the toolbar renders with the low-power GPU, only
  DirectX 12 on Windows (wgpu would otherwise load the Vulkan driver too),
  and one frame in flight.

## Known gaps in Phase 1

- **Not yet run with Chromium.** The CEF engine type-checks for Windows,
  Linux and macOS in CI, but its first real run is on a Windows machine.
- **Chrome extensions need Chrome-style embedding.** Page views use CEF's
  "Alloy" style, the plain embedding mode. Chrome Web Store extensions need
  CEF's "Chrome" style, which also changes how windows and closing work.
  That switch is the first Phase 2 engine task.
- **Sandbox off on Windows.** Chromium's sandbox on Windows needs the
  `bootstrap.exe` launcher from CEF. It is behind the `sandbox` feature and
  must be on before any public build.
- **macOS page views** are not implemented (`native.rs` returns an error).
- **Not in Phase 1 by design:** sync, payments, and the opt-in idle-mining
  module. They come in later phases as the plan says.
