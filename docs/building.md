# Building Chrust

## Requirements

- Rust stable (1.88 or newer), from <https://rustup.rs>.
- Windows 10 or 11 with the "Desktop development with C++" workload of
  Visual Studio Build Tools, and CMake and Ninja on `PATH`. The CEF crate
  builds CEF's small C++ wrapper library with them.
- Linux: an X11 session (or XWayland), plus `cmake`, `ninja-build` and the
  usual GTK and X11 development packages.
- macOS is not supported yet; page views on macOS come after Windows.

## First build

```pwsh
cargo build --release
```

The `cef` feature (on by default) downloads the CEF binaries that match the
`cef` crate version and copies the runtime files (`libcef.dll`, `*.pak`,
`locales\`, ...) next to `target\release\chrust.exe`. Run Chrust from there:

```pwsh
.\target\release\chrust.exe
```

## Faster rebuilds: share one CEF download

Download CEF once and point builds at it:

```pwsh
cargo install export-cef-dir --version 158.1.1
export-cef-dir --force $env:USERPROFILE\.local\share\cef
$env:CEF_PATH = "$env:USERPROFILE\.local\share\cef"
$env:PATH = "$env:PATH;$env:CEF_PATH"
```

## Without Chromium

```sh
cargo run --no-default-features -- --engine stub
```

builds only the Rust parts. Pages are not drawn, but tabs, the address bar,
the command palette, the config file and sessions all work, which is enough
for most shell work.

## Checks

```sh
cargo fmt --all --check
# Type-check everything, including the Chromium engine, without downloading CEF:
cargo clippy --workspace --exclude chrust-engine-servo --all-targets --features chrust-engine-cef/dox
cargo test --workspace --exclude chrust-engine-cef --exclude chrust-engine-servo --no-default-features
```

## With the experimental Servo engine

```sh
cargo build --release -p chrust --no-default-features --features servo
```

On Windows this build has Servo only: CEF's helper library uses the static
C runtime and SpiderMonkey the DLL one, so they can't be linked into one
program. (Elsewhere both can be built together.)

The first build compiles Servo (about 1,000 crates) and downloads a
prebuilt SpiderMonkey from github.com/servo/mozjs. On Windows it needs LLVM
(`winget install LLVM.LLVM`) and `LIBCLANG_PATH` pointing at its `bin`
folder. A Servo-only build starts with Servo; a build with both picks under
Settings > Page engine, or with `--engine servo`. Servo page views are Windows-only for now.

## Useful options

```text
chrust [--engine chromium|servo|stub] [--profile DIR] [URL]...
```

- `--profile DIR` keeps settings, cookies and tabs in `DIR`, handy for testing
  with a clean profile.
- `CHRUST_LOG=debug` turns on detailed logs.
- Chromium writes its own log to `chromium.log` in the profile's `engine`
  folder.
- Set `remote_debugging_port = 9222` under `[engine]` in `chrust.toml`, then
  open `http://localhost:9222` in any Chromium browser to get DevTools for
  Chrust's pages.
