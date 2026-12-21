//! AIS (barcos): GMSK a 9600 baudios en los canales 87B (161,975 MHz) y 88B (162,025 MHz).
//!
//! Cada canal se baja a banda base desde el IQ del receptor, se decima a unos 48 kHz, se
//! demodula en FM y se recupera el reloj de bits; las tramas son HDLC (NRZI, relleno de bits,
//! CRC-16) y el mensaje va con los bits de cada byte al revés. Se interpretan los mensajes más
//! comunes: posición clase A (1-3) y B (18, 19), estación base (4), datos del barco (5, 24),
//! ayudas a la navegación (21) y posición de largo alcance (27).

use super::afsk::Hdlc;
use crate::dsp::DspOutput;
use crate::receiver::{IqBlock, ReceiverHandle};
use rsdr_core::protocol::Decoded;
use rsdr_dsp::Complex32;
use rsdr_dsp::fir::{Decimator, smooth_decimation};
use rsdr_dsp::nco::Shifter;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

pub const CHANNELS: [(char, u64); 2] = [('A', 161_975_000), ('B', 162_025_000)];
const BAUD: f64 = 9600.0;

/// Demodulador de un canal, a partir de IQ ya centrado en el canal: filtro de canal,
/// discriminador de FM y filtro de bit, y después varios decisores en paralelo, cada uno con
/// su umbral (corrimientos del transmisor de −2,5 a +2,5 kHz) y su fase de muestreo. Las
/// tramas que detectan varios a la vez se entregan una sola vez.
pub struct GmskDemod {
    chan_taps: Vec<f32>,
    chan_hist: Vec<Complex32>,
    bit_taps: Vec<f32>,
    bit_hist: Vec<f32>,
    pos: usize,
    bpos: usize,
    prev: Complex32,
    slicers: Vec<Slicer>,
    step: i32,
    recent: Vec<(u64, Vec<u8>)>,
    samples: u64,
}

struct Slicer {
    threshold: f32,
    pll: i32,
    prev_bit_level: bool,
    hdlc: Hdlc,
}

impl GmskDemod {
    pub fn new(rate: f64) -> Self {
        // Canal: ±7,5 kHz. Bit: pasabajos a ~0,6 × la tasa de bits.
        let chan_taps = rsdr_dsp::fir::lowpass(
            rsdr_dsp::fir::taps_for_transition((4_000.0 / rate) as f32).min(63),
            (7_500.0 / rate) as f32,
        );
        let bit_taps = rsdr_dsp::fir::lowpass(
            rsdr_dsp::fir::taps_for_transition((4_000.0 / rate) as f32).min(41),
            (5_800.0 / rate) as f32,
        );
        let rad_per_hz = (2.0 * std::f64::consts::PI / rate) as f32;
        let step = ((BAUD / rate) * 4_294_967_296.0) as i64 as i32;
        // Cinco fases de muestreo fijas por umbral: con ráfagas de 26 ms el reloj del transmisor
        // no se corre lo suficiente como para necesitar seguirlo, y así no hay que engancharlo
        // con los pocos bits de entrenamiento.
        let phases: i32 = 5;
        let slicers = [-2_500.0f32, -1_700.0, -850.0, 0.0, 850.0, 1_700.0, 2_500.0]
            .iter()
            .flat_map(|&hz| (0..phases).map(move |k| (hz, k)))
            .map(|(hz, k)| Slicer {
                threshold: hz * rad_per_hz,
                pll: (step as i64 * k as i64 / phases as i64) as i32,
                prev_bit_level: false,
                hdlc: Hdlc::new(14),
            })
            .collect();
        Self {
            chan_hist: vec![Complex32::new(0.0, 0.0); chan_taps.len()],
            bit_hist: vec![0.0; bit_taps.len()],
            chan_taps,
            bit_taps,
            pos: 0,
            bpos: 0,
            prev: Complex32::new(1.0, 0.0),
            slicers,
            step,
            recent: Vec::new(),
            samples: 0,
        }
    }

    /// Devuelve las tramas válidas (sin CRC).
    pub fn process(&mut self, iq: &[Complex32]) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        let (nc, nb) = (self.chan_taps.len(), self.bit_taps.len());
        for &x in iq {
            self.samples += 1;
            // Filtro de canal.
            self.chan_hist[self.pos] = x;
            self.pos = (self.pos + 1) % nc;
            let mut c = Complex32::new(0.0, 0.0);
            for (k, &t) in self.chan_taps.iter().enumerate() {
                c += self.chan_hist[(self.pos + k) % nc] * t;
            }
            // Discriminador y filtro de bit.
            let d = (c * self.prev.conj()).arg();
            self.prev = c;
            self.bit_hist[self.bpos] = d;
            self.bpos = (self.bpos + 1) % nb;
            let y: f32 = self
                .bit_taps
                .iter()
                .enumerate()
                .map(|(k, &t)| self.bit_hist[(self.bpos + k) % nb] * t)
                .sum();
            for sl in &mut self.slicers {
                let level = y > sl.threshold;
                let before = sl.pll;
                sl.pll = sl.pll.wrapping_add(self.step);
                if before > 0 && sl.pll < 0 {
                    let bit = level == sl.prev_bit_level;
                    sl.prev_bit_level = level;
                    if let Some(f) = sl.hdlc.push(bit) {
                        frames.push(f);
                    }
                }
            }
        }
        let now = self.samples;
        self.recent.retain(|(t, _)| now - *t < 20_000);
        frames.retain(|f| {
            if self.recent.iter().any(|(_, r)| r == f) {
                return false;
            }
            self.recent.push((now, f.clone()));
            true
        });
        frames
    }
}

/// Bits del mensaje: cada byte de la trama se lee al revés.
fn message_bits(frame: &[u8]) -> Vec<bool> {
    frame
        .iter()
        .flat_map(|b| (0..8).map(move |i| (b >> i) & 1 == 1))
        .collect()
}

struct Bits<'a>(&'a [bool]);

impl Bits<'_> {
    fn u(&self, start: usize, len: usize) -> Option<u32> {
        let s = self.0.get(start..start + len)?;
        Some(s.iter().fold(0u32, |acc, &b| (acc << 1) | u32::from(b)))
    }

    fn i(&self, start: usize, len: usize) -> Option<i32> {
        let v = self.u(start, len)?;
        Some(if v & (1 << (len - 1)) != 0 {
            v as i32 - (1i64 << len) as i32
        } else {
            v as i32
        })
    }

    fn text(&self, start: usize, chars: usize) -> Option<String> {
        let s: String = (0..chars)
            .map_while(|k| self.u(start + k * 6, 6))
            .map(|v| {
                let c = if v < 32 { v + 64 } else { v } as u8 as char;
                if c == '@' { ' ' } else { c }
            })
            .collect();
        let s = s.trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AisMessage {
    pub msg_type: u8,
    pub mmsi: u32,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Velocidad sobre el fondo (nudos), rumbo sobre el fondo y proa (grados).
    pub speed_kn: Option<f64>,
    pub course: Option<f64>,
    pub heading: Option<u16>,
    /// Estado de navegación (0 = navegando a motor… 14 = AIS-SART); la interfaz lo traduce.
    pub status: Option<u8>,
    pub name: Option<String>,
    pub callsign: Option<String>,
    pub ship_type: Option<u8>,
    pub destination: Option<String>,
    /// Qué es: `vessel` (clase A), `class_b`, `base`, `aton` (ayuda a la navegación), `sart`,
    /// `sar_aircraft` o `unknown`. Es un código: la interfaz lo muestra en el idioma elegido.
    pub kind: &'static str,
}

/// Qué tipo de emisor sugiere el MMSI, para mensajes que no lo dicen.
fn kind_from_mmsi(mmsi: u32) -> &'static str {
    match mmsi {
        2_000_000..=9_999_999 => "base",
        970_000_000..=979_999_999 => "sart",
        990_000_000..=999_999_999 => "aton",
        111_000_000..=111_999_999 => "sar_aircraft",
        200_000_000..=799_999_999 => "vessel",
        _ => "unknown",
    }
}

impl AisMessage {
    pub fn parse(bits: &[bool]) -> Option<Self> {
        let b = Bits(bits);
        let msg_type = b.u(0, 6)? as u8;
        let mut m = AisMessage {
            msg_type,
            mmsi: b.u(8, 30)?,
            kind: "vessel",
            ..Default::default()
        };
        let pos = |m: &mut AisMessage, lon_at: usize, lat_at: usize| {
            let lon = b.i(lon_at, 28).map(|v| v as f64 / 600_000.0);
            let lat = b.i(lat_at, 27).map(|v| v as f64 / 600_000.0);
            if let (Some(lon), Some(lat)) = (lon, lat)
                && lon.abs() <= 180.0
                && lat.abs() <= 90.0
            {
                m.lon = Some(lon);
                m.lat = Some(lat);
            }
        };
        let sog = |v: Option<u32>| v.filter(|&v| v < 1023).map(|v| v as f64 / 10.0);
        let cog = |v: Option<u32>| v.filter(|&v| v < 3600).map(|v| v as f64 / 10.0);
        let hdg = |v: Option<u32>| v.filter(|&v| v < 360).map(|v| v as u16);
        match msg_type {
            1..=3 => {
                m.status = b.u(38, 4).and_then(nav_status);
                m.speed_kn = sog(b.u(50, 10));
                pos(&mut m, 61, 89);
                m.course = cog(b.u(116, 12));
                m.heading = hdg(b.u(128, 9));
            }
            4 | 11 => {
                m.kind = "base";
                pos(&mut m, 79, 107);
            }
            5 => {
                m.callsign = b.text(70, 7);
                m.name = b.text(112, 20);
                m.ship_type = b.u(232, 8).map(|v| v as u8);
                m.destination = b.text(302, 20);
            }
            18 | 19 => {
                m.kind = "class_b";
                m.speed_kn = sog(b.u(46, 10));
                pos(&mut m, 57, 85);
                m.course = cog(b.u(112, 12));
                m.heading = hdg(b.u(124, 9));
                if msg_type == 19 {
                    m.name = b.text(143, 20);
                    m.ship_type = b.u(263, 8).map(|v| v as u8);
                }
            }
            21 => {
                m.kind = "aton";
                m.name = b.text(43, 20);
                pos(&mut m, 164, 192);
            }
            24 => {
                m.kind = "class_b";
                match b.u(38, 2)? {
                    0 => m.name = b.text(40, 20),
                    1 => {
                        m.ship_type = b.u(40, 8).map(|v| v as u8);
                        m.callsign = b.text(90, 7);
                    }
                    _ => {}
                }
            }
            27 => {
                m.status = b.u(40, 4).and_then(nav_status);
                let lon = b.i(44, 18).map(|v| v as f64 / 600.0);
                let lat = b.i(62, 17).map(|v| v as f64 / 600.0);
                if let (Some(lon), Some(lat)) = (lon, lat)
                    && lon.abs() <= 180.0
                    && lat.abs() <= 90.0
                {
                    m.lon = Some(lon);
                    m.lat = Some(lat);
                }
                m.speed_kn = b.u(79, 6).filter(|&v| v < 63).map(f64::from);
                m.course = b.u(85, 9).filter(|&v| v < 360).map(f64::from);
            }
            _ => m.kind = kind_from_mmsi(m.mmsi),
        }
        Some(m)
    }
}

/// Estado de navegación válido (15 = sin definir).
fn nav_status(v: u32) -> Option<u8> {
    (v < 15).then_some(v as u8)
}

/// Sentencias NMEA `!AIVDM` (el formato de los receptores AIS), para mostrar y copiar.
pub fn nmea(bits: &[bool], channel: char) -> Vec<String> {
    let mut chars = String::new();
    let fill = (6 - bits.len() % 6) % 6;
    for chunk in bits.chunks(6) {
        let mut v = chunk.iter().fold(0u8, |a, &b| (a << 1) | u8::from(b));
        v <<= 6 - chunk.len();
        chars.push((if v < 40 { v + 48 } else { v + 56 }) as char);
    }
    let parts: Vec<&str> = chars
        .as_bytes()
        .chunks(60)
        .map(|c| std::str::from_utf8(c).expect("ascii"))
        .collect();
    let n = parts.len();
    parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let seq = if n > 1 { "1" } else { "" };
            let f = if i + 1 == n { fill } else { 0 };
            let body = format!("AIVDM,{n},{},{seq},{channel},{p},{f}", i + 1);
            let sum = body.bytes().fold(0u8, |a, b| a ^ b);
            format!("!{body}*{sum:02X}")
        })
        .collect()
}

/// Lo último que se sabe de cada barco: los datos estáticos (nombre, tipo) llegan en mensajes
/// aparte de la posición.
#[derive(Clone, Default)]
struct Ship {
    name: Option<String>,
    callsign: Option<String>,
    ship_type: Option<u8>,
    destination: Option<String>,
    pos: Option<(f64, f64)>,
    speed_kn: Option<f64>,
    course: Option<f64>,
}

static SHIPS: LazyLock<Mutex<HashMap<u32, Ship>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Trama → mensaje para la interfaz y el mapa (completado con lo que ya se sabe del barco).
pub fn to_decoded(frame: &[u8], channel: char, freq: u64, time: i64) -> Option<Decoded> {
    let bits = message_bits(frame);
    let mut m = AisMessage::parse(&bits)?;
    if m.mmsi == 0 {
        return None;
    }
    {
        let mut ships = SHIPS.lock().unwrap();
        if ships.len() > 20_000 {
            ships.clear();
        }
        let s = ships.entry(m.mmsi).or_default();
        macro_rules! merge {
            ($($f:ident),*) => {$(
                if m.$f.is_some() { s.$f = m.$f.clone(); } else { m.$f = s.$f.clone(); }
            )*};
        }
        merge!(name, callsign, ship_type, destination, speed_kn, course);
        if let (Some(lat), Some(lon)) = (m.lat, m.lon) {
            s.pos = Some((lat, lon));
        } else if let Some((lat, lon)) = s.pos {
            m.lat = Some(lat);
            m.lon = Some(lon);
        }
    }
    Some(Decoded {
        mode: "ais".into(),
        time,
        freq,
        msg: nmea(&bits, channel).join(" "),
        callsign: Some(m.mmsi.to_string()),
        lat: m.lat,
        lon: m.lon,
        ais: Some(serde_json::json!({
            "channel": channel.to_string(),
            "msg_type": m.msg_type,
            "mmsi": m.mmsi,
            "kind": m.kind,
            "name": m.name,
            "callsign": m.callsign,
            "ship_type": m.ship_type,
            "status": m.status,
            "speed_kn": m.speed_kn,
            "course": m.course,
            "heading": m.heading,
            "destination": m.destination,
        })),
        ..Default::default()
    })
}

/// Decodifica los dos canales en un hilo propio mientras exista.
pub struct AisDecoder {
    stop: Arc<AtomicBool>,
}

impl AisDecoder {
    pub fn spawn(rx: &ReceiverHandle, out: mpsc::Sender<DspOutput>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let iq = rx.subscribe_iq();
        let state = rx.state();
        let s = stop.clone();
        let _ = std::thread::Builder::new()
            .name(format!("ais-{}", rx.id))
            .spawn(move || run(s, iq, state, out));
        Self { stop }
    }
}

impl super::Decoder for AisDecoder {
    /// Lee el IQ del receptor: solo hay que demodular si alguien escucha.
    fn needs_audio(&self) -> bool {
        false
    }
}

impl Drop for AisDecoder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct Channel {
    name: char,
    freq: u64,
    shifter: Shifter,
    decim: Decimator,
    demod: GmskDemod,
    buf: Vec<Complex32>,
    work: Vec<Complex32>,
}

fn run(
    stop: Arc<AtomicBool>,
    mut iq: tokio::sync::broadcast::Receiver<Arc<IqBlock>>,
    state: tokio::sync::watch::Receiver<crate::receiver::RxState>,
    out: mpsc::Sender<DspOutput>,
) {
    let mut setup: Option<(u64, u64)> = None;
    let mut channels: Vec<Channel> = Vec::new();
    while !stop.load(Ordering::Acquire) {
        let block = match iq.blocking_recv() {
            Ok(b) => b,
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => return,
        };
        let center = state.borrow().center_hz;
        if setup != Some((center, block.sample_rate)) {
            setup = Some((center, block.sample_rate));
            channels = make_channels(center, block.sample_rate);
            if channels.is_empty() {
                tracing::debug!("AIS: ningún canal cae dentro de lo que recibe el receptor");
            }
        }
        for ch in &mut channels {
            ch.work.clear();
            ch.work.extend_from_slice(&block.samples);
            ch.shifter.process_in_place(&mut ch.work);
            ch.buf.clear();
            ch.decim.process(&ch.work, &mut ch.buf);
            for f in ch.demod.process(&ch.buf) {
                if let Some(d) = to_decoded(&f, ch.name, ch.freq, super::wsjt::now_ms())
                    && out.blocking_send(DspOutput::Decoded(Box::new(d))).is_err()
                {
                    return;
                }
            }
        }
    }
}

fn make_channels(center: u64, rate: u64) -> Vec<Channel> {
    let rate_f = rate as f64;
    let decim = smooth_decimation((rate_f / 48_000.0).floor() as usize);
    CHANNELS
        .iter()
        .filter(|(_, f)| (*f as f64 - center as f64).abs() < rate_f / 2.0 - 12_000.0)
        .map(|&(name, freq)| Channel {
            name,
            freq,
            shifter: Shifter::new(rate_f, -(freq as f64 - center as f64)),
            decim: Decimator::new(rate_f, decim, 9_000.0),
            demod: GmskDemod::new(rate_f / decim as f64),
            buf: Vec::new(),
            work: Vec::new(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bits de una sentencia NMEA (para armar señales de prueba).
    pub fn bits_from_nmea(payload: &str, fill: usize) -> Vec<bool> {
        let mut bits: Vec<bool> = payload
            .bytes()
            .flat_map(|c| {
                let mut v = c - 48;
                if v > 40 {
                    v -= 8;
                }
                (0..6).rev().map(move |i| (v >> i) & 1 == 1)
            })
            .collect();
        bits.truncate(bits.len() - fill);
        bits
    }

    /// Trama (bytes como salen del HDLC) a partir de los bits del mensaje.
    fn frame_from_message(bits: &[bool]) -> Vec<u8> {
        bits.chunks(8)
            .map(|c| {
                c.iter()
                    .enumerate()
                    .fold(0u8, |a, (i, &b)| a | (u8::from(b) << i))
            })
            .collect()
    }

    #[test]
    fn parses_position_report() {
        // Ejemplo clásico (gpsd): tipo 1, MMSI 477553000.
        let bits = bits_from_nmea("177KQJ5000G?tO`K>RA1wUbN0TKH", 0);
        let m = AisMessage::parse(&bits).unwrap();
        assert_eq!((m.msg_type, m.mmsi), (1, 477_553_000));
        assert!((m.lon.unwrap() - -122.345_831_67).abs() < 1e-4, "{m:?}");
        assert!((m.lat.unwrap() - 47.582_833).abs() < 1e-4, "{m:?}");
        assert_eq!(m.course, Some(51.0));
        assert_eq!(m.heading, Some(181));
        assert_eq!(m.status, Some(5));
        assert_eq!(
            nmea(&bits, 'B'),
            vec!["!AIVDM,1,1,,B,177KQJ5000G?tO`K>RA1wUbN0TKH,0*5C"]
        );
        // Y de vuelta desde la trama.
        let f = frame_from_message(&bits);
        assert_eq!(message_bits(&f)[..bits.len()], bits[..]);
    }

    #[test]
    fn parses_static_data() {
        // Tipo 5 en dos partes (ejemplo de gpsd).
        let payload = "55?MbV02;H;s<HtKR20EHE:0@T4@Dn2222222216L961O5Gf0NSQEp6ClRp888888888880";
        let bits = bits_from_nmea(payload, 2);
        let m = AisMessage::parse(&bits).unwrap();
        assert_eq!(m.mmsi, 351_759_000);
        assert_eq!(m.name.as_deref(), Some("EVER DIADEM"));
        assert_eq!(m.callsign.as_deref(), Some("3FOF8"));
        assert_eq!(m.destination.as_deref(), Some("NEW YORK"));
        assert_eq!(m.ship_type, Some(70));
        assert_eq!(nmea(&bits, 'A').len(), 2);
    }

    /// Señal GMSK por canal (para las pruebas): banderas, trama con CRC y relleno, NRZI y FM.
    pub fn modulate(frame: &[u8], rate: f64) -> Vec<Complex32> {
        let mut data = frame.to_vec();
        data.extend_from_slice(&super::super::afsk::crc16(frame).to_le_bytes());
        let mut bits: Vec<bool> = (0..24).map(|i| i % 2 == 0).collect();
        let flag = |bits: &mut Vec<bool>| (0..8).for_each(|i| bits.push((0x7Eu8 >> i) & 1 == 1));
        flag(&mut bits);
        let mut ones = 0;
        for b in data {
            for i in 0..8 {
                let bit = (b >> i) & 1 == 1;
                bits.push(bit);
                ones = if bit { ones + 1 } else { 0 };
                if ones == 5 {
                    bits.push(false);
                    ones = 0;
                }
            }
        }
        flag(&mut bits);
        bits.extend([false; 8]);
        // NRZI → frecuencia ±2400 Hz (sin el filtro gaussiano: alcanza para probar).
        let (mut level, mut phase) = (1.0f64, 0.0f64);
        let spb = rate / BAUD;
        let mut out = Vec::new();
        for (i, b) in bits.into_iter().enumerate() {
            if !b {
                level = -level;
            }
            while (out.len() as f64) < (i + 1) as f64 * spb {
                phase += 2.0 * std::f64::consts::PI * 2400.0 * level / rate;
                out.push(Complex32::from_polar(1.0, phase as f32));
            }
        }
        out
    }

    #[test]
    fn demodulates_gmsk() {
        let bits = bits_from_nmea("177KQJ5000G?tO`K>RA1wUbN0TKH", 0);
        let frame = frame_from_message(&bits);
        let rate = 48_000.0;
        let mut iq = vec![Complex32::new(0.01, 0.0); 2000];
        iq.extend(modulate(&frame, rate));
        iq.extend(vec![Complex32::new(0.01, 0.0); 2000]);
        let mut d = GmskDemod::new(rate);
        let frames: Vec<_> = iq.chunks(960).flat_map(|c| d.process(c)).collect();
        assert_eq!(frames, vec![frame]);
        let dec = to_decoded(&frames[0], 'B', 162_025_000, 0).unwrap();
        assert_eq!(dec.callsign.as_deref(), Some("477553000"));
    }
}

/// Cuenta tramas en archivos IQ de 48 kHz (`RSDR_AIS_DIR`): `cargo test ais_files -- --ignored`.
#[cfg(test)]
#[test]
#[ignore]
fn ais_files() {
    let dir = std::env::var("RSDR_AIS_DIR").expect("RSDR_AIS_DIR");
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    for p in names {
        let b = std::fs::read(&p).unwrap();
        let iq: Vec<Complex32> = b
            .chunks_exact(8)
            .map(|c| {
                Complex32::new(
                    f32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                    f32::from_le_bytes([c[4], c[5], c[6], c[7]]),
                )
            })
            .collect();
        let mut d = GmskDemod::new(48_000.0);
        let n: usize = iq.chunks(960).map(|c| d.process(c).len()).sum();
        println!("{} {n}/40", p.file_name().unwrap().to_string_lossy());
    }
}

#[cfg(test)]
mod names {
    use super::*;

    #[test]
    fn kinds_from_mmsi() {
        assert_eq!(kind_from_mmsi(962_669_384), "unknown");
        assert_eq!(kind_from_mmsi(701_000_001), "vessel");
        assert_eq!(kind_from_mmsi(992_351_000), "aton");
    }
}
