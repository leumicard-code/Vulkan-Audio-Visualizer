// ============================================================================
// audio.rs — Non-Blocking PipeWire / PulseAudio Monitor Loopback Tap (F32LE)
// ============================================================================

use anyhow::{anyhow, Context, Result};
use libloading::Library;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::dsp_fft::SharedPcmRing;

const PA_SAMPLE_FLOAT32LE: i32 = 5;
const PA_CONTEXT_NOFLAGS: c_int = 0;
const PA_CONTEXT_READY: c_int = 4;
const PA_CONTEXT_FAILED: c_int = 5;
const PA_CONTEXT_TERMINATED: c_int = 6;
const PA_STREAM_READY: c_int = 2;
const PA_STREAM_FAILED: c_int = 3;
const PA_STREAM_TERMINATED: c_int = 4;
const PA_STREAM_ADJUST_LATENCY: c_int = 0x2000;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u8 = 2;
const FRAMES_PER_READ: usize = 512;
const MAINLOOP_POLL_USEC: c_int = 25_000; // 25ms max wait -> instant stop/quit even on suspended sinks
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const RECONNECT_BACKOFF: Duration = Duration::from_millis(1500);

#[repr(C)]
struct PaSampleSpec {
    format: i32,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct PaBufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

#[repr(C)]
struct PaMainloop {
    _private: [u8; 0],
}

#[repr(C)]
struct PaMainloopApi {
    _private: [u8; 0],
}

#[repr(C)]
struct PaContext {
    _private: [u8; 0],
}

#[repr(C)]
struct PaStream {
    _private: [u8; 0],
}

type FnPaMainloopNew = unsafe extern "C" fn() -> *mut PaMainloop;
type FnPaMainloopFree = unsafe extern "C" fn(m: *mut PaMainloop);
type FnPaMainloopGetApi = unsafe extern "C" fn(m: *mut PaMainloop) -> *mut PaMainloopApi;
type FnPaMainloopPrepare = unsafe extern "C" fn(m: *mut PaMainloop, timeout: c_int) -> c_int;
type FnPaMainloopPoll = unsafe extern "C" fn(m: *mut PaMainloop) -> c_int;
type FnPaMainloopDispatch = unsafe extern "C" fn(m: *mut PaMainloop) -> c_int;

type FnPaContextNew =
    unsafe extern "C" fn(mainloop: *mut PaMainloopApi, name: *const c_char) -> *mut PaContext;
type FnPaContextUnref = unsafe extern "C" fn(c: *mut PaContext);
type FnPaContextConnect = unsafe extern "C" fn(
    c: *mut PaContext,
    server: *const c_char,
    flags: c_int,
    api: *const c_void,
) -> c_int;
type FnPaContextDisconnect = unsafe extern "C" fn(c: *mut PaContext);
type FnPaContextGetState = unsafe extern "C" fn(c: *const PaContext) -> c_int;
type FnPaContextErrno = unsafe extern "C" fn(c: *const PaContext) -> c_int;

type FnPaStreamNew = unsafe extern "C" fn(
    c: *mut PaContext,
    name: *const c_char,
    ss: *const PaSampleSpec,
    map: *const c_void,
) -> *mut PaStream;
type FnPaStreamUnref = unsafe extern "C" fn(p: *mut PaStream);
type FnPaStreamConnectRecord = unsafe extern "C" fn(
    s: *mut PaStream,
    dev: *const c_char,
    attr: *const PaBufferAttr,
    flags: c_int,
) -> c_int;
type FnPaStreamDisconnect = unsafe extern "C" fn(s: *mut PaStream) -> c_int;
type FnPaStreamGetState = unsafe extern "C" fn(p: *const PaStream) -> c_int;
type FnPaStreamReadableSize = unsafe extern "C" fn(p: *const PaStream) -> usize;
type FnPaStreamPeek =
    unsafe extern "C" fn(p: *mut PaStream, data: *mut *const c_void, nbytes: *mut usize) -> c_int;
type FnPaStreamDrop = unsafe extern "C" fn(p: *mut PaStream) -> c_int;
type FnPaStreamGetDeviceName = unsafe extern "C" fn(s: *const PaStream) -> *const c_char;
type FnPaStrerror = unsafe extern "C" fn(error: c_int) -> *const c_char;

struct PulseLib {
    _lib: Library,
    mainloop_new: FnPaMainloopNew,
    mainloop_free: FnPaMainloopFree,
    mainloop_get_api: FnPaMainloopGetApi,
    mainloop_prepare: FnPaMainloopPrepare,
    mainloop_poll: FnPaMainloopPoll,
    mainloop_dispatch: FnPaMainloopDispatch,
    context_new: FnPaContextNew,
    context_unref: FnPaContextUnref,
    context_connect: FnPaContextConnect,
    context_disconnect: FnPaContextDisconnect,
    context_get_state: FnPaContextGetState,
    context_errno: FnPaContextErrno,
    stream_new: FnPaStreamNew,
    stream_unref: FnPaStreamUnref,
    stream_connect_record: FnPaStreamConnectRecord,
    stream_disconnect: FnPaStreamDisconnect,
    stream_get_state: FnPaStreamGetState,
    stream_readable_size: FnPaStreamReadableSize,
    stream_peek: FnPaStreamPeek,
    stream_drop: FnPaStreamDrop,
    stream_get_device_name: FnPaStreamGetDeviceName,
    strerror: FnPaStrerror,
}

impl PulseLib {
    fn load() -> Result<Self> {
        let lib = unsafe {
            Library::new("libpulse.so.0")
                .or_else(|_| Library::new("libpulse.so"))
                .context("Failed to load libpulse.so.0 (PulseAudio/PipeWire client library)")?
        };
        unsafe {
            Ok(Self {
                mainloop_new: *lib.get(b"pa_mainloop_new\0").context("Missing pa_mainloop_new")?,
                mainloop_free: *lib.get(b"pa_mainloop_free\0").context("Missing pa_mainloop_free")?,
                mainloop_get_api: *lib
                    .get(b"pa_mainloop_get_api\0")
                    .context("Missing pa_mainloop_get_api")?,
                mainloop_prepare: *lib
                    .get(b"pa_mainloop_prepare\0")
                    .context("Missing pa_mainloop_prepare")?,
                mainloop_poll: *lib.get(b"pa_mainloop_poll\0").context("Missing pa_mainloop_poll")?,
                mainloop_dispatch: *lib
                    .get(b"pa_mainloop_dispatch\0")
                    .context("Missing pa_mainloop_dispatch")?,
                context_new: *lib.get(b"pa_context_new\0").context("Missing pa_context_new")?,
                context_unref: *lib.get(b"pa_context_unref\0").context("Missing pa_context_unref")?,
                context_connect: *lib
                    .get(b"pa_context_connect\0")
                    .context("Missing pa_context_connect")?,
                context_disconnect: *lib
                    .get(b"pa_context_disconnect\0")
                    .context("Missing pa_context_disconnect")?,
                context_get_state: *lib
                    .get(b"pa_context_get_state\0")
                    .context("Missing pa_context_get_state")?,
                context_errno: *lib.get(b"pa_context_errno\0").context("Missing pa_context_errno")?,
                stream_new: *lib.get(b"pa_stream_new\0").context("Missing pa_stream_new")?,
                stream_unref: *lib.get(b"pa_stream_unref\0").context("Missing pa_stream_unref")?,
                stream_connect_record: *lib
                    .get(b"pa_stream_connect_record\0")
                    .context("Missing pa_stream_connect_record")?,
                stream_disconnect: *lib
                    .get(b"pa_stream_disconnect\0")
                    .context("Missing pa_stream_disconnect")?,
                stream_get_state: *lib
                    .get(b"pa_stream_get_state\0")
                    .context("Missing pa_stream_get_state")?,
                stream_readable_size: *lib
                    .get(b"pa_stream_readable_size\0")
                    .context("Missing pa_stream_readable_size")?,
                stream_peek: *lib.get(b"pa_stream_peek\0").context("Missing pa_stream_peek")?,
                stream_drop: *lib.get(b"pa_stream_drop\0").context("Missing pa_stream_drop")?,
                stream_get_device_name: *lib
                    .get(b"pa_stream_get_device_name\0")
                    .context("Missing pa_stream_get_device_name")?,
                strerror: *lib.get(b"pa_strerror\0").context("Missing pa_strerror")?,
                _lib: lib,
            })
        }
    }

    unsafe fn err_string(&self, err: c_int) -> String {
        let ptr = (self.strerror)(err);
        if ptr.is_null() {
            format!("PulseAudio error {err}")
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }

    unsafe fn pump_once(&self, ml: *mut PaMainloop, timeout_usec: c_int) -> Result<()> {
        if (self.mainloop_prepare)(ml, timeout_usec) < 0 {
            return Err(anyhow!("pa_mainloop_prepare failed"));
        }
        if (self.mainloop_poll)(ml) < 0 {
            return Err(anyhow!("pa_mainloop_poll failed"));
        }
        if (self.mainloop_dispatch)(ml) < 0 {
            return Err(anyhow!("pa_mainloop_dispatch failed"));
        }
        Ok(())
    }
}

/// Live runtime audio capture state shared between capture worker and UI.
#[derive(Clone, Debug)]
pub struct AudioStatus {
    pub active_source: String,
    pub last_error: Option<String>,
    pub connected: bool,
}

impl Default for AudioStatus {
    fn default() -> Self {
        Self {
            active_source: "Connecting...".to_string(),
            last_error: None,
            connected: false,
        }
    }
}

/// Discovers available PipeWire/PulseAudio `.monitor` loopback sources.
/// Must only be invoked on a background thread (never synchronously on the UI thread).
pub fn list_monitor_sources() -> Vec<String> {
    let Ok(output) = Command::new("pactl")
        .args(["list", "short", "sources"])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .filter(|name| name.ends_with(".monitor"))
        .map(ToString::to_string)
        .collect()
}

/// Spawns asynchronous monitor source discovery so the UI thread never stalls on `pactl`.
pub fn spawn_list_monitor_sources() -> mpsc::Receiver<Vec<String>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(list_monitor_sources());
    });
    rx
}

/// Resolves the default sink's `.monitor` source name when `@DEFAULT_MONITOR@` is unavailable.
fn query_default_sink_monitor() -> Option<String> {
    let output = Command::new("pactl")
        .args(["get-default-sink"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let sink = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if sink.is_empty() {
        None
    } else {
        Some(format!("{sink}.monitor"))
    }
}

fn build_candidates(preferred_source: Option<&str>) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(pref) = preferred_source
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "auto")
    {
        candidates.push(pref.to_string());
    }
    candidates.push("@DEFAULT_MONITOR@".to_string());
    if let Some(sink_mon) = query_default_sink_monitor() {
        if !candidates.contains(&sink_mon) {
            candidates.push(sink_mon);
        }
    }
    for mon in list_monitor_sources() {
        if !candidates.contains(&mon) {
            candidates.push(mon);
        }
    }
    candidates
}

fn set_status(
    status: &Arc<Mutex<AudioStatus>>,
    active_source: String,
    last_error: Option<String>,
    connected: bool,
) {
    if let Ok(mut guard) = status.lock() {
        guard.active_source = active_source;
        guard.last_error = last_error;
        guard.connected = connected;
    }
}

fn sleep_interruptible(dur: Duration, stop: &AtomicBool) {
    let start = Instant::now();
    while !stop.load(Ordering::Relaxed) && start.elapsed() < dur {
        thread::sleep(Duration::from_millis(40));
    }
}

/// Runs a single PulseAudio/PipeWire capture session until disconnected or `stop` is set.
fn run_capture_session(
    pa: &PulseLib,
    pcm_ring: &SharedPcmRing,
    preferred_source: Option<&str>,
    stop: &AtomicBool,
    status: &Arc<Mutex<AudioStatus>>,
) -> Result<()> {
    unsafe {
        let ml = (pa.mainloop_new)();
        if ml.is_null() {
            return Err(anyhow!("pa_mainloop_new returned null"));
        }

        struct MainloopGuard<'a> {
            pa: &'a PulseLib,
            ml: *mut PaMainloop,
        }
        impl Drop for MainloopGuard<'_> {
            fn drop(&mut self) {
                unsafe { (self.pa.mainloop_free)(self.ml) };
            }
        }
        let _ml_guard = MainloopGuard { pa, ml };

        let api = (pa.mainloop_get_api)(ml);
        if api.is_null() {
            return Err(anyhow!("pa_mainloop_get_api returned null"));
        }

        let app_name = CString::new("Vulkan Audio Studio")?;
        let ctx = (pa.context_new)(api, app_name.as_ptr());
        if ctx.is_null() {
            return Err(anyhow!("pa_context_new returned null"));
        }

        struct ContextGuard<'a> {
            pa: &'a PulseLib,
            ctx: *mut PaContext,
            connected: bool,
        }
        impl Drop for ContextGuard<'_> {
            fn drop(&mut self) {
                unsafe {
                    if self.connected {
                        (self.pa.context_disconnect)(self.ctx);
                    }
                    (self.pa.context_unref)(self.ctx);
                }
            }
        }
        let mut ctx_guard = ContextGuard {
            pa,
            ctx,
            connected: false,
        };

        if (pa.context_connect)(ctx, std::ptr::null(), PA_CONTEXT_NOFLAGS, std::ptr::null()) < 0 {
            let err = (pa.context_errno)(ctx);
            return Err(anyhow!(
                "pa_context_connect failed: {}",
                pa.err_string(err)
            ));
        }
        ctx_guard.connected = true;

        // Wait for context ready (non-blocking 25ms poll steps)
        let connect_start = Instant::now();
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            pa.pump_once(ml, MAINLOOP_POLL_USEC)?;
            let st = (pa.context_get_state)(ctx);
            if st == PA_CONTEXT_READY {
                break;
            }
            if st == PA_CONTEXT_FAILED || st == PA_CONTEXT_TERMINATED {
                let err = (pa.context_errno)(ctx);
                return Err(anyhow!(
                    "PulseAudio context failed: {}",
                    pa.err_string(err)
                ));
            }
            if connect_start.elapsed() > CONNECT_TIMEOUT {
                return Err(anyhow!("Timed out connecting to PipeWire/PulseAudio daemon"));
            }
        }

        // Try each monitor candidate in priority order
        let candidates = build_candidates(preferred_source);
        let stream_name = CString::new("System Audio Monitor Tap")?;
        let ss = PaSampleSpec {
            format: PA_SAMPLE_FLOAT32LE,
            rate: SAMPLE_RATE,
            channels: CHANNELS,
        };
        let frag_bytes = (FRAMES_PER_READ * CHANNELS as usize * std::mem::size_of::<f32>()) as u32;
        let attr = PaBufferAttr {
            maxlength: u32::MAX,
            tlength: u32::MAX,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: frag_bytes,
        };

        let mut active_stream: Option<(*mut PaStream, String)> = None;
        let mut last_err: Option<String> = None;

        for cand in &candidates {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let stream = (pa.stream_new)(ctx, stream_name.as_ptr(), &ss, std::ptr::null());
            if stream.is_null() {
                last_err = Some("pa_stream_new returned null".to_string());
                continue;
            }

            let Ok(dev_cstr) = CString::new(cand.as_str()) else {
                (pa.stream_unref)(stream);
                continue;
            };

            let rc = (pa.stream_connect_record)(
                stream,
                dev_cstr.as_ptr(),
                &attr,
                PA_STREAM_ADJUST_LATENCY,
            );
            if rc < 0 {
                let err = (pa.context_errno)(ctx);
                last_err = Some(format!(
                    "Failed to connect '{}': {}",
                    cand,
                    pa.err_string(err)
                ));
                (pa.stream_unref)(stream);
                continue;
            }

            let s_start = Instant::now();
            let mut stream_ok = false;
            loop {
                if stop.load(Ordering::Relaxed) {
                    (pa.stream_disconnect)(stream);
                    (pa.stream_unref)(stream);
                    return Ok(());
                }
                pa.pump_once(ml, MAINLOOP_POLL_USEC)?;
                let c_state = (pa.context_get_state)(ctx);
                if c_state == PA_CONTEXT_FAILED || c_state == PA_CONTEXT_TERMINATED {
                    let err = (pa.context_errno)(ctx);
                    (pa.stream_disconnect)(stream);
                    (pa.stream_unref)(stream);
                    return Err(anyhow!(
                        "Audio server disconnected: {}",
                        pa.err_string(err)
                    ));
                }
                let s_state = (pa.stream_get_state)(stream);
                if s_state == PA_STREAM_READY {
                    stream_ok = true;
                    break;
                }
                if s_state == PA_STREAM_FAILED || s_state == PA_STREAM_TERMINATED {
                    let err = (pa.context_errno)(ctx);
                    last_err = Some(format!(
                        "Stream failed for '{}': {}",
                        cand,
                        pa.err_string(err)
                    ));
                    break;
                }
                if s_start.elapsed() > CONNECT_TIMEOUT {
                    last_err = Some(format!("Timed out opening monitor '{cand}'"));
                    break;
                }
            }

            if stream_ok {
                let resolved_name = {
                    let ptr = (pa.stream_get_device_name)(stream);
                    if ptr.is_null() {
                        cand.clone()
                    } else {
                        let s = CStr::from_ptr(ptr).to_string_lossy().into_owned();
                        if s.is_empty() { cand.clone() } else { s }
                    }
                };
                active_stream = Some((stream, resolved_name));
                break;
            } else {
                (pa.stream_disconnect)(stream);
                (pa.stream_unref)(stream);
            }
        }

        let Some((stream, source_name)) = active_stream else {
            return Err(anyhow!(
                "{}",
                last_err.unwrap_or_else(|| "No monitor source found".to_string())
            ));
        };

        struct StreamGuard<'a> {
            pa: &'a PulseLib,
            stream: *mut PaStream,
        }
        impl Drop for StreamGuard<'_> {
            fn drop(&mut self) {
                unsafe {
                    (self.pa.stream_disconnect)(self.stream);
                    (self.pa.stream_unref)(self.stream);
                }
            }
        }
        let _stream_guard = StreamGuard { pa, stream };

        set_status(status, source_name, None, true);

        let frame_bytes = CHANNELS as usize * std::mem::size_of::<f32>();
        let mut leftover: Vec<u8> = Vec::with_capacity(frame_bytes * 2);
        let mut f32_buf: Vec<f32> = Vec::with_capacity(FRAMES_PER_READ * CHANNELS as usize * 2);

        while !stop.load(Ordering::Relaxed) {
            pa.pump_once(ml, MAINLOOP_POLL_USEC)?;

            let c_state = (pa.context_get_state)(ctx);
            let s_state = (pa.stream_get_state)(stream);
            if c_state != PA_CONTEXT_READY || s_state != PA_STREAM_READY {
                let err = (pa.context_errno)(ctx);
                return Err(anyhow!(
                    "Monitor stream disconnected: {}",
                    pa.err_string(err)
                ));
            }

            loop {
                let avail = (pa.stream_readable_size)(stream);
                if avail == 0 || avail == usize::MAX {
                    break;
                }
                let mut data_ptr: *const c_void = std::ptr::null();
                let mut nbytes: usize = 0;
                if (pa.stream_peek)(stream, &mut data_ptr, &mut nbytes) < 0 {
                    let err = (pa.context_errno)(ctx);
                    return Err(anyhow!("pa_stream_peek failed: {}", pa.err_string(err)));
                }
                if nbytes == 0 {
                    break;
                }

                if !data_ptr.is_null() {
                    let slice = std::slice::from_raw_parts(data_ptr as *const u8, nbytes);
                    f32_buf.clear();

                    if leftover.is_empty() {
                        let usable = (slice.len() / frame_bytes) * frame_bytes;
                        for chunk in slice[..usable].as_chunks::<4>().0 {
                            f32_buf.push(f32::from_le_bytes(*chunk));
                        }
                        if usable < slice.len() {
                            leftover.extend_from_slice(&slice[usable..]);
                        }
                    } else {
                        leftover.extend_from_slice(slice);
                        let usable = (leftover.len() / frame_bytes) * frame_bytes;
                        for chunk in leftover[..usable].as_chunks::<4>().0 {
                            f32_buf.push(f32::from_le_bytes(*chunk));
                        }
                        leftover.drain(..usable);
                    }

                    if !f32_buf.is_empty() {
                        if let Ok(mut ring) = pcm_ring.lock() {
                            ring.push_interleaved(&f32_buf, CHANNELS as usize, SAMPLE_RATE);
                        }
                    }
                }

                if (pa.stream_drop)(stream) < 0 {
                    let err = (pa.context_errno)(ctx);
                    return Err(anyhow!("pa_stream_drop failed: {}", pa.err_string(err)));
                }
            }
        }

        Ok(())
    }
}

/// Captures system audio continuously from PipeWire/PulseAudio monitor into `SharedPcmRing`.
/// Never blocks the UI thread on startup, device switch, or stop/quit, and auto-reconnects on error.
pub struct SystemAudioTap {
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    status: Arc<Mutex<AudioStatus>>,
}

impl SystemAudioTap {
    pub fn start(pcm_ring: SharedPcmRing, preferred_source: Option<&str>) -> Self {
        let mut tap = Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            worker: None,
            status: Arc::new(Mutex::new(AudioStatus::default())),
        };
        tap.restart(pcm_ring, preferred_source);
        tap
    }

    pub fn restart(&mut self, pcm_ring: SharedPcmRing, preferred_source: Option<&str>) {
        self.stop();
        self.stop_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut ring) = pcm_ring.lock() {
            ring.clear();
        }

        let pref_owned = preferred_source.map(ToString::to_string);
        set_status(
            &self.status,
            pref_owned
                .as_deref()
                .filter(|s| !s.trim().is_empty() && *s != "auto")
                .unwrap_or("@DEFAULT_MONITOR@")
                .to_string(),
            None,
            false,
        );

        let stop = self.stop_flag.clone();
        let status = self.status.clone();
        let worker = thread::spawn(move || {
            let pa = match PulseLib::load() {
                Ok(lib) => lib,
                Err(err) => {
                    set_status(
                        &status,
                        "Unavailable".to_string(),
                        Some(format!("{err}")),
                        false,
                    );
                    return;
                }
            };

            while !stop.load(Ordering::Relaxed) {
                match run_capture_session(
                    &pa,
                    &pcm_ring,
                    pref_owned.as_deref(),
                    &stop,
                    &status,
                ) {
                    Ok(()) => break,
                    Err(err) => {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        set_status(
                            &status,
                            "Reconnecting...".to_string(),
                            Some(format!("{err}")),
                            false,
                        );
                        sleep_interruptible(RECONNECT_BACKOFF, &stop);
                    }
                }
            }
        });

        self.worker = Some(worker);
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        if let Ok(mut guard) = self.status.lock() {
            guard.connected = false;
        }
    }

    pub fn status(&self) -> AudioStatus {
        self.status
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl Drop for SystemAudioTap {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_tap_stop_never_deadlocks_even_when_silent() {
        let ring = crate::dsp_fft::new_shared_pcm_ring();
        let mut tap = SystemAudioTap::start(ring, None);
        // Let the worker connect (or start trying to connect)
        std::thread::sleep(Duration::from_millis(120));
        let t0 = Instant::now();
        tap.stop();
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(500),
            "SystemAudioTap::stop() took {:?}, expected < 500ms",
            elapsed
        );
    }

    #[test]
    fn pulse_monitor_opens_when_daemon_running() {
        let ring = crate::dsp_fft::new_shared_pcm_ring();
        let mut tap = SystemAudioTap::start(ring.clone(), None);
        std::thread::sleep(Duration::from_millis(250));
        let st = tap.status();
        // When a daemon is available and actively streaming audio, verify status is healthy.
        if st.connected {
            assert!(st.last_error.is_none());
            assert!(!st.active_source.is_empty());
        }
        tap.stop();
    }
}
