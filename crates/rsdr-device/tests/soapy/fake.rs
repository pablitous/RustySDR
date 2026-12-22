//! Una biblioteca SoapySDR de mentira, con la misma interfaz en C (según `SoapySDR/Device.h` 0.8.1):
//! un equipo que solo tiene 2.5 y 10 MS/s y recibe una portadora en 100.3 MHz.
//! La compila `tests/soapy.rs`.

#![allow(non_snake_case, clippy::missing_safety_doc)]

use std::ffi::{CStr, CString, c_char, c_int, c_long, c_longlong, c_void};
use std::sync::Mutex;

const STATION: f64 = 100_300_000.0;

struct State {
    rate: f64,
    freq: f64,
    phase: f64,
    reads: u32,
    active: bool,
    open: i32,
    log: Vec<String>,
}

static S: Mutex<State> = Mutex::new(State {
    rate: 0.0,
    freq: 0.0,
    phase: 0.0,
    reads: 0,
    active: false,
    open: 0,
    log: Vec::new(),
});

#[repr(C)]
pub struct Kwargs {
    size: usize,
    keys: *mut *mut c_char,
    vals: *mut *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Range {
    min: f64,
    max: f64,
    step: f64,
}

type Dev = *mut c_void;
const DEV: Dev = 0x1000 as Dev;
const STREAM: *mut c_void = 0x2000 as *mut c_void;

fn log(s: String) {
    S.lock().unwrap().log.push(s);
}

unsafe fn text(p: *const c_char) -> String {
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn raw(s: &str) -> *mut c_char {
    CString::new(s).unwrap().into_raw()
}

fn list(items: &[&str], n: *mut usize) -> *mut *mut c_char {
    unsafe { *n = items.len() };
    let v: Box<[*mut c_char]> = items.iter().map(|s| raw(s)).collect();
    Box::into_raw(v).cast()
}

/// Lo que se le pidió al equipo hasta ahora, un pedido por línea (y lo borra).
#[unsafe(no_mangle)]
pub extern "C" fn fake_log() -> *mut c_char {
    let mut s = S.lock().unwrap();
    let all = s.log.join("\n");
    s.log.clear();
    raw(&all)
}

#[unsafe(no_mangle)]
pub extern "C" fn fake_open() -> c_int {
    S.lock().unwrap().open
}

#[unsafe(no_mangle)]
pub extern "C" fn SoapySDR_getABIVersion() -> *const c_char {
    c"0.8".as_ptr()
}
// Lo que se libera acá son textos y listas de rangos: en la prueba no importa perder esa memoria.
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDR_free(_p: *mut c_void) {}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SoapySDRStrings_clear(p: *mut *mut *mut c_char, n: usize) {
    unsafe {
        for i in 0..n {
            drop(CString::from_raw(*(*p).add(i)));
        }
        *p = std::ptr::null_mut();
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SoapySDRKwargsList_clear(p: *mut Kwargs, n: usize) {
    for i in 0..n {
        let k = unsafe { &mut *p.add(i) };
        unsafe {
            SoapySDRStrings_clear(&mut k.keys, k.size);
            SoapySDRStrings_clear(&mut k.vals, k.size);
        }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_lastError() -> *const c_char {
    c"no hay tal cosa".as_ptr()
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_enumerateStrArgs(_a: *const c_char, n: *mut usize) -> *mut Kwargs {
    let mut size = 0;
    let one = |pairs: &[(&str, &str)], size: &mut usize| {
        let keys: Vec<_> = pairs.iter().map(|p| p.0).collect();
        let vals: Vec<_> = pairs.iter().map(|p| p.1).collect();
        let keys = list(&keys, size);
        let vals = list(&vals, size);
        Kwargs {
            size: *size,
            keys,
            vals,
        }
    };
    let found = [
        one(&[("driver", "audio"), ("label", "Micrófono")], &mut size),
        one(
            &[("driver", "fake"), ("label", "Radio de prueba"), ("serial", "42")],
            &mut size,
        ),
    ];
    unsafe { *n = found.len() };
    Box::into_raw(Box::new(found)).cast()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SoapySDRDevice_makeStrArgs(a: *const c_char) -> Dev {
    let a = unsafe { text(a) };
    if !a.contains("driver=fake") {
        return std::ptr::null_mut();
    }
    let mut s = S.lock().unwrap();
    s.open += 1;
    s.log.push(format!("make {a}"));
    DEV
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_unmake(_d: Dev) -> c_int {
    let mut s = S.lock().unwrap();
    s.open -= 1;
    s.log.push("unmake".into());
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_getHardwareKey(_d: Dev) -> *mut c_char {
    raw("Radio")
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_getDriverKey(_d: Dev) -> *mut c_char {
    raw("fake")
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_listAntennas(
    _d: Dev,
    dir: c_int,
    _c: usize,
    n: *mut usize,
) -> *mut *mut c_char {
    assert_eq!(dir, 1);
    list(&["RX", "HF"], n)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SoapySDRDevice_setAntenna(
    _d: Dev,
    _r: c_int,
    _c: usize,
    name: *const c_char,
) -> c_int {
    let name = unsafe { text(name) };
    let ok = name == "RX" || name == "HF";
    log(format!("antenna {name}"));
    if ok { 0 } else { -1 }
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_hasDCOffsetMode(_d: Dev, _r: c_int, _c: usize) -> bool {
    false
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_setDCOffsetMode(_d: Dev, _r: c_int, _c: usize, _a: bool) -> c_int {
    -1
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_hasFrequencyCorrection(_d: Dev, _r: c_int, _c: usize) -> bool {
    false
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_setFrequencyCorrection(
    _d: Dev,
    _r: c_int,
    _c: usize,
    _v: f64,
) -> c_int {
    -1
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_listGains(
    _d: Dev,
    _r: c_int,
    _c: usize,
    n: *mut usize,
) -> *mut *mut c_char {
    list(&["LNA", "IF"], n)
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_getGainRange(_d: Dev, _r: c_int, _c: usize) -> Range {
    Range {
        min: -10.0,
        max: 70.0,
        step: 1.0,
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SoapySDRDevice_getGainElementRange(
    _d: Dev,
    _r: c_int,
    _c: usize,
    name: *const c_char,
) -> Range {
    let lna = unsafe { text(name) } == "LNA";
    Range {
        min: if lna { 0.0 } else { -10.0 },
        max: if lna { 30.0 } else { 40.0 },
        step: 1.0,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_hasGainMode(_d: Dev, _r: c_int, _c: usize) -> bool {
    true
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_setGainMode(_d: Dev, _r: c_int, _c: usize, a: bool) -> c_int {
    log(format!("agc {a}"));
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_setGain(_d: Dev, _r: c_int, _c: usize, v: f64) -> c_int {
    log(format!("gain {v}"));
    0
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SoapySDRDevice_setGainElement(
    _d: Dev,
    _r: c_int,
    _c: usize,
    name: *const c_char,
    v: f64,
) -> c_int {
    log(format!("gain {} {v}", unsafe { text(name) }));
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_setFrequency(
    _d: Dev,
    _r: c_int,
    _c: usize,
    v: f64,
    _k: *const Kwargs,
) -> c_int {
    S.lock().unwrap().freq = v;
    log(format!("freq {v:.0}"));
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_setSampleRate(_d: Dev, _r: c_int, _c: usize, v: f64) -> c_int {
    log(format!("rate {v:.0}"));
    if v != 2.5e6 && v != 10e6 {
        return -1;
    }
    S.lock().unwrap().rate = v;
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_getSampleRate(_d: Dev, _r: c_int, _c: usize) -> f64 {
    S.lock().unwrap().rate
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_getSampleRateRange(
    _d: Dev,
    _r: c_int,
    _c: usize,
    n: *mut usize,
) -> *mut Range {
    let one = |v: f64| Range {
        min: v,
        max: v,
        step: 0.0,
    };
    unsafe { *n = 2 };
    Box::into_raw(Box::new([one(2.5e6), one(10e6)])).cast()
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_setBandwidth(_d: Dev, _r: c_int, _c: usize, v: f64) -> c_int {
    log(format!("bandwidth {v:.0}"));
    0
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SoapySDRDevice_writeSetting(
    _d: Dev,
    k: *const c_char,
    v: *const c_char,
) -> c_int {
    log(unsafe { format!("setting {}={}", text(k), text(v)) });
    0
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SoapySDRDevice_setupStream(
    _d: Dev,
    dir: c_int,
    format: *const c_char,
    channels: *const usize,
    n: usize,
    _k: *const Kwargs,
) -> *mut c_void {
    unsafe {
        assert_eq!((dir, text(format).as_str(), n, *channels), (1, "CF32", 1, 0));
    }
    STREAM
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_closeStream(_d: Dev, s: *mut c_void) -> c_int {
    assert_eq!(s, STREAM);
    log("close".into());
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_activateStream(
    _d: Dev,
    _s: *mut c_void,
    _f: c_int,
    _t: c_longlong,
    _n: usize,
) -> c_int {
    S.lock().unwrap().active = true;
    0
}
#[unsafe(no_mangle)]
pub extern "C" fn SoapySDRDevice_deactivateStream(
    _d: Dev,
    _s: *mut c_void,
    _f: c_int,
    _t: c_longlong,
) -> c_int {
    S.lock().unwrap().active = false;
    0
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SoapySDRDevice_readStream(
    _d: Dev,
    s: *mut c_void,
    bufs: *const *mut c_void,
    n: usize,
    _f: *mut c_int,
    _t: *mut c_longlong,
    timeout: c_long,
) -> c_int {
    assert_eq!(s, STREAM);
    assert!(timeout > 0);
    let mut st = S.lock().unwrap();
    assert!(st.active);
    st.reads += 1;
    // De vez en cuando, un aviso de muestras perdidas o una espera vacía.
    match st.reads % 50 {
        20 => return -4,
        40 => return -1,
        _ => {}
    }
    let n = n.min(4096);
    let out = unsafe { std::slice::from_raw_parts_mut((*bufs).cast::<[f32; 2]>(), n) };
    let step = std::f64::consts::TAU * (STATION - st.freq) / st.rate;
    for o in out {
        *o = [st.phase.cos() as f32 * 0.5, st.phase.sin() as f32 * 0.5];
        st.phase = (st.phase + step) % std::f64::consts::TAU;
    }
    // A ritmo real, como un equipo.
    let wait = std::time::Duration::from_secs_f64(n as f64 / st.rate);
    drop(st);
    std::thread::sleep(wait);
    n as c_int
}
