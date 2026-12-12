//! On-device C compilation through libtcc, loaded at runtime.
//!
//! Adapted from FFTARecomp `AndroidPort/crates/gba-android/src/compiler.rs`
//! (c) Jorge262007, MIT — itself built on gba-recomp's `recomp-core/src/tcc.rs`
//! (c) JRickey, MIT OR Apache-2.0. Two changes here: the emitted units can be
//! written to a cached `.o` and reloaded (upstream FFTA does this too), and
//! nothing about a particular game is assumed.
//!
//! libtcc is LGPL-2.1: it is `dlopen`ed as a replaceable shared object and
//! never statically linked. Its unmodified source and build settings ship
//! beside the binary (see scripts/tinycc_android.py).

use std::ffi::{c_char, c_int, c_void, CString};
use std::path::{Path, PathBuf};

use gba_core::capi::RcgBlock;
use libloading::Library;
use recomp_core::analyze::{Analysis, View};
use recomp_core::emit::emit_c_chunked;

/// libtcc.h output types.
const TCC_OUTPUT_MEMORY: c_int = 1;
const TCC_OUTPUT_OBJ: c_int = 3;
const TCC_OUTPUT_DLL: c_int = 4;

/// The emitted C includes <stdint.h>; we compile `-nostdinc` so TinyCC never
/// reaches for the platform headers. Same substitution FFTARecomp uses.
const STDINT_SHIM: &str = "typedef unsigned char uint8_t; typedef signed char int8_t; \
typedef unsigned short uint16_t; typedef signed short int16_t; \
typedef unsigned int uint32_t; typedef signed int int32_t; \
typedef unsigned long long uint64_t; typedef signed long long int64_t;";

type State = *mut c_void;

/// One TinyCC context plus the code it relocated. Dropping it frees the
/// executable memory, so it must outlive every block pointer handed out.
pub struct NativeCode {
    pub blocks: Vec<RcgBlock>,
    state: State,
    delete: unsafe extern "C" fn(State),
    _library: Library,
    errors: Box<String>,
}

// Compilation and all native calls happen under the caller's ownership;
// libtcc itself is not re-entered concurrently (COMPILER_LOCK).
unsafe impl Send for NativeCode {}

static COMPILER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl Drop for NativeCode {
    fn drop(&mut self) {
        if !self.state.is_null() {
            let _lock = COMPILER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            unsafe { (self.delete)(self.state) }
        }
    }
}

unsafe extern "C" fn error_callback(opaque: *mut c_void, message: *const c_char) {
    if !opaque.is_null() && !message.is_null() {
        let errors = &mut *(opaque as *mut String);
        if errors.len() < 8192 {
            errors.push_str(&std::ffi::CStr::from_ptr(message).to_string_lossy());
            errors.push('\n');
        }
    }
}

/// Where libtcc.so is: `$M0_TCC_LIBRARY`, else the plain soname (Android
/// resolves it out of the app's lib dir / LD_LIBRARY_PATH).
fn library_path() -> std::ffi::OsString {
    std::env::var_os("M0_TCC_LIBRARY").unwrap_or_else(|| "libtcc.so".into())
}

pub struct CompileReport {
    pub units: usize,
    pub source_bytes: usize,
}

/// Translate `analysis` and compile it in-process. With `object`, the unit is
/// also written out as a relocatable `.o` and immediately reloaded from it —
/// the artifact a later launch loads with [`load_object`].
pub fn compile(
    analysis: &Analysis,
    view: &View,
    unit_bytes: usize,
    object: Option<&Path>,
    progress: &dyn Fn(usize, usize),
) -> Result<(NativeCode, CompileReport), String> {
    build(
        Some((analysis, view, unit_bytes)),
        None,
        object.map(|path| (path, TCC_OUTPUT_OBJ)),
        progress,
    )
}

/// Load a previously compiled `.o` (the warm-start path).
pub fn load_object(path: &Path) -> Result<NativeCode, String> {
    build(None, Some(path), None, &|_, _| {}).map(|(code, _)| code)
}

/// Translate into *several* shared objects, one per slice of the analysis.
///
/// This is what keeps the translation within a phone's means. libtcc holds
/// the whole output in memory until it links, and the emitted block table
/// references every function by symbol, so a single library means a single
/// peak: Fire Emblem 6 translated in one piece costs 806 MiB, which is more
/// than many phones will give a foreground app.
///
/// Slicing is sound because translated blocks never call each other: a
/// transfer is `return key` to the dispatcher, and the only direct jumps are
/// `goto`s inside one chain group, which `emit_c_chunked` always emits
/// whole. A chain that straddles a slice boundary simply becomes two chains
/// with a dispatcher hop between them, which costs a little speed at the
/// seams and nothing in correctness. Blocks arrive sorted by address, so
/// chains - which are local by nature - nearly always stay together.
///
/// Takes the analysis by value and consumes it slice by slice: holding both
/// the decoded instructions and the generated code for the whole game at
/// once is the thing being avoided.
pub fn compile_shared_parts(
    analysis: Analysis,
    view: &View,
    unit_bytes: usize,
    part_instrs: usize,
    path_for: &dyn Fn(usize) -> PathBuf,
    progress: &dyn Fn(usize, usize),
) -> Result<(Vec<PathBuf>, CompileReport), String> {
    let total_blocks = analysis.blocks.len();
    let mut remaining = analysis.blocks;
    let mut done_blocks = 0usize;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut report = CompileReport {
        units: 0,
        source_bytes: 0,
    };

    while !remaining.is_empty() {
        let mut instrs = 0usize;
        let mut cut = 0usize;
        while cut < remaining.len() && (cut == 0 || instrs < part_instrs) {
            instrs += remaining[cut].instrs.len();
            cut += 1;
        }
        let rest = remaining.split_off(cut);
        let part = Analysis { blocks: remaining };
        remaining = rest;

        let path = path_for(paths.len());
        let base = done_blocks;
        let blocks_here = part.blocks.len();
        let (_code, part_report) = build(
            Some((&part, view, unit_bytes)),
            None,
            Some((&path, TCC_OUTPUT_DLL)),
            &|done, _| progress(base + done, total_blocks),
        )?;
        // The compiler state is freed here, before the next slice allocates.
        drop(part);
        done_blocks += blocks_here;
        report.units += part_report.units;
        report.source_bytes += part_report.source_bytes;
        paths.push(path);
    }
    Ok((paths, report))
}

/// Translate and have libtcc write one *shared object*, which the caller then
/// dlopens. The point is memory: an in-memory relocation holds the whole
/// translation in anonymous RWX pages (FE6: a 232 MB object, 552 MiB peak
/// RSS), while a dlopened file is demand-paged and evictable, so code the game
/// never reaches never occupies RAM.
pub fn compile_shared(
    analysis: &Analysis,
    view: &View,
    unit_bytes: usize,
    out: &Path,
    progress: &dyn Fn(usize, usize),
) -> Result<CompileReport, String> {
    let (_code, report) = build(
        Some((analysis, view, unit_bytes)),
        None,
        Some((out, TCC_OUTPUT_DLL)),
        progress,
    )?;
    Ok(report)
}

fn build(
    input: Option<(&Analysis, &View, usize)>,
    file: Option<&Path>,
    object: Option<(&Path, c_int)>,
    progress: &dyn Fn(usize, usize),
) -> Result<(NativeCode, CompileReport), String> {
    let mut report = CompileReport {
        units: 0,
        source_bytes: 0,
    };
    unsafe {
        let library = Library::new(library_path()).map_err(|e| format!("load libtcc: {e}"))?;
        let new = *library
            .get::<unsafe extern "C" fn() -> State>(b"tcc_new\0")
            .map_err(|e| e.to_string())?;
        let delete = *library
            .get::<unsafe extern "C" fn(State)>(b"tcc_delete\0")
            .map_err(|e| e.to_string())?;
        let set_output = *library
            .get::<unsafe extern "C" fn(State, c_int) -> c_int>(b"tcc_set_output_type\0")
            .map_err(|e| e.to_string())?;
        let set_options = *library
            .get::<unsafe extern "C" fn(State, *const c_char) -> c_int>(b"tcc_set_options\0")
            .map_err(|e| e.to_string())?;
        let set_error = *library
            .get::<unsafe extern "C" fn(
                State,
                *mut c_void,
                unsafe extern "C" fn(*mut c_void, *const c_char),
            )>(b"tcc_set_error_func\0")
            .map_err(|e| e.to_string())?;
        let compile_string = *library
            .get::<unsafe extern "C" fn(State, *const c_char) -> c_int>(b"tcc_compile_string\0")
            .map_err(|e| e.to_string())?;
        // The pinned TinyCC revision uses the one-argument relocate ABI.
        let relocate = *library
            .get::<unsafe extern "C" fn(State) -> c_int>(b"tcc_relocate\0")
            .map_err(|e| e.to_string())?;
        let get_symbol = *library
            .get::<unsafe extern "C" fn(State, *const c_char) -> *mut c_void>(b"tcc_get_symbol\0")
            .map_err(|e| e.to_string())?;

        let mut code = NativeCode {
            blocks: Vec::new(),
            state: std::ptr::null_mut(),
            delete,
            _library: library,
            errors: Box::new(String::new()),
        };
        // Declared after `code` so unwinding drops the lock before Drop runs.
        let _lock = COMPILER_LOCK.lock().map_err(|_| "compiler mutex poisoned")?;
        let state = new();
        if state.is_null() {
            return Err("libtcc could not allocate a context".into());
        }
        code.state = state;
        set_error(
            state,
            &mut *code.errors as *mut _ as *mut _,
            error_callback,
        );
        set_options(state, b"-std=c11 -nostdinc -nostdlib\0".as_ptr() as *const _);
        let output = object.map_or(TCC_OUTPUT_MEMORY, |(_, kind)| kind);
        if set_output(state, output) < 0 {
            return Err(format!("tcc_set_output_type: {}", code.errors));
        }

        if let Some((analysis, view, unit_bytes)) = input {
            let mut units = 0usize;
            let mut bytes = 0usize;
            let result = emit_c_chunked(analysis, view, unit_bytes, |source, done| {
                let source = source.replace("#include <stdint.h>", STDINT_SHIM);
                bytes += source.len();
                units += 1;
                let source = CString::new(source).map_err(|e| e.to_string())?;
                if compile_string(state, source.as_ptr()) < 0 {
                    return Err("C compilation failed".into());
                }
                progress(done, analysis.blocks.len());
                Ok(())
            });
            report.units = units;
            report.source_bytes = bytes;
            if let Err(error) = result {
                return Err(format!("{error}: {}", code.errors));
            }
        }

        if let Some(path) = file {
            let add = *code
                ._library
                .get::<unsafe extern "C" fn(State, *const c_char) -> c_int>(b"tcc_add_file\0")
                .map_err(|e| e.to_string())?;
            let path = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
            if add(state, path.as_ptr()) < 0 {
                return Err(format!("read cached object: {}", code.errors));
            }
        }

        if let Some((path, kind)) = object {
            let write = *code
                ._library
                .get::<unsafe extern "C" fn(State, *const c_char) -> c_int>(b"tcc_output_file\0")
                .map_err(|e| e.to_string())?;
            let name = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
            if write(state, name.as_ptr()) < 0 {
                return Err(format!("write output file: {}", code.errors));
            }
            drop(_lock);
            drop(code);
            // A shared object is the caller's to dlopen; an object file we
            // reload here so the caller gets runnable code either way.
            if kind == TCC_OUTPUT_DLL {
                return Ok((
                    NativeCode {
                        blocks: Vec::new(),
                        state: std::ptr::null_mut(),
                        delete,
                        _library: Library::new(library_path())
                            .map_err(|e| format!("load libtcc: {e}"))?,
                        errors: Box::new(String::new()),
                    },
                    report,
                ));
            }
            return load_object(path).map(|code| (code, report));
        }

        if relocate(state) < 0 {
            return Err(format!("tcc_relocate: {}", code.errors));
        }
        let blocks = get_symbol(state, b"rcg_blocks\0".as_ptr() as *const _) as *const RcgBlock;
        let count = get_symbol(state, b"rcg_block_count\0".as_ptr() as *const _) as *const u64;
        if blocks.is_null() || count.is_null() || *count > 4_000_000 {
            return Err("native block table missing or implausible".into());
        }
        if let Some((analysis, _, _)) = input {
            if *count as usize != analysis.blocks.len() {
                return Err(format!(
                    "block table inconsistent: {} compiled vs {} analyzed",
                    *count,
                    analysis.blocks.len()
                ));
            }
        }
        code.blocks = std::slice::from_raw_parts(blocks, *count as usize).to_vec();
        Ok((code, report))
    }
}
