//! M0 device probe — the go/no-go measurement for an Android GBA recomp.
//!
//! Headless, no GUI, no Gradle: load a ROM, profile its boot with the
//! interpreter, analyze, compile the emitted C *on this device* with libtcc,
//! then run N frames and report wall time, native/interpreter split, peak
//! memory and per-frame framebuffer hashes. `--engine interp` produces the
//! oracle hashes and `--engine dylib` loads a PC-cross-compiled `-O2`
//! library, so one ROM yields three comparable numbers: interpreter speed,
//! on-device-TinyCC speed, and the optimizing-compiler ceiling.
//!
//! Engine (gba-core, recomp-core) is upstream gba-recomp, unmodified.

use gba_android::{dispatch, host, profile, tcc};

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use gba_core::Machine;
use recomp_core::analyze::{self, View};

const USAGE: &str = "\
m0-probe — on-device GBA static-recompilation probe

  m0-probe --rom <file> [options]

Options
  --seed-hits N         translate only entry points the profile reached at
                        least N times; the rest are interpreted (default 1)
  --seed-census         after profiling, report what each hit threshold
                        would cost to translate, and run nothing
  --state-check N       prove save states: run --frames frames, snapshot,
                        play N more while hashing every frame, restore the
                        snapshot, play the same N again, and require both
                        the hashes and the final machine to match bit for
                        bit. Runs nothing else
  --engine tcc|tccso|interp|dylib|emit  what executes the game (default: tcc)
                                   tcc    = compile on this device with libtcc,
                                            relocated in memory
                                   tccso  = compile on this device to a shared
                                            object and dlopen it (demand-paged)
                                   interp = pure interpreter (oracle)
                                   dylib  = load --dylib (clang -O2 ceiling)
                                   emit   = write the C units, run nothing
  --frames N            frames to measure (default 1800 = 30 s of game)
  --profile-frames N    fixed interpreter boot profile window, in frames;
                        0 uses the audio-engagement heuristic (default 0),
                        which is what the app does
  --part-instrs N       instructions per separately linked library, which
                        caps how much libtcc holds at once; 0 = one library
                        (default 200000)
  --unit-bytes N        C translation unit size (default 1048576)
  --max-steps N         per-frame step budget (default 5000000)
  --hash-every N        framebuffer hash cadence, 0 = off (default 60)
  --cache DIR           reuse/store the compiled object for this image
  --dylib FILE          translation library for --engine dylib
  --out-c DIR           output directory for --engine emit
  --sav FILE            preload backup media
  --tcc FILE            path to libtcc.so (else $M0_TCC_LIBRARY, else soname)
  --pin-big             pin to the highest-frequency cores
  --json FILE           write the machine-readable report here
  --quiet               only the final summary
  -h, --help            this text
";

struct Args {
    rom: PathBuf,
    engine: String,
    frames: u64,
    profile_frames: u64,
    unit_bytes: usize,
    part_instrs: usize,
    max_steps: u64,
    hash_every: u64,
    cache: Option<PathBuf>,
    dylib: Option<PathBuf>,
    out_c: Option<PathBuf>,
    sav: Option<PathBuf>,
    pin_big: bool,
    seed_census: bool,
    seed_hits: u32,
    state_check: u64,
    json: Option<PathBuf>,
    quiet: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        rom: PathBuf::new(),
        engine: "tcc".into(),
        frames: 1800,
        part_instrs: 200_000,
        profile_frames: 0,
        unit_bytes: 1 << 20,
        max_steps: 5_000_000,
        hash_every: 60,
        cache: None,
        dylib: None,
        out_c: None,
        sav: None,
        pin_big: false,
        seed_census: false,
        seed_hits: 1,
        state_check: 0,
        json: None,
        quiet: false,
    };
    let mut it = std::env::args().skip(1);
    let mut saw_rom = false;
    while let Some(arg) = it.next() {
        let mut value = || -> Result<String, String> {
            it.next().ok_or_else(|| format!("{arg} needs a value"))
        };
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "--rom" => {
                a.rom = PathBuf::from(value()?);
                saw_rom = true;
            }
            "--engine" => a.engine = value()?,
            "--frames" => a.frames = value()?.parse().map_err(|_| "--frames: not a number")?,
            "--profile-frames" => {
                a.profile_frames = value()?
                    .parse()
                    .map_err(|_| "--profile-frames: not a number")?
            }
            "--part-instrs" => {
                a.part_instrs = value()?
                    .parse()
                    .map_err(|_| "--part-instrs: not a number")?
            }
            "--unit-bytes" => {
                a.unit_bytes = value()?
                    .parse()
                    .map_err(|_| "--unit-bytes: not a number")?
            }
            "--max-steps" => {
                a.max_steps = value()?.parse().map_err(|_| "--max-steps: not a number")?
            }
            "--hash-every" => {
                a.hash_every = value()?
                    .parse()
                    .map_err(|_| "--hash-every: not a number")?
            }
            "--cache" => a.cache = Some(PathBuf::from(value()?)),
            "--dylib" => a.dylib = Some(PathBuf::from(value()?)),
            "--out-c" => a.out_c = Some(PathBuf::from(value()?)),
            "--sav" => a.sav = Some(PathBuf::from(value()?)),
            "--tcc" => std::env::set_var("M0_TCC_LIBRARY", value()?),
            "--pin-big" => a.pin_big = true,
            "--seed-census" => a.seed_census = true,
            "--state-check" => {
                a.state_check = value()?
                    .parse()
                    .map_err(|_| "--state-check: not a number")?
            }
            "--seed-hits" => {
                a.seed_hits = value()?.parse().map_err(|_| "--seed-hits: not a number")?
            }
            "--json" => a.json = Some(PathBuf::from(value()?)),
            "--quiet" => a.quiet = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if !saw_rom {
        return Err("--rom is required (see --help)".into());
    }
    if !matches!(a.engine.as_str(), "tcc" | "tccso" | "interp" | "dylib" | "emit") {
        return Err(format!(
            "--engine {}: not one of tcc|tccso|interp|dylib|emit",
            a.engine
        ));
    }
    if a.engine == "tccso" && a.cache.is_none() {
        return Err("--engine tccso needs --cache <dir> to put the shared object in".into());
    }
    if a.engine == "dylib" && a.dylib.is_none() {
        return Err("--engine dylib needs --dylib <file>".into());
    }
    if a.engine == "emit" && a.out_c.is_none() {
        return Err("--engine emit needs --out-c <dir>".into());
    }
    Ok(a)
}

/// Same hex form upstream's `rom_sha256` produces, so an image identifies
/// itself identically here, in gamedb and in label files.
fn rom_sha256(rom: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(rom).iter().map(|b| format!("{b:02x}")).collect()
}

/// FNV-1a over the framebuffer — upstream's `fb_hash`, so hashes are
/// comparable with `recomp runc`/`verify` on a PC.
fn fb_hash(m: &Machine) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &px in &m.bus.framebuffer {
        for b in px.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x1_0000_01b3);
        }
    }
    hash
}

/// Upstream `demo_keys`: identical input across engines, so hashes can be
/// diffed. 0x3FF = nothing pressed (GBA keys are active-low).
fn demo_keys(frame: u64) -> u16 {
    let mut keys = 0x3FFu16;
    let phase = frame % 180;
    if frame >= 240 {
        if phase < 10 {
            keys &= !(1 << 3); // Start
        } else if (60..70).contains(&phase) {
            keys &= !(1 << 0); // A
        }
    }
    keys
}

/// Profile-guided RAM discovery, the fixed-window form: run the interpreter
/// for `frames` frames and record every control-transfer target in ROM and
/// IWRAM, then keep the RAM snapshot the translation will be guarded against.
/// Upstream's launcher widens this window until the soundtrack starts; M0
/// keeps it fixed and cheap, and reports what the window missed through the
/// fallback census instead.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn main() {
    if let Err(error) = run() {
        eprintln!("ERROR: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let quiet = args.quiet;
    let log = move |line: &str| {
        if !quiet {
            println!("{line}");
        }
    };

    let rom = std::fs::read(&args.rom).map_err(|e| format!("{}: {e}", args.rom.display()))?;
    if rom.len() < 192 || rom.len() > 32 << 20 {
        return Err(format!("{} bytes is not a GBA image", rom.len()));
    }
    let sha = rom_sha256(&rom);
    let title: String = rom[0xA0..0xAC]
        .iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { ' ' })
        .collect();
    let code: String = rom[0xAC..0xB0].iter().map(|&b| b as char).collect();
    let sav = match &args.sav {
        Some(path) if path.is_file() => {
            Some(std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)
        }
        _ => None,
    };

    let pinned = if args.pin_big {
        match host::pin_fastest_cores() {
            Ok(cores) => {
                log(&format!("pinned to cores {cores:?}"));
                cores
            }
            Err(error) => {
                log(&format!("DEGRADED: {error}"));
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    log(&format!("device:  {} ({} cores)", host::hardware_name(), std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0)));
    log(&format!("image:   {} [{}] {} bytes", title.trim(), code.trim(), rom.len()));
    log(&format!("sha256:  {sha}"));
    log(&format!("engine:  {}", args.engine));

    // ---- phase 1: profile ------------------------------------------------
    let window = if args.profile_frames == 0 {
        profile::Window::default()
    } else {
        profile::Window::fixed(args.profile_frames)
    };
    let last_logged = std::cell::Cell::new(u64::MAX);
    let prof = profile::run(&rom, sav.as_deref(), window, &|done, total, phase| {
        if done % 60 == 0 && done != last_logged.get() {
            last_logged.set(done);
            log(&format!("  profile {done}/{total} frames - {}", phase.describe()));
        }
    });
    if let Some(first) = prof.audio_from {
        log(&format!("profile: soundtrack heard at frame {first}"));
    }
    log(&format!(
        "profile: {} entry points over {} frames in {:.0} ms",
        prof.seeds.len(),
        prof.frames,
        prof.ms
    ));

    let view = View {
        rom: &rom,
        ewram: None,
        iwram: Some(&prof.iwram),
        bios: None,
    };

    if args.seed_census {
        // What would be saved by translating only the entry points the
        // profile saw often? Storage is roughly 190 bytes of C and 7 KiB of
        // shared object per instruction translated, so the question is how
        // much of the translation exists for code that ran once.
        log("\nhit threshold   entry points      blocks   instructions   est. library");
        for threshold in [1u32, 2, 4, 16, 64, 256, 1024] {
            let kept: Vec<u32> = prof
                .seed_hits
                .iter()
                .filter(|(_, &hits)| hits >= threshold)
                .map(|(&key, _)| key)
                .collect();
            let a = analyze::analyze(&view, &kept);
            let instrs: usize = a.blocks.iter().map(|b| b.instrs.len()).sum();
            log(&format!(
                "{threshold:>13}   {:>12}   {:>9}   {:>12}   {:>9.1} MiB",
                kept.len(),
                a.blocks.len(),
                instrs,
                instrs as f64 * 182.0 / (1 << 20) as f64
            ));
        }
        return Ok(());
    }

    // ---- phase 2: analyze ------------------------------------------------
    let t_analyze = Instant::now();
    let seeds: Vec<u32> = if args.seed_hits <= 1 {
        prof.seeds.clone()
    } else {
        let kept: Vec<u32> = prof
            .seed_hits
            .iter()
            .filter(|(_, &hits)| hits >= args.seed_hits)
            .map(|(&key, _)| key)
            .collect();
        log(&format!(
            "seeds:   {} of {} entry points ran at least {} times",
            kept.len(),
            prof.seeds.len(),
            args.seed_hits
        ));
        kept
    };
    let analysis = analyze::analyze(&view, &seeds);
    let instrs: usize = analysis.blocks.iter().map(|b| b.instrs.len()).sum();
    let block_count = analysis.blocks.len();
    let analyze_ms = t_analyze.elapsed().as_secs_f64() * 1e3;
    log(&format!(
        "analyze: {} blocks, {instrs} instructions in {analyze_ms:.0} ms",
        block_count
    ));

    // ---- phase 3: build --------------------------------------------------
    let mut compile_ms = 0f64;
    let mut units = 0usize;
    let mut source_bytes = 0usize;
    let mut cache_hit = false;
    // Both are kept alive for the whole run: the table borrows their code.
    let mut native_code: Option<tcc::NativeCode> = None;
    let mut libraries: Vec<libloading::Library> = Vec::new();
    let mut table: Option<dispatch::BlockTable> = None;

    match args.engine.as_str() {
        "emit" => {
            let dir = args.out_c.clone().unwrap();
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let t0 = Instant::now();
            let mut index = 0usize;
            let mut bytes = 0usize;
            recomp_core::emit::emit_c_chunked(&analysis, &view, args.unit_bytes, |source, _| {
                let path = dir.join(format!("{}.{index}.c", &sha[..16]));
                std::fs::write(&path, source).map_err(|e| format!("{}: {e}", path.display()))?;
                bytes += source.len();
                index += 1;
                Ok(())
            })?;
            units = index;
            source_bytes = bytes;
            compile_ms = t0.elapsed().as_secs_f64() * 1e3;
            // The seeds and the IWRAM snapshot are part of the build input:
            // a dylib compiled elsewhere must come from exactly these.
            std::fs::write(dir.join("iwram.bin"), &prof.iwram)
                .map_err(|e| format!("iwram.bin: {e}"))?;
            let manifest = format!(
                "{{\n  \"sha256\": {},\n  \"rom_bytes\": {},\n  \"seeds\": {},\n  \
\"blocks\": {},\n  \"instrs\": {},\n  \"units\": {},\n  \"source_bytes\": {},\n  \
\"profile_frames\": {}\n}}\n",
                json_string(&sha),
                rom.len(),
                prof.seeds.len(),
                analysis.blocks.len(),
                instrs,
                units,
                source_bytes,
                prof.frames
            );
            std::fs::write(dir.join("manifest.json"), manifest)
                .map_err(|e| format!("manifest.json: {e}"))?;
            log(&format!(
                "emit:    {units} units, {:.1} MiB of C in {compile_ms:.0} ms -> {}",
                source_bytes as f64 / (1 << 20) as f64,
                dir.display()
            ));
        }
        "tcc" => {
            let object = args.cache.as_ref().map(|dir| {
                let _ = std::fs::create_dir_all(dir);
                dir.join(format!("{}-{}.o", &sha[..16], analysis.blocks.len()))
            });
            let t0 = Instant::now();
            if let Some(path) = object.as_ref().filter(|p| p.is_file()) {
                match tcc::load_object(path) {
                    Ok(code) => {
                        cache_hit = true;
                        log(&format!("compile: cache hit {}", path.display()));
                        native_code = Some(code);
                    }
                    Err(error) => log(&format!("cache unusable ({error}); recompiling")),
                }
            }
            if native_code.is_none() {
                let total = analysis.blocks.len();
                let progress = |done: usize, _total: usize| {
                    if done % 4096 < 64 {
                        log(&format!("  compiling {done}/{total} blocks"));
                    }
                };
                let (code, report) = tcc::compile(
                    &analysis,
                    &view,
                    args.unit_bytes,
                    object.as_deref(),
                    &progress,
                )?;
                units = report.units;
                source_bytes = report.source_bytes;
                native_code = Some(code);
            }
            compile_ms = t0.elapsed().as_secs_f64() * 1e3;
            let code = native_code.as_ref().unwrap();
            table = Some(dispatch::BlockTable::from_blocks(&code.blocks));
            log(&format!(
                "compile: {} blocks live, {units} units, {:.1} MiB of C, {compile_ms:.0} ms{}",
                code.blocks.len(),
                source_bytes as f64 / (1 << 20) as f64,
                if cache_hit { " (cached)" } else { "" }
            ));
        }
        "tccso" => {
            let dir = args.cache.clone().unwrap();
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let stem = format!("{}-{}", &sha[..16], analysis.blocks.len());
            let total = analysis.blocks.len();
            let slice = std::cell::Cell::new(0usize);
            let progress = |done: usize, _total: usize| {
                if done % 4096 < 64 {
                    log(&format!("  compiling {done}/{total} blocks"));
                }
            };
            let t0 = Instant::now();

            // One library, or several: the only difference that matters is
            // the memory libtcc needs while it links.
            let paths: Vec<PathBuf> = if args.part_instrs == 0 {
                vec![dir.join(format!("{stem}.so"))]
            } else {
                (0..)
                    .map(|i| dir.join(format!("{stem}.p{i}.so")))
                    .take_while(|p| p.is_file())
                    .collect()
            };
            let paths = if !paths.is_empty() && paths.iter().all(|p| p.is_file()) {
                cache_hit = true;
                log(&format!("compile: cache hit {} piece(s)", paths.len()));
                paths
            } else if args.part_instrs == 0 {
                let path = dir.join(format!("{stem}.so"));
                let report =
                    tcc::compile_shared(&analysis, &view, args.unit_bytes, &path, &progress)?;
                units = report.units;
                source_bytes = report.source_bytes;
                vec![path]
            } else {
                let (paths, report) = tcc::compile_shared_parts(
                    analysis,
                    &view,
                    args.unit_bytes,
                    args.part_instrs,
                    &|i| {
                        slice.set(i + 1);
                        dir.join(format!("{stem}.p{i}.so"))
                    },
                    &progress,
                )?;
                units = report.units;
                source_bytes = report.source_bytes;
                paths
            };

            let mut merged: Option<dispatch::BlockTable> = None;
            let mut bytes = 0u64;
            for path in &paths {
                let warm = host::warm_page_cache(path);
                log(&format!("warm:    read {} in {warm:.0} ms", path.display()));
                bytes += std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                let lib = unsafe { libloading::Library::new(path) }
                    .map_err(|e| format!("dlopen {}: {e}", path.display()))?;
                let blocks = dispatch::BlockTable::blocks_in(&lib)?;
                match &mut merged {
                    None => merged = Some(dispatch::BlockTable::from_blocks(blocks)),
                    Some(table) => table.extend(blocks),
                }
                libraries.push(lib);
            }
            let loaded = merged.ok_or("no translation pieces")?;
            compile_ms = t0.elapsed().as_secs_f64() * 1e3;
            log(&format!(
                "compile: {} blocks in {} shared object(s) totalling {:.1} MiB, {units} units, {compile_ms:.0} ms{}",
                loaded.len,
                paths.len(),
                bytes as f64 / (1 << 20) as f64,
                if cache_hit { " (cached)" } else { "" }
            ));
            table = Some(loaded);
        }
        "dylib" => {
            let path = args.dylib.clone().unwrap();
            let t0 = Instant::now();
            let lib = unsafe { libloading::Library::new(&path) }
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let loaded = dispatch::BlockTable::load_library(&lib)?;
            compile_ms = t0.elapsed().as_secs_f64() * 1e3;
            log(&format!(
                "dylib:   {} blocks from {} in {compile_ms:.0} ms",
                loaded.len,
                path.display()
            ));
            table = Some(loaded);
            libraries.push(lib);
        }
        _ => {}
    }

    let rss_after_build = host::peak_rss_kb();

    if args.engine == "emit" {
        write_report(&args, &sha, &rom, &prof, block_count, instrs, analyze_ms, compile_ms, units, source_bytes, cache_hit, rss_after_build, &pinned, None)?;
        return Ok(());
    }

    if args.state_check != 0 {
        return state_check(&args, &rom, sav.as_deref(), table.as_ref(), quiet);
    }

    // ---- phase 4: run ----------------------------------------------------
    let mut m = Machine::new(rom.clone());
    if let Some(bytes) = &sav {
        m.bus.load_save_data(bytes);
    }
    let mut hashes: Vec<(u64, u64)> = Vec::new();
    let mut misses: HashMap<u32, u64> = HashMap::new();
    let mut native = 0u64;
    let mut fallback = 0u64;
    let mut stalls = 0u64;
    let mut worst_frame_ms = 0f64;
    let mut slow_frames = 0u64;
    let t_run = Instant::now();
    for frame in 0..args.frames {
        m.bus.keys = demo_keys(frame);
        let t_frame = Instant::now();
        let stats = match (&table, args.engine.as_str()) {
            (Some(t), _) => dispatch::run_frame(&mut m, t, args.max_steps, Some(&mut misses)),
            (None, _) => dispatch::run_frame_interp(&mut m, args.max_steps),
        };
        let frame_ms = t_frame.elapsed().as_secs_f64() * 1e3;
        if frame_ms > worst_frame_ms {
            worst_frame_ms = frame_ms;
        }
        if frame_ms > 16.7 {
            slow_frames += 1;
        }
        native += stats.native;
        fallback += stats.fallback;
        if stats.stalled {
            stalls += 1;
        }
        m.bus.audio_buf.clear();
        if args.hash_every != 0 && (frame + 1) % args.hash_every == 0 {
            hashes.push((frame + 1, fb_hash(&m)));
        }
        if !quiet && (frame + 1) % 300 == 0 {
            let elapsed = t_run.elapsed().as_secs_f64();
            log(&format!(
                "  frame {}/{} — {:.1} fps so far",
                frame + 1,
                args.frames,
                (frame + 1) as f64 / elapsed
            ));
        }
    }
    let run_s = t_run.elapsed().as_secs_f64();
    let fps = args.frames as f64 / run_s;
    let total_dispatch = native + fallback;
    let native_share = if total_dispatch == 0 {
        0.0
    } else {
        native as f64 * 100.0 / total_dispatch as f64
    };

    log("");
    log(&format!(
        "RESULT   {:.1} fps ({:.2} ms/frame avg, worst {:.1} ms, {} frames over budget)",
        fps,
        run_s * 1e3 / args.frames as f64,
        worst_frame_ms,
        slow_frames
    ));
    log(&format!(
        "         native {native} blocks / fallback {fallback} steps — native share {native_share:.1}%"
    ));
    // /proc is Linux/Android only; on a dev host there is simply no number.
    let rss = match host::peak_rss_kb() {
        0 => "n/a".to_string(),
        kb => format!("{:.1} MiB", kb as f64 / 1024.0),
    };
    log(&format!(
        "         speed vs hardware: {:.2}x   peak RSS {rss}   stalled frames {stalls}",
        fps / 59.73
    ));
    if let Some((frame, hash)) = hashes.last() {
        log(&format!("         framebuffer hash @ {frame}: {hash:016x}"));
    }
    let mut top: Vec<(u32, u64)> = misses.iter().map(|(&k, &v)| (k, v)).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1));
    if !top.is_empty() {
        log(&format!(
            "         {} distinct fallback entry points; hottest: {}",
            top.len(),
            top.iter()
                .take(5)
                .map(|(k, n)| format!("{:08x}{} x{n}", k & !1, if k & 1 != 0 { "t" } else { "a" }))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    let run = RunResult {
        frames: args.frames,
        wall_s: run_s,
        fps,
        native,
        fallback,
        native_share,
        stalls,
        worst_frame_ms,
        slow_frames,
        hashes,
        misses: top,
    };
    write_report(&args, &sha, &rom, &prof, block_count, instrs, analyze_ms, compile_ms, units, source_bytes, cache_hit, rss_after_build, &pinned, Some(&run))?;
    drop(table);
    drop(native_code);
    drop(libraries);
    Ok(())
}

struct RunResult {
    frames: u64,
    wall_s: f64,
    fps: f64,
    native: u64,
    fallback: u64,
    native_share: f64,
    stalls: u64,
    worst_frame_ms: f64,
    slow_frames: u64,
    hashes: Vec<(u64, u64)>,
    misses: Vec<(u32, u64)>,
}

#[allow(clippy::too_many_arguments)]
fn write_report(
    args: &Args,
    sha: &str,
    rom: &[u8],
    prof: &profile::Profile,
    block_count: usize,
    instrs: usize,
    analyze_ms: f64,
    compile_ms: f64,
    units: usize,
    source_bytes: usize,
    cache_hit: bool,
    rss_after_build_kb: u64,
    pinned: &[usize],
    run: Option<&RunResult>,
) -> Result<(), String> {
    let path = match &args.json {
        Some(p) => p.clone(),
        None => return Ok(()),
    };
    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!("  \"engine\": {},\n", json_string(&args.engine)));
    out.push_str(&format!("  \"sha256\": {},\n", json_string(sha)));
    out.push_str(&format!("  \"rom_bytes\": {},\n", rom.len()));
    out.push_str(&format!(
        "  \"device\": {},\n",
        json_string(&host::hardware_name())
    ));
    out.push_str(&format!("  \"cpu_max_freq_khz\": {:?},\n", host::cpu_max_freqs()));
    out.push_str(&format!("  \"pinned_cores\": {pinned:?},\n"));
    out.push_str(&format!(
        "  \"profile\": {{ \"frames\": {}, \"seeds\": {}, \"ms\": {:.1} }},\n",
        prof.frames,
        prof.seeds.len(),
        prof.ms
    ));
    out.push_str(&format!(
        "  \"analyze\": {{ \"blocks\": {}, \"instrs\": {instrs}, \"ms\": {analyze_ms:.1} }},\n",
        block_count
    ));
    out.push_str(&format!(
        "  \"build\": {{ \"ms\": {compile_ms:.1}, \"units\": {units}, \"source_bytes\": \
{source_bytes}, \"cache_hit\": {cache_hit}, \"unit_bytes\": {} }},\n",
        args.unit_bytes
    ));
    out.push_str(&format!(
        "  \"peak_rss_kb\": {{ \"after_build\": {rss_after_build_kb}, \"final\": {} }}",
        host::peak_rss_kb()
    ));
    if let Some(r) = run {
        out.push_str(",\n");
        out.push_str(&format!(
            "  \"run\": {{\n    \"frames\": {}, \"wall_s\": {:.3}, \"fps\": {:.2},\n    \
\"native_blocks\": {}, \"fallback_steps\": {}, \"native_share_pct\": {:.2},\n    \
\"stalled_frames\": {}, \"worst_frame_ms\": {:.2}, \"frames_over_budget\": {},\n    \
\"speed_vs_hardware\": {:.3}\n  }},\n",
            r.frames,
            r.wall_s,
            r.fps,
            r.native,
            r.fallback,
            r.native_share,
            r.stalls,
            r.worst_frame_ms,
            r.slow_frames,
            r.fps / 59.73
        ));
        out.push_str("  \"frame_hashes\": [");
        for (i, (frame, hash)) in r.hashes.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!("\n    [{frame}, \"{hash:016x}\"]"));
        }
        out.push_str("\n  ],\n");
        out.push_str("  \"fallback_entries\": [");
        for (i, (key, count)) in r.misses.iter().take(64).enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                "\n    [\"{:08x}\", {}, {count}]",
                key & !1,
                if key & 1 != 0 { 1 } else { 0 }
            ));
        }
        out.push_str("\n  ]\n");
    } else {
        out.push('\n');
    }
    out.push_str("}\n");
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
    }
    std::fs::write(&path, out).map_err(|e| format!("{}: {e}", path.display()))?;
    if !args.quiet {
        println!("report:  {}", path.display());
    }
    Ok(())
}

/// Prove that a save state restores the machine exactly, on whichever engine
/// was selected.
///
/// The test is a replay: play the same frames twice from the same snapshot,
/// with the same inputs, and require the two runs to agree frame by frame -
/// and then require the machine itself to be identical afterwards, which is a
/// far stricter check than the picture matching. A state that loses a timer
/// phase or an envelope counter passes a screenshot comparison and fails
/// this.
fn state_check(
    args: &Args,
    rom: &[u8],
    sav: Option<&[u8]>,
    table: Option<&dispatch::BlockTable>,
    quiet: bool,
) -> Result<(), String> {
    let replay = args.state_check;
    let log = |s: &str| {
        if !quiet {
            println!("{s}");
        }
    };
    let mut m = Machine::new(rom.to_vec());
    if let Some(bytes) = sav {
        m.bus.load_save_data(bytes);
    }
    let mut misses: HashMap<u32, u64> = HashMap::new();
    let play = |m: &mut Machine, frame: u64, misses: &mut HashMap<u32, u64>| {
        m.bus.keys = demo_keys(frame);
        match table {
            Some(t) => dispatch::run_frame(m, t, args.max_steps, Some(misses)),
            None => dispatch::run_frame_interp(m, args.max_steps),
        };
        m.bus.audio_buf.clear();
    };

    log(&format!("STATE    playing {} frames to the snapshot point", args.frames));
    for frame in 0..args.frames {
        play(&mut m, frame, &mut misses);
    }
    let t0 = Instant::now();
    let snap = m.save_state()?;
    let save_ms = t0.elapsed().as_secs_f64() * 1e3;
    log(&format!(
        "STATE    snapshot at frame {}: {} KiB in {save_ms:.1} ms",
        args.frames,
        snap.len() / 1024
    ));

    let mut first = Vec::with_capacity(replay as usize);
    for frame in args.frames..args.frames + replay {
        play(&mut m, frame, &mut misses);
        first.push(fb_hash(&m));
    }
    let end_first = m.save_state()?;

    let t1 = Instant::now();
    m.load_state(&snap)?;
    let load_ms = t1.elapsed().as_secs_f64() * 1e3;
    log(&format!("STATE    restored in {load_ms:.1} ms; replaying {replay} frames"));
    let mut second = Vec::with_capacity(replay as usize);
    for frame in args.frames..args.frames + replay {
        play(&mut m, frame, &mut misses);
        second.push(fb_hash(&m));
    }
    let end_second = m.save_state()?;

    let mut bad = 0u64;
    for (i, (a, b)) in first.iter().zip(second.iter()).enumerate() {
        if a != b {
            if bad < 5 {
                log(&format!(
                    "STATE    frame {} differs: {a:016x} vs {b:016x}",
                    args.frames + i as u64 + 1
                ));
            }
            bad += 1;
        }
    }
    let same_machine = end_first == end_second;
    if !same_machine {
        let first_diff = end_first
            .iter()
            .zip(end_second.iter())
            .position(|(a, b)| a != b);
        log(&format!(
            "STATE    the machines differ afterwards: {} vs {} bytes, first difference at {:?}",
            end_first.len(),
            end_second.len(),
            first_diff
        ));
    }
    println!(
        "RESULT   save state {}: {} frames replayed, {bad} picture mismatches, machine {}",
        if bad == 0 && same_machine { "EXACT" } else { "BROKEN" },
        first.len(),
        if same_machine { "identical" } else { "DIFFERENT" }
    );
    if bad == 0 && same_machine {
        Ok(())
    } else {
        Err("save state did not restore the machine exactly".into())
    }
}
