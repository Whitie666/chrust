//! The Chrust browser executable.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod input;
mod memory_meter;
mod palette;
mod paths;
mod settings;

use std::process::ExitCode;

use chrust_core::config::{Config, DEFAULT_CONFIG_FILE};

const USAGE: &str = "\
Usage: chrust [OPTIONS] [URL]...

Options:
  --engine <chromium|servo|stub>
                            Page engine to use (default: the one in Settings,
                            normally chromium; servo is experimental)
  --profile <DIR>           Use this folder for settings, cookies and tabs
  -h, --help                Show this help
  -V, --version             Show the version
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineChoice {
    Chromium,
    Servo,
    Stub,
}

#[derive(Debug)]
pub struct Args {
    /// `None` uses the engine chosen in Settings.
    pub engine: Option<EngineChoice>,
    pub profile: Option<std::path::PathBuf>,
    pub urls: Vec<String>,
}

fn parse_args(raw: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut args = Args {
        engine: None,
        profile: None,
        urls: Vec::new(),
    };
    let mut raw = raw.peekable();
    while let Some(arg) = raw.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("Chrust {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--engine" => {
                args.engine = match raw.next().as_deref() {
                    Some("chromium" | "cef") => Some(EngineChoice::Chromium),
                    Some("servo") => Some(EngineChoice::Servo),
                    Some("stub") => Some(EngineChoice::Stub),
                    other => return Err(format!("unknown engine {other:?}")),
                };
            }
            "--profile" => {
                let dir = raw.next().ok_or("--profile needs a folder")?;
                args.profile = Some(dir.into());
            }
            // Chromium switches (such as --remote-debugging-port=9222) are
            // read by the engine itself.
            s if s.starts_with("--") => {}
            _ => args.urls.push(arg),
        }
    }
    if args.engine == Some(EngineChoice::Chromium) && !cfg!(feature = "cef") {
        return Err("this build has no Chromium engine; rebuild with --features cef".into());
    }
    if args.engine == Some(EngineChoice::Servo) && !cfg!(feature = "servo") {
        return Err("this build has no Servo engine; rebuild with --features servo".into());
    }
    Ok(Some(args))
}

/// GPU settings for the shell's own toolbar and tabs, which need very little:
/// the integrated GPU instead of waking a discrete one, one graphics API
/// instead of loading every driver the system has, and one frame in flight.
/// `WGPU_BACKEND` and `WGPU_POWER_PREF` still override these.
fn lean_wgpu() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{SurfaceConfig, WgpuConfiguration, WgpuSetup, wgpu};

    let mut config = WgpuConfiguration {
        surface: SurfaceConfig::LOW_LATENCY,
        ..Default::default()
    };
    if let WgpuSetup::CreateNew(setup) = &mut config.wgpu_setup {
        setup.power_preference =
            wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
        if cfg!(target_os = "windows") && wgpu::Backends::from_env().is_none() {
            // Without this, wgpu loads the Vulkan driver as well as DirectX 12.
            setup.instance_descriptor.backends = wgpu::Backends::DX12;
        }
    }
    config
}

/// The window and taskbar icon: 128 x 128 RGBA, from assets/icon.
fn app_icon() -> eframe::egui::IconData {
    const SIZE: u32 = 128;
    let rgba = include_bytes!("../../../assets/icon/chrust-128.rgba").to_vec();
    debug_assert_eq!(rgba.len(), (SIZE * SIZE * 4) as usize);
    eframe::egui::IconData {
        rgba,
        width: SIZE,
        height: SIZE,
    }
}

fn main() -> ExitCode {
    // Chromium re-runs this executable for its renderer, GPU and network
    // processes. Those must branch off before anything else happens.
    #[cfg(feature = "cef")]
    if let Some(code) = chrust_engine_cef::run_subprocess() {
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("CHRUST_LOG")
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let args = match parse_args(std::env::args().skip(1)) {
        Ok(Some(args)) => args,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("chrust: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    let paths = match paths::Paths::resolve(args.profile.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("chrust: {e}");
            return ExitCode::FAILURE;
        }
    };
    if !paths.config_file.exists() {
        if let Some(dir) = paths.config_file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&paths.config_file, DEFAULT_CONFIG_FILE) {
            tracing::warn!("could not write {}: {e}", paths.config_file.display());
        }
    }
    let (config, config_error) = match Config::load(&paths.config_file) {
        Ok(c) => (c, None),
        Err(e) => (Config::default(), Some(e.to_string())),
    };

    let mut options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Chrust")
            .with_app_id("chrust")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([480.0, 320.0])
            .with_icon(app_icon()),
        wgpu_options: lean_wgpu(),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        // Chromium page views are X11 child windows; under Wayland this runs
        // through XWayland.
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        }));
    }
    #[cfg(not(target_os = "linux"))]
    let _ = &mut options;

    let result = eframe::run_native(
        "Chrust",
        options,
        Box::new(move |cc| {
            let app = app::ChrustApp::new(cc, args, paths, config, config_error)?;
            Ok(Box::new(app))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("chrust: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Args>, String> {
        parse_args(args.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn urls_and_options() {
        let a = parse(&[
            "--engine",
            "stub",
            "example.com",
            "--remote-debugging-port=9222",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(a.engine, Some(EngineChoice::Stub));
        assert_eq!(a.urls, vec!["example.com"]);
    }

    #[test]
    fn bad_engine_is_an_error() {
        assert!(parse(&["--engine", "gecko"]).is_err());
    }
}
