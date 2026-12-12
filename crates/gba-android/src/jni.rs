//! The only Android-facing surface: a handful of static natives.
//!
//! Deliberately thin. Everything above this line is Kotlin's problem (a
//! surface to draw on, an audio sink, where a finger is) and everything below
//! it is the engine's; the boundary carries a frame of pixels, a frame of
//! samples and a key mask, and nothing else. Keeping it this small is what
//! makes the engine testable headlessly: the `m0-probe` binary drives exactly
//! the same code with no JVM in sight.
//!
//! One game runs at a time. The handle is a raw pointer to a leaked `Engine`,
//! and Kotlin is trusted to call `frame` from one thread only (its render
//! thread), which is how a GLSurfaceView works anyway.

use std::ffi::{c_char, c_int, CString};
use std::panic;
use std::path::Path;

use jni::objects::{JByteBuffer, JClass, JShortArray, JString};
use jni::sys::{jint, jlong};
use jni::JNIEnv;

use crate::engine::{self, Engine};
use crate::video;

const TAG: &str = "gba-recomp";

#[link(name = "log")]
extern "C" {
    fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

/// Android's ANDROID_LOG_INFO / ANDROID_LOG_ERROR.
fn logcat(prio: c_int, msg: &str) {
    if let (Ok(tag), Ok(text)) = (CString::new(TAG), CString::new(msg)) {
        unsafe { __android_log_write(prio, tag.as_ptr(), text.as_ptr()) };
    }
}

pub fn info(msg: &str) {
    logcat(4, msg);
}

pub fn error(msg: &str) {
    logcat(6, msg);
}

/// The release profile aborts on panic (it is what M0 measured), so a panic
/// is the end of the process either way. The hook is here so the reason
/// reaches logcat before the tombstone, instead of dying on stderr where no
/// app ever sees it.
fn install_panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            error(&format!("panic: {info}"));
            previous(info);
        }));
    });
}

fn handle(h: jlong) -> Option<&'static mut Engine> {
    if h == 0 {
        None
    } else {
        Some(unsafe { &mut *(h as *mut Engine) })
    }
}

fn jstr(env: &mut JNIEnv, s: &JString) -> Result<String, String> {
    env.get_string(s)
        .map(|s| s.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())
}

/// Open an image. Returns a handle, or 0 with the reason in `lastError`.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_open(
    mut env: JNIEnv,
    _class: JClass,
    rom: JString,
    dir: JString,
) -> jlong {
    install_panic_hook();
    let result = (|| {
        let rom = jstr(&mut env, &rom)?;
        let dir = jstr(&mut env, &dir)?;
        Engine::load(Path::new(&rom), Path::new(&dir))
    })();
    match result {
        Ok(engine) => {
            info(&format!("opened {}", engine.info()));
            Box::into_raw(Box::new(engine)) as jlong
        }
        Err(e) => {
            error(&format!("open failed: {e}"));
            engine::set_status("failed", e, 1, 1);
            0
        }
    }
}

/// Translate the game, or load an earlier translation. Blocking: call it off
/// the UI thread and poll [`Java_com_gbarecomp_port_Native_status`]. False
/// means the game will be interpreted, not that it is unplayable.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_prepare(
    _env: JNIEnv,
    _class: JClass,
    h: jlong,
) -> jint {
    match handle(h) {
        None => 0,
        Some(engine) => match engine.prepare() {
            Ok(()) => {
                // The peak is the number that decides which phones can
                // translate a game at all, so it is logged every time.
                info(&format!(
                    "prepared {} (peak {} MiB)",
                    engine.info(),
                    crate::host::peak_rss_kb() / 1024
                ));
                1
            }
            Err(e) => {
                error(&format!("prepare failed, interpreting: {e}"));
                0
            }
        },
    }
}

/// `phase|done|total|detail`, safe to call from any thread at any time.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_status<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jni::sys::jstring {
    match env.new_string(engine::status_line()) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Run one video frame: fill `pixels` (RGBA8888, 240x160, a direct buffer)
/// and return how many audio samples were written into `audio` (interleaved
/// stereo, 16-bit, 65536 Hz).
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_frame(
    env: JNIEnv,
    _class: JClass,
    h: jlong,
    keys: jint,
    pixels: JByteBuffer,
    audio: JShortArray,
) -> jint {
    let Some(engine) = handle(h) else {
        return -1;
    };
    engine.frame(keys as u16);

    let Ok(address) = env.get_direct_buffer_address(&pixels) else {
        error("frame: pixel buffer is not direct");
        return -1;
    };
    let Ok(capacity) = env.get_direct_buffer_capacity(&pixels) else {
        return -1;
    };
    let want = video::PIXELS * 4;
    if address.is_null() || capacity < want {
        error(&format!("frame: pixel buffer holds {capacity}, needs {want}"));
        return -1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(engine.pixels().as_ptr() as *const u8, address, want);
    }

    let samples = engine.audio();
    let room = env.get_array_length(&audio).unwrap_or(0) as usize;
    let n = samples.len().min(room);
    if n > 0 && env.set_short_array_region(&audio, 0, &samples[..n]).is_err() {
        return -1;
    }
    n as jint
}

/// `title|code|sha|save bytes|blocks|native share`.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_info<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    h: jlong,
) -> jni::sys::jstring {
    let text = handle(h).map_or_else(String::new, |e| e.info());
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// `fps|speed|native share|fallback entry points|RSS MiB`.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_stats<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    h: jlong,
) -> jni::sys::jstring {
    let text = handle(h).map_or_else(String::new, |e| e.stats());
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Flush the save and write down what this session learned. Called when the
/// player leaves the game, and from `onPause` so a kill does not lose a save.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_finish(
    _env: JNIEnv,
    _class: JClass,
    h: jlong,
) -> jint {
    match handle(h) {
        None => -1,
        Some(engine) => match engine.finish() {
            Ok(added) => {
                if added > 0 {
                    info(&format!("recorded {added} new entry points for next time"));
                }
                added as jint
            }
            Err(e) => {
                error(&format!("finish: {e}"));
                -1
            }
        },
    }
}

/// Put the machine in a slot. Returns what to tell the player, prefixed
/// `ok ` or `error `, which is the whole protocol: the UI shows the message
/// and does not decide anything itself.
///
/// Must be called from the thread that calls `frame`, like everything else
/// that touches the machine.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_saveState<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    h: jlong,
    slot: jint,
) -> jni::sys::jstring {
    let text = match handle(h) {
        None => "error no game is open".to_string(),
        Some(engine) => match engine.save_state(slot.max(0) as u32) {
            Ok(message) => {
                info(&message);
                format!("ok {message}")
            }
            Err(e) => {
                error(&format!("save state: {e}"));
                format!("error {e}")
            }
        },
    };
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Restore a slot. Same protocol as `saveState`. A refused state leaves the
/// game running exactly as it was.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_loadState<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    h: jlong,
    slot: jint,
) -> jni::sys::jstring {
    let text = match handle(h) {
        None => "error no game is open".to_string(),
        Some(engine) => match engine.load_state(slot.max(0) as u32) {
            Ok(message) => {
                info(&message);
                format!("ok {message}")
            }
            Err(e) => {
                error(&format!("load state: {e}"));
                format!("error {e}")
            }
        },
    };
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// `slot|frames|unix seconds|bytes` per slot, `;` between them. Reads the
/// headers only, so the menu can be built without loading half a megabyte
/// four times.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_stateSlots<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    h: jlong,
) -> jni::sys::jstring {
    let text = handle(h).map_or_else(String::new, |e| e.state_slots());
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

/// Free the engine. The handle must not be used again.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_close(
    _env: JNIEnv,
    _class: JClass,
    h: jlong,
) {
    if h != 0 {
        let mut engine = unsafe { Box::from_raw(h as *mut Engine) };
        let _ = engine.finish();
        info("closed");
    }
}

/// Pin the emulation thread to the fastest cores and report which ones, or
/// the reason it could not. Worth 20-40% on a big.LITTLE phone.
#[no_mangle]
pub extern "system" fn Java_com_gbarecomp_port_Native_pinBigCores<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jni::sys::jstring {
    let text = match crate::host::pin_fastest_cores() {
        Ok(cores) => format!("pinned to {cores:?}"),
        Err(e) => format!("not pinned: {e}"),
    };
    info(&text);
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
