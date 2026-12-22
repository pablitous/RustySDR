//! El driver de SoapySDR contra una biblioteca de mentira (`tests/soapy/fake.rs`).

use libloading::{Library, Symbol};
use rsdr_core::Hz;
use rsdr_device::{Complex32, DeviceOptions, open, soapy};
use std::ffi::{CStr, c_char};
use std::path::Path;
use std::process::Command;

fn build_fake() -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/soapy/fake.rs");
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "{}soapy_fake{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let ok = Command::new(rustc)
        .args(["--edition=2024", "--crate-type=cdylib", "-O", "-o"])
        .arg(&out)
        .arg(&dir)
        .status()
        .unwrap();
    assert!(ok.success());
    out.to_string_lossy().into_owned()
}

/// Dónde está la señal (Hz desde el centro) y con qué nivel.
fn signal(buf: &[Complex32], rate: f64) -> (f64, f32) {
    let (mut re, mut im, mut level) = (0.0, 0.0, 0.0);
    for w in buf.windows(2) {
        let z = w[1] * w[0].conj();
        re += f64::from(z.re);
        im += f64::from(z.im);
        level += f64::from(w[0].norm());
    }
    (
        im.atan2(re) / std::f64::consts::TAU * rate,
        (level / buf.len() as f64) as f32,
    )
}

// Todo en una sola prueba: la biblioteca se carga una vez por proceso.
#[test]
fn talks_to_soapysdr() {
    let path = build_fake();
    // SAFETY: es la única prueba de este proceso y todavía no hay otros hilos.
    unsafe { std::env::set_var("RSDR_SOAPY_LIB", &path) };
    // SAFETY: es la que se acaba de compilar.
    let fake = unsafe { Library::new(&path) }.unwrap();
    let log = || unsafe {
        let f: Symbol<unsafe extern "C" fn() -> *const c_char> = fake.get(b"fake_log\0").unwrap();
        CStr::from_ptr(f()).to_string_lossy().into_owned()
    };
    let opened = || unsafe {
        let f: Symbol<unsafe extern "C" fn() -> i32> = fake.get(b"fake_open\0").unwrap();
        f()
    };

    // Los aparatos de audio no cuentan.
    let found = soapy::find().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].label, "Radio de prueba");
    assert_eq!(found[0].args, "driver=fake,serial=42");

    let what = soapy::abilities("driver=fake").unwrap();
    assert_eq!(what.hardware, "Radio (fake)");
    assert_eq!(what.antennas, ["RX", "HF"]);
    assert_eq!(what.gain, (-10.0, 70.0));
    assert_eq!(what.stages[1], ("IF".to_string(), -10.0, 40.0));
    assert!(what.agc);
    assert_eq!(what.rates, [(2.5e6, 2.5e6), (10e6, 10e6)]);
    assert_eq!(opened(), 0);
    // La segunda vez no hace falta abrirlo.
    log();
    soapy::abilities("driver=fake").unwrap();
    assert_eq!(log(), "");

    let opts = DeviceOptions {
        gain_db: Some(35.0),
        ppm: 10,
        antenna: Some("HF".into()),
        gains: [("LNA".to_string(), 12.0)].into(),
        settings: [("rfnotch".to_string(), "true".to_string())].into(),
        ..Default::default()
    };
    let mut d = open("soapy:driver=fake,serial=42", opts).unwrap().device;

    // 2.4 MS/s no lo tiene: usa 2.5 y remuestrea.
    d.configure(Hz(100_000_000), Hz(2_400_000)).unwrap();
    assert_eq!(d.name(), "Radio (fake)");
    let l = log();
    for want in [
        "make driver=fake,serial=42",
        "antenna HF",
        "setting rfnotch=true",
        "agc false",
        "gain 35",
        "gain LNA 12",
        "rate 2500000",
        "freq 99999000", // corregida 10 ppm
    ] {
        assert!(l.lines().any(|x| x == want), "falta {want:?} en:\n{l}");
    }
    let mut buf = vec![Complex32::default(); 240_000];
    d.read(&mut buf).unwrap();
    assert_eq!(d.read(&mut buf).unwrap(), buf.len());
    let (hz, level) = signal(&buf, 2.4e6);
    assert!((hz - 301_000.0).abs() < 200.0, "{hz}");
    assert!((level - 0.5).abs() < 0.01, "{level}");

    // Otro perfil: no vuelve a abrir el equipo.
    d.set_gain(None).unwrap();
    d.configure(Hz(101_000_000), Hz(10_000_000)).unwrap();
    let l = log();
    assert!(l.contains("agc true") && l.contains("rate 10000000"), "{l}");
    assert!(!l.contains("make"), "{l}");
    d.read(&mut buf).unwrap();
    let (hz, _) = signal(&buf, 10e6);
    assert!((hz + 698_990.0).abs() < 500.0, "{hz}");

    // Más de lo que llega a dar.
    let e = d.configure(Hz(101_000_000), Hz(20_000_000)).unwrap_err();
    assert!(e.to_string().contains("10 MHz"), "{e}");
    assert_eq!(opened(), 0);
    d.configure(Hz(101_000_000), Hz(2_500_000)).unwrap();
    assert_eq!(opened(), 1);
    d.stop();
    assert_eq!(opened(), 0);

    let bad = DeviceOptions {
        antenna: Some("Z".into()),
        ..Default::default()
    };
    let mut d = open("soapy:driver=fake", bad).unwrap().device;
    assert!(d.configure(Hz(1_000_000), Hz(2_500_000)).is_err());
    assert_eq!(opened(), 0);
    let mut d = open("soapy:driver=otro", DeviceOptions::default())
        .unwrap()
        .device;
    let e = d.configure(Hz(1_000_000), Hz(2_500_000)).unwrap_err();
    assert!(e.to_string().contains("no hay tal cosa"), "{e}");
}
