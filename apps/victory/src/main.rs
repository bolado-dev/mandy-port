//! `victory`: the command-line front end.
//!
//! Every command reads the user's own files and writes only to stdout or to
//! the user's cache directory (outside the repository).

mod census;
mod inspect;
mod run;
mod shader;
mod translate;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "victory",
    version,
    about = "Run an Xbox Series title natively on Windows"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Summarise one PE image: headers, sections, imports, TLS, build id.
    Inspect {
        file: PathBuf,
        /// List every imported function.
        #[arg(long)]
        imports: bool,
        /// List every exported function.
        #[arg(long)]
        exports: bool,
    },
    /// Aggregate the imports of every PE image under the given paths and
    /// show which ones our runtime covers. Defaults to the configured
    /// game and test-title directories.
    Census {
        paths: Vec<PathBuf>,
        /// Do not count host pass-through as covered.
        #[arg(long)]
        strict: bool,
        /// List every missing `dll!function`, most used first.
        #[arg(long)]
        missing: bool,
    },
    /// List the `dll!export` pairs an import library describes.
    LibExports {
        lib: PathBuf,
        /// List every export, not just per-DLL counts.
        #[arg(long)]
        list: bool,
    },
    /// Find shader containers in files or directories (also inside engine
    /// archives, if uncompressed) and report their layout.
    ShaderInfo {
        paths: Vec<PathBuf>,
        /// Print one line per container found.
        #[arg(long)]
        verbose: bool,
        /// Also list the decoded native instructions (implies --verbose).
        #[arg(long)]
        disasm: bool,
    },
    /// Run every shader found (containers, SGD5 files) through the
    /// translator and report what it cannot handle yet.
    Translate {
        paths: Vec<PathBuf>,
        /// Check emitted DXIL with dxil.dll's validator (`VICTORY_DXIL`,
        /// else the newest Windows SDK's).
        #[arg(long)]
        validate: bool,
        /// Also create a host D3D12 pipeline for each emitted shader.
        #[arg(long)]
        pipelines: bool,
        /// Print one line per program and outcome.
        #[arg(long)]
        list: bool,
        /// Worker threads (default: every logical core).
        #[arg(long)]
        jobs: Option<usize>,
        /// Warm the run's shader cache: a file of shader hashes (the 16
        /// hex digits a run's log names a shader by, anywhere in a line);
        /// the containers with those hashes are translated into the
        /// cache and nothing else is done. Set `VICTORY_HOST_WAVE` and
        /// `VICTORY_VIEW_LIMIT` to what the run's log says of the host.
        #[arg(long)]
        warm: Option<PathBuf>,
    },
    /// Prepare, map and bind a title executable; with --execute, run it.
    Run {
        exe: PathBuf,
        /// What unimplemented imports do when called.
        #[arg(long, value_enum, default_value_t = Unimplemented::Trap)]
        unimplemented: Unimplemented,
        /// Disable host pass-through (everything must be implemented by us).
        #[arg(long)]
        strict: bool,
        /// Actually start the title. Without it, stop after binding.
        #[arg(long)]
        execute: bool,
        /// The console model the title sees (device type, memory).
        #[arg(long, value_enum, default_value_t = Console::SeriesX)]
        console: Console,
        /// Arguments for the title, after `--` (it reads the whole command
        /// line; a title that relaunches itself passes some).
        #[arg(last = true)]
        title_args: Vec<String>,
    },
    /// Show the resolved configuration and check it.
    Config,
    /// Check NVIDIA Streamline and DLSS Super Resolution on this PC without
    /// the title (`VICTORY_STREAMLINE_DIR`, `VICTORY_DLSS_MODE`,
    /// `VICTORY_DLSS_PRESET`): what loads and what this GPU supports; with
    /// --device, the host device handed over and DLSS run three times on
    /// stand-in textures.
    #[cfg(windows)]
    UpscalerCheck {
        /// The output size, `<width>x<height>`.
        #[arg(long, default_value = "1920x1080")]
        output: String,
        /// Make the host device and run DLSS on it.
        #[arg(long)]
        device: bool,
        /// As --device, then three seconds of presents in a window of ours
        /// with DLSS Frame Generation on stand-in textures.
        #[arg(long)]
        present: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Unimplemented {
    Trap,
    Zero,
}

#[derive(Clone, Copy, ValueEnum)]
enum Console {
    SeriesX,
    SeriesS,
}

/// Switches on by default that are read where they are used (each keeps its
/// own parser): set here when the environment does not name them, before any
/// thread starts. Measured on an RTX 4060 8 GB, Series S (runs tx-*, 26/11):
/// textures made again after being let go 8,300-10,100 -> 340-390 a run,
/// p90 frame 716-1,027 -> 327-479 ms, median unchanged, 0 errors. Setting
/// any of them in the environment (e.g. `VICTORY_TEXTURE_LRU=0`) wins.
const DEFAULT_ENV: &[(&str, &str)] = &[
    ("VICTORY_TEXTURE_LRU", "1"),
    ("VICTORY_TEXTURE_LRU_DEMAND", "1"),
    ("VICTORY_CARD_ROOM_RELEASE_S", "20"),
    ("VICTORY_TILE_HEAP_MB", "16"),
    ("VICTORY_TILES_SMALL_WHEN_FULL_MB", "256"),
    ("VICTORY_TEXTURE_ORDER", "gone"),
    ("VICTORY_TEXTURE_ALIVE_WHEN_FULL", "1"),
    // The sync cycle (runs cy-*, 26/11): title writes under flights kept as
    // byte masks, fills wait only for lines shaders changed lately. Median
    // 160-166 -> 148-152 ms, waits for the card 38-41 -> 12-16 ms, 0 errors.
    // `learn` is not exact once a session (one 2 KiB fill of card-computed
    // constants read a frame old before its page was marked hot).
    ("VICTORY_MERGE_MASK", "1"),
    ("VICTORY_FILL_AHEAD", "learn"),
    // Load (runs L-* and M-*, 26-27/11, 7 runs): sections of 2 MiB cut the
    // remapping the title asks for page by page; long frames in the world's
    // first minute and a half 48-64 s -> 20-36 s summed, the world no later,
    // median unchanged, 0 errors. `VICTORY_SECTION_MB=0` restores the old sizes.
    ("VICTORY_SECTION_MB", "2"),
    // Shapes of placed views no longer pile up (a leak over long sessions:
    // 107,000 kept in five minutes -> 21-23,000). `=0` turns it off.
    ("VICTORY_PLACED_SHAPES", "1"),
    // Loading (runs t2-* of 27/11 and tu-* of 28/11; on 28/11 four runs with it
    // and three without, alternated): shaders mark the texture slots they sample
    // and the upload queue serves those first. The world 63.5-67.3 s -> 47.2-49.5 s
    // after launch, frames of a second or more before it 6-7 -> 0, uploaded in
    // five minutes 34-37 GB -> 17-22 GB; on 27/11 a sampled texture was on screen
    // in 0.2-0.3 s (13-30 s before). The settled frame: 124-139 ms without,
    // 125-151 ms with it (about 5 ms more waiting for the card in the same batch;
    // not told apart from the spread between runs). `VICTORY_TEXTURE_USE=0`
    // uploads in the order written, as before. It is a translator switch:
    // shaders are cached apart for each value.
    ("VICTORY_TEXTURE_USE", "1"),
    // The set every measurement of 25-28/11 ran with, until now given only by
    // the measurement scripts: a launch without them took slower paths than
    // the ones measured (submissions on the title's thread, copies through
    // the kernel, a write-watch asking a copy, no cache of the guards).
    ("VICTORY_TEXTURE_NO_WAIT", "1"),
    ("VICTORY_ASYNC_SUBMIT", "1"),
    ("VICTORY_QUEUE2", "1"),
    ("VICTORY_INDIRECT_BATCH", "1"),
    ("VICTORY_COPY_FAST", "1"),
    ("VICTORY_REFRESH_EDGES", "1"),
    ("VICTORY_WATCH_4K", "1"),
    ("VICTORY_GUARD_CACHE", "1"),
    ("VICTORY_ALIAS_BACK", "1"),
    ("VICTORY_GUARD_WALK", "1"),
    ("VICTORY_MERGE_RUNS", "4096"),
    ("VICTORY_HEAP_SYNC_BATCH", "1"),
    // Textures with levels on demand (tiled resources), as every measurement
    // has run since 25/11 (the measurement script set it).
    ("VICTORY_LEVELS_ON_DEMAND", "1"),
    // Frame time (runs rf-*, hd-*, xa-* of 28/11, stable scene, medians of
    // the last 80 s): the title's recording threads read a view-heap slot
    // that has not changed without the heap's lock, 123-128 ms -> 117.6-119.1
    // (five runs); and new records of draws' tables are left to the draws
    // instead of being mirrored at every submission (11,400 a frame; syncing
    // heaps 23.3 -> 5.7 ms of the submitting thread), -> 107.7-109.1 ms
    // (three runs).
    ("VICTORY_RECORD_FAST", "1"),
    ("VICTORY_HEAP_SYNC_DRAWS", "1"),
];

/// Sets the switches `victory-settings.txt` beside this program names (the
/// F1 menu writes it) that the environment does not; the file and what was
/// set, if there is a file. `VICTORY_SETTINGS=0`: the file is not read.
/// First thing in main, before any thread of ours starts.
#[cfg(windows)]
fn saved_settings() -> Option<(std::path::PathBuf, Vec<String>)> {
    if std::env::var_os("VICTORY_SETTINGS").is_some_and(|v| v == "0") {
        return None;
    }
    let file = victory_hle::menu::settings_file()?;
    let text = std::fs::read_to_string(&file).ok()?;
    let mut applied = Vec::new();
    for (key, value) in victory_hle::menu::parse(&text) {
        if value.is_empty() || std::env::var_os(&key).is_some() {
            continue;
        }
        // SAFETY: before any thread of ours starts (see `main`).
        unsafe { std::env::set_var(&key, &value) };
        applied.push(format!("{key}={value}"));
    }
    Some((file, applied))
}

/// Whether Streamline's interposer is where it is looked for
/// (`VICTORY_STREAMLINE_DIR`, or `victory_gpu::streamline::DEFAULT_DIR`, `nvidia-sdk\Streamline\bin\x64`
/// beside this program). Without it DLSS and frame generation stay off, so
/// what they would need is not set aside (run z5-pool: `FRAMEGEN=1` from
/// the F1 menu's file, 'no sl.interposer.dll', yet the textures' line at
/// 80 % and submissions on the title's thread).
fn streamline_loadable() -> bool {
    #[cfg(windows)]
    {
        std::env::var_os("VICTORY_STREAMLINE_DIR")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join(r"nvidia-sdk\Streamline\bin\x64"))))
            .is_some_and(|dir| dir.join("sl.interposer.dll").is_file())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn main() -> Result<()> {
    // What the F1 menu saved (`victory-settings.txt` beside this program),
    // for the switches the environment does not name, before the defaults.
    #[cfg(windows)]
    let saved = saved_settings();
    // Frame generation with submissions on a thread of their own hung the
    // card within ~20 s of being switched on (runs fg-on1/fg-on2 of 29/11:
    // three driver timeouts, event 153, then the device was removed; the
    // submitting thread stood 5.8 s preparing with the card idle). On the
    // title's thread it ran 4 minutes and showed two frames for each
    // (fg-sync). So with `VICTORY_FRAMEGEN=1` submissions stay on the
    // title's thread unless the environment names `VICTORY_ASYNC_SUBMIT`.
    // (Only if Streamline can load: without it frame generation stays off.)
    if std::env::var_os("VICTORY_FRAMEGEN").is_some_and(|v| v == "1")
        && std::env::var_os("VICTORY_ASYNC_SUBMIT").is_none()
        && streamline_loadable()
    {
        // SAFETY: first thing in main, before any thread of ours starts.
        unsafe { std::env::set_var("VICTORY_ASYNC_SUBMIT", "0") };
    }
    for &(key, value) in DEFAULT_ENV {
        if std::env::var_os(key).is_none() {
            // SAFETY: first thing in main, before any thread of ours starts.
            unsafe { std::env::set_var(key, value) };
        }
    }
    // DLSS takes video memory of its own (VIctory-NVIDIA: about 100-250 MB
    // for Super Resolution) that the textures otherwise fill up to 94 % of
    // the budget: with `VICTORY_DLSS=1` they are left 86 % unless the
    // environment names a share. Nothing changes without the switch.
    // Frame generation takes more (VIctory-NVIDIA: about 0.3-0.5 GB): 80 %.
    // Only if Streamline can load (its interposer is in the folder): with
    // no DLL, DLSS and frame generation stay off and the share is given up
    // for nothing (run z5-pool: FRAMEGEN=1 from the F1 menu's file, 'no
    // sl.interposer.dll', the textures' line at 80 %, 20,596 slots due).
    let on = |name: &str| std::env::var_os(name).is_some_and(|v| v == "1");
    if (on("VICTORY_DLSS") || on("VICTORY_FRAMEGEN")) && streamline_loadable() && std::env::var_os("VICTORY_TEXTURE_ROOM_PERCENT").is_none() {
        let room = if on("VICTORY_FRAMEGEN") { "80" } else { "86" };
        // SAFETY: as above, before any thread of ours starts.
        unsafe { std::env::set_var("VICTORY_TEXTURE_ROOM_PERCENT", room) };
    }
    victory_core::logging::init("info");
    #[cfg(windows)]
    if let Some((file, applied)) = saved {
        victory_hle::menu::log_saved(&file, &applied);
    }
    // The audio recorder `run` starts for `VICTORY_AUDIO_CAPTURE`.
    #[cfg(all(windows, feature = "diagnostics"))]
    if victory_hle::modules::audio::capture::child() {
        return Ok(());
    }
    let cli = Cli::parse();
    match cli.command {
        Command::Inspect {
            file,
            imports,
            exports,
        } => inspect::run(&file, imports, exports),
        Command::Census {
            paths,
            strict,
            missing,
        } => census::run(paths, strict, missing),
        Command::LibExports { lib, list } => inspect::lib_exports(&lib, list),
        Command::ShaderInfo {
            paths,
            verbose,
            disasm,
        } => shader::run(paths, verbose || disasm, disasm),
        Command::Translate {
            paths,
            validate,
            pipelines,
            list,
            jobs,
            warm,
        } => {
            // `VICTORY_VIEW_LIMIT=<null slot>`: translate as on a host whose view heap is capped
            if let Some(n) = std::env::var("VICTORY_VIEW_LIMIT").ok().and_then(|v| v.parse().ok()) {
                victory_shader::emit::set_view_heap_limit(n);
            }
            // `VICTORY_HOST_WAVE=32`: translate as for a GPU whose waves are at most 32 lanes
            if let Some(n) = std::env::var("VICTORY_HOST_WAVE").ok().and_then(|v| v.parse().ok()) {
                victory_shader::emit::set_host_max_wave(n);
            }
            // `VICTORY_TEXTURE_USE=observe|1`: translate with the texture-use marks (as the run does)
            if std::env::var("VICTORY_TEXTURE_USE").is_ok_and(|v| matches!(v.trim(), "observe" | "2" | "1" | "on")) {
                victory_shader::emit::set_texture_use(true);
                if let Some(n) = std::env::var("VICTORY_TEXTURE_USE_EVERY").ok().and_then(|v| v.trim().parse().ok()) {
                    victory_shader::emit::set_texture_use_every(n);
                }
            }
            if let Some(file) = warm {
                return translate::warm(paths, &file, jobs);
            }
            translate::run(paths, validate, pipelines, list, jobs)
        }
        Command::Run {
            exe,
            unimplemented,
            strict,
            execute,
            console,
            title_args: _,
        } => run::run(&exe, unimplemented, strict, execute, console),
        Command::Config => show_config(),
        #[cfg(windows)]
        Command::UpscalerCheck { output, device, present } => {
            let size = output
                .split_once(['x', 'X'])
                .and_then(|(w, h)| Some([w.trim().parse().ok()?, h.trim().parse().ok()?]))
                .ok_or_else(|| anyhow::anyhow!("--output {output}: not <width>x<height>"))?;
            for line in victory_hle::streamline::check(size, device, present) {
                println!("{line}");
            }
            Ok(())
        }
    }
}

fn show_config() -> Result<()> {
    let cfg = victory_core::Config::load()?;
    let status = |p: &Option<PathBuf>| match p {
        Some(p) if p.exists() => format!("{}", p.display()),
        Some(p) => format!("{}  (does not exist)", p.display()),
        None => "(not set)".to_owned(),
    };
    println!(
        "config file : {}",
        cfg.source
            .as_ref()
            .map_or("(none)".into(), |p| p.display().to_string())
    );
    println!("game_dir    : {}", status(&cfg.game_dir));
    println!("cache_dir   : {}", cfg.cache_dir.display());
    println!("data_dir    : {}", cfg.data_dir.display());
    for t in &cfg.test_titles {
        println!("test_title  : {}", status(&Some(t.clone())));
    }
    for p in cfg
        .game_dir
        .iter()
        .chain(&cfg.test_titles)
        .chain([&cfg.cache_dir, &cfg.data_dir])
    {
        if let Err(e) = victory_core::ensure_outside_repo(p) {
            println!("POLICY VIOLATION: {e}");
        }
    }
    Ok(())
}

/// Paths given on the command line, or the configured game + test titles.
pub(crate) fn default_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    if !paths.is_empty() {
        return Ok(paths);
    }
    let cfg = victory_core::Config::load()?;
    let all: Vec<PathBuf> = cfg.game_dir.into_iter().chain(cfg.test_titles).collect();
    anyhow::ensure!(
        !all.is_empty(),
        "no paths given and none configured (see victory.example.toml)"
    );
    Ok(all)
}
