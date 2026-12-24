//! Cualquier SDR que tenga un módulo de [SoapySDR](https://github.com/pothosware/SoapySDR): SDRplay,
//! Airspy, HackRF, LimeSDR, PlutoSDR, BladeRF, USRP…
//!
//! La biblioteca se busca al usarla, y no al compilar: RustySDR anda igual donde no está instalada.
//! Hace falta la versión 0.8 (la 0.7 abre los flujos de otra manera).

use crate::{Complex32, DeviceError, DeviceOptions, SdrDevice};
use libloading::Library;
use rsdr_core::{Hz, Text, text};
use rsdr_dsp::resample::IqResampler;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_long, c_longlong, c_void};
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};

const RX: c_int = 1;
const CHANNEL: usize = 0;
const TIMEOUT: c_int = -1;
const CORRUPTION: c_int = -3;
const OVERFLOW: c_int = -4;
/// Cuánto se espera cada tramo, y cuántas esperas vacías se toleran (en total, 5 s).
const WAIT_US: c_long = 500_000;
const MAX_WAITS: u32 = 10;

#[repr(C)]
struct Kwargs {
    size: usize,
    keys: *mut *mut c_char,
    vals: *mut *mut c_char,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Range {
    min: c_double,
    max: c_double,
    step: c_double,
}

type Dev = *mut c_void;
type Stream = *mut c_void;

/// Las funciones de la biblioteca que se usan. Los nombres son los de `SoapySDR/Device.h`.
macro_rules! api {
    ($($field:ident = $symbol:literal: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Api {
            $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            // Tiene que vivir tanto como los punteros de arriba.
            _library: Library,
        }
        impl Api {
            /// # Safety
            /// La biblioteca tiene que ser SoapySDR 0.8.
            unsafe fn from(library: Library) -> Result<Self, libloading::Error> {
                Ok(Self {
                    $($field: *unsafe { library.get($symbol)? },)*
                    _library: library,
                })
            }
        }
    };
}

api! {
    abi_version = b"SoapySDR_getABIVersion\0": fn() -> *const c_char;
    free = b"SoapySDR_free\0": fn(*mut c_void);
    clear_strings = b"SoapySDRStrings_clear\0": fn(*mut *mut *mut c_char, usize);
    clear_list = b"SoapySDRKwargsList_clear\0": fn(*mut Kwargs, usize);
    last_error = b"SoapySDRDevice_lastError\0": fn() -> *const c_char;
    enumerate = b"SoapySDRDevice_enumerateStrArgs\0": fn(*const c_char, *mut usize) -> *mut Kwargs;
    make = b"SoapySDRDevice_makeStrArgs\0": fn(*const c_char) -> Dev;
    unmake = b"SoapySDRDevice_unmake\0": fn(Dev) -> c_int;
    hardware = b"SoapySDRDevice_getHardwareKey\0": fn(Dev) -> *mut c_char;
    driver = b"SoapySDRDevice_getDriverKey\0": fn(Dev) -> *mut c_char;
    antennas = b"SoapySDRDevice_listAntennas\0": fn(Dev, c_int, usize, *mut usize) -> *mut *mut c_char;
    set_antenna = b"SoapySDRDevice_setAntenna\0": fn(Dev, c_int, usize, *const c_char) -> c_int;
    has_dc_mode = b"SoapySDRDevice_hasDCOffsetMode\0": fn(Dev, c_int, usize) -> bool;
    set_dc_mode = b"SoapySDRDevice_setDCOffsetMode\0": fn(Dev, c_int, usize, bool) -> c_int;
    has_correction = b"SoapySDRDevice_hasFrequencyCorrection\0": fn(Dev, c_int, usize) -> bool;
    set_correction = b"SoapySDRDevice_setFrequencyCorrection\0": fn(Dev, c_int, usize, c_double) -> c_int;
    gains = b"SoapySDRDevice_listGains\0": fn(Dev, c_int, usize, *mut usize) -> *mut *mut c_char;
    gain_range = b"SoapySDRDevice_getGainRange\0": fn(Dev, c_int, usize) -> Range;
    element_range = b"SoapySDRDevice_getGainElementRange\0": fn(Dev, c_int, usize, *const c_char) -> Range;
    has_agc = b"SoapySDRDevice_hasGainMode\0": fn(Dev, c_int, usize) -> bool;
    set_agc = b"SoapySDRDevice_setGainMode\0": fn(Dev, c_int, usize, bool) -> c_int;
    set_gain = b"SoapySDRDevice_setGain\0": fn(Dev, c_int, usize, c_double) -> c_int;
    set_element = b"SoapySDRDevice_setGainElement\0": fn(Dev, c_int, usize, *const c_char, c_double) -> c_int;
    set_frequency = b"SoapySDRDevice_setFrequency\0": fn(Dev, c_int, usize, c_double, *const Kwargs) -> c_int;
    set_rate = b"SoapySDRDevice_setSampleRate\0": fn(Dev, c_int, usize, c_double) -> c_int;
    get_rate = b"SoapySDRDevice_getSampleRate\0": fn(Dev, c_int, usize) -> c_double;
    rates = b"SoapySDRDevice_getSampleRateRange\0": fn(Dev, c_int, usize, *mut usize) -> *mut Range;
    set_bandwidth = b"SoapySDRDevice_setBandwidth\0": fn(Dev, c_int, usize, c_double) -> c_int;
    write_setting = b"SoapySDRDevice_writeSetting\0": fn(Dev, *const c_char, *const c_char) -> c_int;
    setup = b"SoapySDRDevice_setupStream\0": fn(Dev, c_int, *const c_char, *const usize, usize, *const Kwargs) -> Stream;
    close = b"SoapySDRDevice_closeStream\0": fn(Dev, Stream) -> c_int;
    activate = b"SoapySDRDevice_activateStream\0": fn(Dev, Stream, c_int, c_longlong, usize) -> c_int;
    deactivate = b"SoapySDRDevice_deactivateStream\0": fn(Dev, Stream, c_int, c_longlong) -> c_int;
    read = b"SoapySDRDevice_readStream\0": fn(Dev, Stream, *const *mut c_void, usize, *mut c_int, *mut c_longlong, c_long) -> c_int;
}

fn candidates() -> Vec<String> {
    if let Ok(p) = std::env::var("RSDR_SOAPY_LIB") {
        return vec![p];
    }
    let list: &[&str] = if cfg!(windows) {
        &[
            "SoapySDR.dll",
            r"C:\Program Files\PothosSDR\bin\SoapySDR.dll",
            r"C:\Program Files\SoapySDR\bin\SoapySDR.dll",
        ]
    } else if cfg!(target_os = "macos") {
        &[
            "libSoapySDR.dylib",
            "/opt/homebrew/lib/libSoapySDR.dylib",
            "/usr/local/lib/libSoapySDR.dylib",
            // MacPorts, de donde sale el módulo de SDRplay.
            "/opt/local/lib/libSoapySDR.dylib",
        ]
    } else {
        &[
            "libSoapySDR.so.0.8",
            "libSoapySDR.so",
            "/usr/local/lib/libSoapySDR.so",
        ]
    };
    list.iter().map(|s| s.to_string()).collect()
}

/// # Safety
/// Cargar una biblioteca ejecuta su código de inicio: tiene que ser la que instaló el usuario.
unsafe fn open_library(path: &str) -> Result<Library, libloading::Error> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{LOAD_WITH_ALTERED_SEARCH_PATH, Library as Win};
        // Con la ruta entera, sus dependencias se buscan en su propia carpeta.
        if std::path::Path::new(path).is_absolute() {
            return unsafe { Win::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH) }
                .map(Library::from);
        }
    }
    unsafe { Library::new(path) }
}

fn load() -> Result<Api, Text> {
    load_from(candidates())
}

fn load_from(paths: Vec<String>) -> Result<Api, Text> {
    let mut broken = None;
    for path in paths {
        // SAFETY: son las rutas de instalación de SoapySDR; la versión se comprueba abajo.
        let library = match unsafe { open_library(&path) } {
            Ok(library) => library,
            Err(e) => {
                // Está, pero no carga: es de otro procesador, le falta algo o el sistema no la deja.
                if std::path::Path::new(&path).is_file() {
                    tracing::warn!("no se pudo cargar {path}: {e}");
                    broken.get_or_insert(text!(
                        "la biblioteca SoapySDR de {path} no se pudo cargar: {e}",
                        "the SoapySDR library at {path} could not be loaded: {e}"
                    ));
                }
                continue;
            }
        };
        let api = unsafe { Api::from(library) }.map_err(|e| {
            text!(
                "la biblioteca SoapySDR de {path} no sirve: {e}",
                "the SoapySDR library at {path} cannot be used: {e}"
            )
        })?;
        let version = unsafe { CStr::from_ptr((api.abi_version)()) }
            .to_string_lossy()
            .into_owned();
        if !version.starts_with("0.8") {
            return Err(text!(
                "hace falta SoapySDR 0.8 y está instalada la {version}",
                "SoapySDR 0.8 is needed and {version} is installed"
            ));
        }
        tracing::info!("SoapySDR {version}: {path}");
        return Ok(api);
    }
    Err(broken.unwrap_or_else(|| text!("SoapySDR no está instalado", "SoapySDR is not installed")))
}

/// La biblioteca, si se pudo cargar. Si falta se vuelve a buscar la próxima vez, por si la instalan.
fn api() -> Result<&'static Api, Text> {
    static API: OnceLock<Api> = OnceLock::new();
    static LOADING: Mutex<()> = Mutex::new(());
    if let Some(a) = API.get() {
        return Ok(a);
    }
    let _one = LOADING.lock().unwrap();
    if let Some(a) = API.get() {
        return Ok(a);
    }
    let loaded = load()?;
    Ok(API.get_or_init(|| loaded))
}

fn err(t: Text) -> DeviceError {
    DeviceError::Device(Text {
        es: format!("SoapySDR: {}", t.es),
        en: format!("SoapySDR: {}", t.en),
    })
}

fn c(s: &str) -> CString {
    CString::new(s.replace('\0', "")).expect("sin ceros")
}

impl Api {
    /// Copia un texto que hay que liberar.
    fn take(&self, p: *mut c_char) -> String {
        if p.is_null() {
            return String::new();
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { (self.free)(p.cast()) };
        s
    }

    fn take_list(&self, mut p: *mut *mut c_char, n: usize) -> Vec<String> {
        if p.is_null() {
            return Vec::new();
        }
        let list = (0..n)
            .map(|i| unsafe { CStr::from_ptr(*p.add(i)) })
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        unsafe { (self.clear_strings)(&mut p, n) };
        list
    }

    fn problem(&self) -> String {
        let p = unsafe { (self.last_error)() };
        let s = if p.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        };
        if s.is_empty() { "?".into() } else { s }
    }

    fn check(&self, code: c_int, what_es: &str, what_en: &str) -> Result<(), DeviceError> {
        if code == 0 {
            return Ok(());
        }
        let e = self.problem();
        Err(err(text!(
            "no se pudo {what_es}: {e}",
            "could not {what_en}: {e}"
        )))
    }
}

/// Un equipo encontrado.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub label: String,
    /// Lo que va después de `soapy:` en la configuración.
    pub args: String,
}

/// Los equipos conectados (puede tardar unos segundos).
pub fn find() -> Result<Vec<Found>, Text> {
    let api = api()?;
    let mut n = 0;
    let list = unsafe { (api.enumerate)(c"".as_ptr(), &mut n) };
    if list.is_null() {
        return Ok(Vec::new());
    }
    let text = |p: *mut c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let found = (0..n)
        .filter_map(|i| {
            let k = unsafe { &*list.add(i) };
            let pairs = (0..k.size)
                .map(|j| unsafe { (text(*k.keys.add(j)), text(*k.vals.add(j))) })
                .collect();
            describe(&pairs)
        })
        .collect();
    unsafe { (api.clear_list)(list, n) };
    Ok(found)
}

/// Cómo mostrar un equipo y cómo volver a abrir justo ese. `None` para los que no son una radio.
fn describe(pairs: &BTreeMap<String, String>) -> Option<Found> {
    let driver = pairs.get("driver")?;
    if matches!(driver.as_str(), "audio" | "null") {
        return None;
    }
    let mut args = format!("driver={driver}");
    // Con el número de serie alcanza; sin él, todo lo que lo distinga.
    let serial = pairs.contains_key("serial");
    for (k, v) in pairs {
        let useful = k == "serial" || k.starts_with("remote") || !serial;
        if useful && !matches!(k.as_str(), "driver" | "label") && !v.contains([',', '=']) {
            args.push_str(&format!(",{k}={v}"));
        }
    }
    Some(Found {
        label: pairs.get("label").unwrap_or(driver).clone(),
        args,
    })
}

/// Lo que ofrece un equipo, para la pantalla de configuración. Se conoce al abrirlo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Abilities {
    pub args: String,
    pub hardware: String,
    pub antennas: Vec<String>,
    /// Ganancia total: mínimo y máximo.
    pub gain: (f64, f64),
    /// Etapas de ganancia: nombre, mínimo y máximo.
    pub stages: Vec<(String, f64, f64)>,
    pub agc: bool,
    /// Anchos de banda: cada uno, o de tanto a tanto.
    pub rates: Vec<(f64, f64)>,
}

static KNOWN: Mutex<Vec<Abilities>> = Mutex::new(Vec::new());

/// Lo que ofrece un equipo. Si no se usó desde que arrancó RustySDR, lo abre un momento.
pub fn abilities(args: &str) -> Result<Abilities, Text> {
    let args = args.trim();
    let known = || {
        KNOWN
            .lock()
            .unwrap()
            .iter()
            .find(|a| a.args == args)
            .cloned()
    };
    if let Some(a) = known() {
        return Ok(a);
    }
    let device = SoapyDevice::new(args, DeviceOptions::default());
    let open = device.connect(api()?).map_err(|e| e.text())?;
    Ok(open.abilities.clone())
}

/// La tasa del equipo con la que se obtiene `wanted`: la misma o, si no la tiene, la menor que la
/// supere (después se remuestrea).
fn pick_rate(ranges: &[(f64, f64)], wanted: f64) -> Option<f64> {
    let near = |a: f64, b: f64| (a - b).abs() <= 1.0;
    ranges
        .iter()
        .filter_map(|&(lo, hi)| {
            if (lo <= wanted && wanted <= hi) || near(lo, wanted) || near(hi, wanted) {
                Some(wanted)
            } else if lo > wanted {
                Some(lo)
            } else {
                None
            }
        })
        .min_by(f64::total_cmp)
}

struct Open {
    dev: Dev,
    stream: Stream,
    name: String,
    abilities: Abilities,
    has_correction: bool,
    /// Tasa del equipo, y el remuestreo si no es la pedida.
    rate: f64,
    resampler: Option<IqResampler>,
    ready: Vec<Complex32>,
}

// SAFETY: el dispositivo lo usa un solo hilo por vez (`&mut self`), y SoapySDR permite usarlo desde un
// hilo distinto del que lo abrió.
unsafe impl Send for Open {}

pub struct SoapyDevice {
    args: String,
    opts: DeviceOptions,
    open: Option<Open>,
}

impl SoapyDevice {
    pub fn new(args: &str, opts: DeviceOptions) -> Self {
        Self {
            args: args.trim().to_string(),
            opts,
            open: None,
        }
    }

    fn connect(&self, api: &'static Api) -> Result<Open, DeviceError> {
        let dev = unsafe { (api.make)(c(&self.args).as_ptr()) };
        if dev.is_null() {
            let e = api.problem();
            let args = &self.args;
            return Err(err(text!(
                "no se pudo abrir {args:?}: {e}",
                "could not open {args:?}: {e}"
            )));
        }
        // Desde acá, si algo falla, `Drop` lo cierra.
        let mut open = Open {
            dev,
            stream: null_mut(),
            name: String::new(),
            abilities: Abilities::default(),
            has_correction: unsafe { (api.has_correction)(dev, RX, CHANNEL) },
            rate: 0.0,
            resampler: None,
            ready: Vec::new(),
        };
        let mut n = 0;
        let antennas = unsafe { (api.antennas)(dev, RX, CHANNEL, &mut n) };
        let antennas = api.take_list(antennas, n);
        n = 0;
        let stages = unsafe { (api.gains)(dev, RX, CHANNEL, &mut n) };
        let stages = api
            .take_list(stages, n)
            .into_iter()
            .map(|name| {
                let r = unsafe { (api.element_range)(dev, RX, CHANNEL, c(&name).as_ptr()) };
                (name, r.min, r.max)
            })
            .collect();
        n = 0;
        let list = unsafe { (api.rates)(dev, RX, CHANNEL, &mut n) };
        let rates = if list.is_null() {
            Vec::new()
        } else {
            let r = unsafe { std::slice::from_raw_parts(list, n) };
            let rates = r.iter().map(|r| (r.min, r.max)).collect();
            unsafe { (api.free)(list.cast()) };
            rates
        };
        let total = unsafe { (api.gain_range)(dev, RX, CHANNEL) };
        let hardware = api.take(unsafe { (api.hardware)(dev) });
        let driver = api.take(unsafe { (api.driver)(dev) });
        open.name = match (driver.as_str(), hardware.as_str()) {
            (d, "") => d.into(),
            ("", h) => h.into(),
            (d, h) if d.eq_ignore_ascii_case(h) => h.into(),
            (d, h) => format!("{h} ({d})"),
        };
        open.abilities = Abilities {
            args: self.args.clone(),
            hardware: open.name.clone(),
            antennas,
            gain: (total.min, total.max),
            stages,
            agc: unsafe { (api.has_agc)(dev, RX, CHANNEL) },
            rates,
        };
        {
            let mut known = KNOWN.lock().unwrap();
            known.retain(|a| a.args != self.args);
            known.push(open.abilities.clone());
        }

        if let Some(a) = self.opts.antenna.as_deref().filter(|a| !a.is_empty()) {
            let code = unsafe { (api.set_antenna)(dev, RX, CHANNEL, c(a).as_ptr()) };
            api.check(code, "elegir la antena", "select the antenna")?;
        }
        if unsafe { (api.has_dc_mode)(dev, RX, CHANNEL) } {
            unsafe { (api.set_dc_mode)(dev, RX, CHANNEL, true) };
        }
        if open.has_correction && self.opts.ppm != 0 {
            unsafe { (api.set_correction)(dev, RX, CHANNEL, f64::from(self.opts.ppm)) };
        }
        if self.opts.bias_tee {
            // Cada módulo le puso su nombre; los que no lo conocen lo ignoran.
            for key in ["biastee", "biasT_ctrl", "bias_tx"] {
                unsafe { (api.write_setting)(dev, c(key).as_ptr(), c"true".as_ptr()) };
            }
        }
        for (key, value) in &self.opts.settings {
            let code = unsafe { (api.write_setting)(dev, c(key).as_ptr(), c(value).as_ptr()) };
            if code != 0 {
                tracing::warn!("SoapySDR: opción {key}={value}: {}", api.problem());
            }
        }
        self.apply_gain(api, &open)?;
        tracing::info!("SoapySDR: {} abierto", open.name);
        Ok(open)
    }

    fn apply_gain(&self, api: &Api, open: &Open) -> Result<(), DeviceError> {
        let dev = open.dev;
        let has_agc = open.abilities.agc;
        match self.opts.gain_db {
            None if has_agc => {
                let code = unsafe { (api.set_agc)(dev, RX, CHANNEL, true) };
                api.check(
                    code,
                    "activar la ganancia automática",
                    "turn on automatic gain",
                )?;
            }
            gain => {
                if has_agc {
                    unsafe { (api.set_agc)(dev, RX, CHANNEL, false) };
                }
                // Sin AGC, «automática» es la mitad de lo que tiene.
                let (lo, hi) = open.abilities.gain;
                let db = gain.map_or((lo + hi) / 2.0, f64::from);
                let db = if lo < hi { db.clamp(lo, hi) } else { db };
                let code = unsafe { (api.set_gain)(dev, RX, CHANNEL, db) };
                api.check(code, "fijar la ganancia", "set the gain")?;
            }
        }
        for (name, db) in &self.opts.gains {
            let name_c = c(name);
            let code =
                unsafe { (api.set_element)(dev, RX, CHANNEL, name_c.as_ptr(), f64::from(*db)) };
            if code != 0 {
                tracing::warn!("SoapySDR: ganancia {name}: {}", api.problem());
            }
        }
        Ok(())
    }

    fn start_stream(
        api: &Api,
        open: &mut Open,
        wanted: f64,
        center: f64,
    ) -> Result<(), DeviceError> {
        open.stop_stream(api);
        let rates = &open.abilities.rates;
        let rate = if rates.is_empty() {
            wanted
        } else {
            pick_rate(rates, wanted).ok_or_else(|| {
                let max = Hz(rates.iter().map(|r| r.1).fold(0.0, f64::max) as u64);
                let wanted = Hz(wanted as u64);
                err(text!(
                    "el perfil pide {wanted} de ancho y este equipo llega a {max}",
                    "the profile asks for {wanted} of bandwidth and this device reaches {max}"
                ))
            })?
        };
        let dev = open.dev;
        let code = unsafe { (api.set_rate)(dev, RX, CHANNEL, rate) };
        api.check(code, "fijar el ancho de banda", "set the sample rate")?;
        open.rate = unsafe { (api.get_rate)(dev, RX, CHANNEL) };
        if open.rate.is_nan() || open.rate <= 0.0 {
            open.rate = rate;
        }
        // Estos no ajustan solos el filtro de entrada a la tasa.
        let own = open.name.to_ascii_lowercase();
        if ["lime", "pluto", "blade", "uhd", "usrp", "b200", "xtrx"]
            .iter()
            .any(|n| own.contains(n))
        {
            unsafe { (api.set_bandwidth)(dev, RX, CHANNEL, wanted) };
        }
        // Después de la tasa: hay equipos que al cambiarla mueven la sintonía.
        let code = unsafe { (api.set_frequency)(dev, RX, CHANNEL, center, null()) };
        api.check(code, "sintonizar", "tune")?;
        open.ready.clear();
        open.resampler = ((open.rate - wanted).abs() > 1.0)
            .then(|| IqResampler::new(open.rate.round() as u64, wanted.round() as u64));
        if open.resampler.is_some() {
            tracing::info!(
                "{}: {} para obtener {}",
                open.name,
                Hz(open.rate as u64),
                Hz(wanted as u64)
            );
        }
        let channel = CHANNEL;
        open.stream = unsafe { (api.setup)(dev, RX, c"CF32".as_ptr(), &channel, 1, null()) };
        if open.stream.is_null() {
            return api.check(-1, "preparar la recepción", "set up the stream");
        }
        let code = unsafe { (api.activate)(dev, open.stream, 0, 0, 0) };
        api.check(code, "empezar a recibir", "start receiving")
    }

    fn not_open() -> DeviceError {
        err(text!(
            "el dispositivo no está abierto",
            "the device is not open"
        ))
    }
}

impl Open {
    fn stop_stream(&mut self, api: &Api) {
        if !self.stream.is_null() {
            unsafe {
                (api.deactivate)(self.dev, self.stream, 0, 0);
                (api.close)(self.dev, self.stream);
            }
            self.stream = null_mut();
        }
    }

    fn read_raw(&mut self, api: &Api, buf: &mut [Complex32]) -> Result<usize, DeviceError> {
        let mut waits = 0;
        loop {
            let ptr: *mut c_void = buf.as_mut_ptr().cast();
            let (mut flags, mut time) = (0, 0);
            let n = unsafe {
                (api.read)(
                    self.dev,
                    self.stream,
                    &ptr,
                    buf.len(),
                    &mut flags,
                    &mut time,
                    WAIT_US,
                )
            };
            match n {
                n if n > 0 => return Ok((n as usize).min(buf.len())),
                // Se perdieron muestras: se sigue con las que vienen.
                OVERFLOW | CORRUPTION => {}
                0 | TIMEOUT => {
                    waits += 1;
                    if waits >= MAX_WAITS {
                        return Err(err(text!(
                            "el dispositivo dejó de mandar datos",
                            "the device stopped sending data"
                        )));
                    }
                }
                code => {
                    return Err(err(text!(
                        "se cortó la recepción (código {code})",
                        "reception stopped (code {code})"
                    )));
                }
            }
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Ok(api) = api() {
            self.stop_stream(api);
            unsafe { (api.unmake)(self.dev) };
        }
    }
}

impl SdrDevice for SoapyDevice {
    fn name(&self) -> String {
        match &self.open {
            Some(o) => o.name.clone(),
            None => format!("SoapySDR {}", self.args),
        }
    }

    fn configure(&mut self, center: Hz, sample_rate: Hz) -> Result<(), DeviceError> {
        let api = api().map_err(err)?;
        let mut open = match self.open.take() {
            Some(o) => o,
            None => self.connect(api)?,
        };
        let mut hz = center.0 as f64;
        if !open.has_correction {
            hz /= 1.0 + f64::from(self.opts.ppm) * 1e-6;
        }
        Self::start_stream(api, &mut open, sample_rate.0 as f64, hz)?;
        self.open = Some(open);
        Ok(())
    }

    fn read(&mut self, buf: &mut [Complex32]) -> Result<usize, DeviceError> {
        let api = api().map_err(err)?;
        let open = self.open.as_mut().ok_or_else(Self::not_open)?;
        let mut filled = 0;
        if open.resampler.is_none() {
            while filled < buf.len() {
                filled += open.read_raw(api, &mut buf[filled..])?;
            }
            return Ok(filled);
        }
        let mut raw = vec![Complex32::default(); 16_384];
        while open.ready.len() < buf.len() {
            let n = open.read_raw(api, &mut raw)?;
            if let Some(r) = &mut open.resampler {
                r.process(&raw[..n], &mut open.ready);
            }
        }
        buf.copy_from_slice(&open.ready[..buf.len()]);
        open.ready.drain(..buf.len());
        Ok(buf.len())
    }

    fn stop(&mut self) {
        self.open = None;
    }

    fn set_gain(&mut self, gain_db: Option<f32>) -> Result<(), DeviceError> {
        if gain_db == self.opts.gain_db {
            return Ok(());
        }
        self.opts.gain_db = gain_db;
        match &self.open {
            Some(open) => self.apply_gain(api().map_err(err)?, open),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_that_cannot_load_is_not_missing() {
        // Un archivo que existe y no es una biblioteca.
        let here = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").to_string();
        let missing = "/no/existe/libSoapySDR".to_string();
        let error = |paths| load_from(paths).err().unwrap().es;
        assert!(error(vec![missing.clone()]).contains("no está instalado"));
        let broken = error(vec![here.clone(), missing]);
        assert!(broken.contains("no se pudo cargar") && broken.contains(&here));
    }

    #[test]
    fn picks_the_closest_rate_above() {
        let airspy = [(2.5e6, 2.5e6), (10e6, 10e6)];
        assert_eq!(pick_rate(&airspy, 2.4e6), Some(2.5e6));
        assert_eq!(pick_rate(&airspy, 1.024e6), Some(2.5e6));
        assert_eq!(pick_rate(&airspy, 2.5e6), Some(2.5e6));
        assert_eq!(pick_rate(&airspy, 3e6), Some(10e6));
        assert_eq!(pick_rate(&airspy, 12e6), None);
        let hackrf = [(1e6, 20e6)];
        assert_eq!(pick_rate(&hackrf, 2.4e6), Some(2.4e6));
        assert_eq!(pick_rate(&hackrf, 250e3), Some(1e6));
    }

    #[test]
    fn describes_devices() {
        let map = |list: &[(&str, &str)]| {
            list.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect::<BTreeMap<_, _>>()
        };
        let a = describe(&map(&[
            ("driver", "airspy"),
            ("label", "AirSpy One [abc]"),
            ("serial", "abc"),
            ("otro", "x"),
        ]));
        assert_eq!(
            a,
            Some(Found {
                label: "AirSpy One [abc]".into(),
                args: "driver=airspy,serial=abc".into()
            })
        );
        let b = describe(&map(&[("driver", "plutosdr"), ("uri", "ip:pluto.local")]));
        assert_eq!(b.unwrap().args, "driver=plutosdr,uri=ip:pluto.local");
        assert_eq!(describe(&map(&[("driver", "audio")])), None);
    }

    /// Contra la biblioteca real: ver `docs/HOJA_DE_RUTA.md`. `RSDR_SOAPY_ARGS="driver=prueba"`.
    #[test]
    #[ignore = "necesita SoapySDR y un equipo"]
    fn receives_from_a_device() {
        let args = std::env::var("RSDR_SOAPY_ARGS").unwrap();
        println!("{:?}", find());
        let mut d = SoapyDevice::new(&args, DeviceOptions::default());
        for rate in [2_400_000u64, 1_024_000] {
            d.configure(Hz(100_000_000), Hz(rate)).unwrap();
            println!("{} {:?}", d.name(), abilities(&args));
            let mut buf = vec![Complex32::default(); rate as usize / 5];
            d.read(&mut buf).unwrap();
            d.read(&mut buf).unwrap();
            // Frecuencia de lo que se recibe, por el giro promedio.
            let (re, im) = buf.windows(2).fold((0.0, 0.0), |(re, im), w| {
                let z = w[1] * w[0].conj();
                (re + f64::from(z.re), im + f64::from(z.im))
            });
            let hz = f64::atan2(im, re) / std::f64::consts::TAU * rate as f64;
            let level = buf.iter().map(|z| z.norm()).sum::<f32>() / buf.len() as f32;
            println!("a {rate}: señal en {hz:.0} Hz, nivel {level:.3}");
        }
        d.stop();
    }
}
