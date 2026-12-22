//! Imágenes de los satélites meteorológicos rusos Meteor-M (LRPT), en 137,1 y 137,9 MHz.
//!
//! [`rsdr_dsp::lrpt`] entrega los bloques de datos. Adentro viajan paquetes, uno cada 14 cuadraditos de
//! 8 × 8 puntos, comprimidos como en JPEG; 14 paquetes hacen una franja de 1568 puntos de ancho. El
//! satélite manda tres canales de los seis que tiene, una franja de cada uno por vez.

use super::DigitalMode;
use super::images::{ImageStore, new_info};
use super::iq::{IqMode, Tuning};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::Text;
use rsdr_core::protocol::ImageInfo;
use rsdr_dsp::channel::Channel;
use rsdr_dsp::lrpt::{FRAME, Lrpt};
use std::f32::consts::PI;
use std::sync::Arc;

/// Cuadraditos por paquete, paquetes por franja, y puntos de ancho.
const BLOCKS: usize = 14;
const PACKETS: usize = 14;
const WIDTH: usize = BLOCKS * PACKETS * 8;
/// Paquetes entre una franja y la siguiente del mismo canal: tres canales y uno de telemetría.
const PERIOD: usize = 3 * PACKETS + 1;
/// La numeración de los paquetes vuelve a empezar.
const SEQUENCE: usize = 1 << 14;
/// Franjas para guardar la imagen, y como mucho.
const MIN_STRIPS: usize = 15;
const MAX_STRIPS: usize = 1200;
/// Sin recibir nada en este tiempo, el pase terminó (ms).
const GONE: i64 = 45_000;
/// Muestras por segundo del canal: unas dos y media por símbolo.
const RATE: f64 = 192_000.0;

/// Un paquete, juntando lo que quedó repartido entre bloques.
#[derive(Default)]
struct Packets {
    partial: Vec<u8>,
    /// Hay un paquete por la mitad en `partial`.
    open: bool,
    last: Option<u32>,
}

impl Packets {
    fn frame(&mut self, f: &[u8; FRAME], out: &mut Vec<Vec<u8>>) {
        // Bloques de relleno.
        if f[1] & 0x3F == 63 {
            return;
        }
        let count = u32::from_be_bytes([0, f[2], f[3], f[4]]);
        let next = self.last.is_some_and(|l| (l + 1) & 0xFF_FFFF == count);
        self.last = Some(count);
        if !next {
            self.open = false;
        }
        let start = usize::from(f[8] & 7) << 8 | usize::from(f[9]);
        let data = &f[10..];
        if !self.open {
            self.partial.clear();
            // Dónde empieza el primero; 2047 es que no empieza ninguno.
            let Some(rest) = data.get(start..) else {
                return;
            };
            self.partial.extend_from_slice(rest);
            self.open = true;
        } else {
            self.partial.extend_from_slice(data);
        }
        while self.partial.len() >= 6 {
            let size = 7 + usize::from(u16::from_be_bytes([self.partial[4], self.partial[5]]));
            if size > 2048 {
                self.open = false;
                return;
            }
            if self.partial.len() < size {
                return;
            }
            out.push(self.partial.drain(..size).collect());
        }
    }
}

/// Una franja de un canal: 8 renglones, y cuáles de sus paquetes llegaron.
type Strip = [u8; WIDTH * 8];

struct Band {
    apid: u16,
    strips: Vec<Option<Box<Strip>>>,
}

/// Paquetes a imagen.
#[derive(Default)]
struct Picture {
    bands: Vec<Band>,
    /// Número del paquete con que empezó la franja cero, contando las vueltas de la numeración.
    origin: Option<usize>,
    /// Último número (con las vueltas) y último canal.
    seq: usize,
    apid: u16,
    /// Franjas ya mostradas.
    shown: usize,
}

impl Picture {
    fn packet(&mut self, p: &[u8]) {
        let apid = u16::from_be_bytes([p[0] & 7, p[1]]);
        if !(64..=69).contains(&apid) || p.len() < 21 {
            return;
        }
        let number = usize::from(u16::from_be_bytes([p[2] & 0x3F, p[3]]));
        // Los primeros 14 bytes son la cabecera y la hora.
        let (first, quality, data) = (usize::from(p[14]) / BLOCKS, p[19], &p[20..]);
        if first >= PACKETS {
            return;
        }
        let ahead = (number + SEQUENCE - self.seq % SEQUENCE) % SEQUENCE;
        self.seq += ahead;
        let start = self.seq.wrapping_sub(first);
        let Some(origin) = self.origin else {
            // Se empieza con el primer canal de una vuelta: es el que sigue a uno más alto.
            if apid < self.apid && self.seq >= first {
                self.origin = Some(start);
                self.place(apid, 0, first, quality, data);
            }
            self.apid = apid;
            return;
        };
        let strip = start.saturating_sub(origin) / PERIOD;
        if strip < MAX_STRIPS {
            self.place(apid, strip, first, quality, data);
        }
    }

    fn place(&mut self, apid: u16, strip: usize, first: usize, quality: u8, data: &[u8]) {
        let i = self.bands.iter().position(|b| b.apid == apid);
        let i = i.unwrap_or_else(|| {
            self.bands.push(Band {
                apid,
                strips: Vec::new(),
            });
            self.bands.len() - 1
        });
        let strips = &mut self.bands[i].strips;
        if strips.len() <= strip {
            strips.resize_with(strip + 1, || None);
        }
        let pixels = strips[strip].get_or_insert_with(|| Box::new([0; WIDTH * 8]));
        for (b, block) in jpeg(data, quality).into_iter().enumerate() {
            for (y, row) in block.as_chunks::<8>().0.iter().enumerate() {
                let at = y * WIDTH + (first * BLOCKS + b) * 8;
                pixels[at..at + 8].copy_from_slice(row);
            }
        }
    }

    fn strips(&self) -> usize {
        self.bands.iter().map(|b| b.strips.len()).max().unwrap_or(0)
    }

    fn strip(&self, apid: u16, i: usize) -> Option<&Strip> {
        let band = self.bands.iter().find(|b| b.apid == apid)?;
        band.strips.get(i)?.as_deref()
    }

    /// Qué canal va en el rojo, el verde y el azul.
    fn colors(&self) -> [u16; 3] {
        let has = |a: u16| self.bands.iter().any(|b| b.apid == a);
        match () {
            // Visible, infrarrojo cercano y, si está, el que distingue la nieve de las nubes.
            _ if has(64) && has(65) && has(66) => [66, 65, 64],
            _ if has(64) && has(65) => [65, 65, 64],
            _ => {
                let mut all: Vec<u16> = self.bands.iter().map(|b| b.apid).collect();
                all.sort_unstable();
                let a = |i: usize| all.get(i).or(all.first()).copied().unwrap_or(64);
                [a(0), a(1), a(2)]
            }
        }
    }

    /// Franja `i` en colores.
    fn rgb(&self, i: usize, colors: [u16; 3]) -> Vec<u8> {
        // En el infrarrojo térmico (canales 4 a 6) se muestra lo frío en blanco, como las nubes.
        let parts = colors.map(|c| (self.strip(c, i), c >= 67));
        (0..WIDTH * 8)
            .flat_map(|p| {
                parts.map(|(s, thermal)| match s.map_or(0, |s| s[p]) {
                    0 => 0,
                    v if thermal => 255 - v.min(254),
                    v => v,
                })
            })
            .collect()
    }

    /// Lo que se guarda: un nombre, y la imagen en RGB. La última es la de colores.
    fn finish(&self) -> Vec<(String, Vec<u8>)> {
        let n = self.strips();
        let image = |colors: [u16; 3]| {
            let mut rgb: Vec<u8> = (0..n).flat_map(|i| self.rgb(i, colors)).collect();
            stretch(&mut rgb);
            rgb
        };
        let mut all: Vec<(String, Vec<u8>)> = self
            .bands
            .iter()
            .map(|b| (format!("Meteor canal {}", b.apid - 63), image([b.apid; 3])))
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        let colors = self.colors();
        if colors[0] != colors[2] {
            let name: String = colors.map(|c| (c - 63).to_string()).concat();
            all.push((format!("Meteor {name}"), image(colors)));
        }
        all
    }
}

/// Estira cada color para que ocupe todo el rango: al amanecer o al atardecer salen muy oscuras.
fn stretch(rgb: &mut [u8]) {
    for c in 0..3 {
        let mut count = [0usize; 256];
        for p in rgb.iter().skip(c).step_by(3) {
            count[*p as usize] += 1;
        }
        // El negro absoluto es lo que no llegó.
        let total: usize = count[1..].iter().sum();
        let limit = |mut left: usize, down: bool| {
            (1..256)
                .map(|v| if down { 256 - v } else { v })
                .find(|&v| {
                    let hit = count[v] > left;
                    left = left.saturating_sub(count[v]);
                    hit
                })
                .unwrap_or(0) as f32
        };
        let low = limit(total / 100, false);
        let high = limit(total / 200, true);
        if high - low < 8.0 {
            continue;
        }
        let map: [u8; 256] = std::array::from_fn(|v| {
            if v == 0 {
                0
            } else {
                ((v as f32 - low) / (high - low) * 254.0 + 1.0).clamp(1.0, 255.0) as u8
            }
        });
        for p in rgb.iter_mut().skip(c).step_by(3) {
            *p = map[*p as usize];
        }
    }
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// Los próximos `n` bits (hasta 16), sin avanzar; ceros después del final.
    fn peek(&self, n: usize) -> u32 {
        let byte = |i: usize| u32::from(self.data.get(self.at / 8 + i).copied().unwrap_or(0));
        let word = byte(0) << 16 | byte(1) << 8 | byte(2);
        word >> (24 - n - self.at % 8) & ((1 << n) - 1)
    }

    fn take(&mut self, n: usize) -> u32 {
        let v = self.peek(n);
        self.at += n;
        v
    }

    fn done(&self) -> bool {
        self.at >= self.data.len() * 8
    }

    /// Código de Huffman: cuántos hay de cada largo, y sus valores en orden.
    fn symbol(&mut self, sizes: &[u8; 16], values: &[u8]) -> Option<u8> {
        let (mut first, mut index) = (0u32, 0usize);
        for (len, &n) in (1..=16).zip(sizes) {
            let code = self.peek(len);
            if code < first + u32::from(n) {
                self.at += len;
                return values.get(index + (code - first) as usize).copied();
            }
            index += usize::from(n);
            first = (first + u32::from(n)) << 1;
        }
        None
    }

    /// Número de `n` bits con signo, como los de JPEG.
    fn number(&mut self, n: u8) -> i32 {
        if n == 0 {
            return 0;
        }
        let v = self.take(usize::from(n)) as i32;
        if v >> (n - 1) == 0 {
            v - (1 << n) + 1
        } else {
            v
        }
    }
}

/// Las tablas de luminancia de la norma de JPEG.
const DC_SIZES: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_SIZES: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
#[rustfmt::skip]
const AC_VALUES: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71,
    0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72,
    0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x34, 0x35, 0x36, 0x37,
    0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59,
    0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83,
    0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3,
    0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
    0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
    0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
];
#[rustfmt::skip]
const QUANT: [f32; 64] = [
    16., 11., 10., 16., 24., 40., 51., 61.,
    12., 12., 14., 19., 26., 58., 60., 55.,
    14., 13., 16., 24., 40., 57., 69., 56.,
    14., 17., 22., 29., 51., 87., 80., 62.,
    18., 22., 37., 56., 68., 109., 103., 77.,
    24., 35., 55., 64., 81., 104., 113., 92.,
    49., 64., 78., 87., 103., 121., 120., 101.,
    72., 92., 95., 98., 112., 100., 103., 99.,
];
#[rustfmt::skip]
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5,
    12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// Los cuadraditos de un paquete. Si está dañado, hasta donde se pueda leer.
fn jpeg(data: &[u8], quality: u8) -> Vec<[u8; 64]> {
    let q = f32::from(quality.clamp(1, 100));
    let scale = if q < 50.0 {
        5000.0 / q
    } else {
        200.0 - 2.0 * q
    };
    let quant = QUANT.map(|v| (v * scale / 100.0).round().max(1.0));
    let mut bits = Bits { data, at: 0 };
    let mut out = Vec::with_capacity(BLOCKS);
    let mut dc = 0;
    while out.len() < BLOCKS && !bits.done() {
        let mut c = [0.0f32; 64];
        let Some(size) = bits.symbol(&DC_SIZES, &DC_VALUES) else {
            break;
        };
        dc += bits.number(size);
        c[0] = dc as f32 * quant[0];
        let mut k = 1;
        while k < 64 {
            let Some(v) = bits.symbol(&AC_SIZES, &AC_VALUES) else {
                return out;
            };
            if v == 0 {
                break;
            }
            k += usize::from(v >> 4);
            let n = bits.number(v & 15);
            if let Some(&place) = ZIGZAG.get(k) {
                c[place] = n as f32 * quant[place];
            }
            k += 1;
        }
        out.push(inverse_dct(&c));
    }
    out
}

fn inverse_dct(c: &[f32; 64]) -> [u8; 64] {
    // `wave[x][u]`: cuánto pone la frecuencia `u` en el punto `x`.
    static WAVE: std::sync::LazyLock<[[f32; 8]; 8]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|x| {
            std::array::from_fn(|u| {
                let k = if u == 0 { 0.125f32.sqrt() } else { 0.5 };
                k * ((2 * x + 1) as f32 * u as f32 * PI / 16.0).cos()
            })
        })
    });
    let mut half = [0.0f32; 64];
    for v in 0..8 {
        for x in 0..8 {
            half[v * 8 + x] = (0..8).map(|u| c[v * 8 + u] * WAVE[x][u]).sum();
        }
    }
    std::array::from_fn(|i| {
        let (y, x) = (i / 8, i % 8);
        let s: f32 = (0..8).map(|v| half[v * 8 + x] * WAVE[y][v]).sum();
        // El 0 queda para lo que no llegó.
        (s + 128.0).round().clamp(1.0, 255.0) as u8
    })
}

/// El modo: del canal sintonizado a imágenes guardadas.
pub struct Meteor {
    channel: Channel,
    freq: u64,
    lrpt: Lrpt,
    packets: Packets,
    picture: Picture,
    store: Arc<ImageStore>,
    id: u16,
    x: Vec<Complex32>,
    /// Cuándo empezó la imagen, y cuándo llegó lo último.
    since: i64,
    heard: i64,
}

impl Meteor {
    pub fn new(t: Tuning, store: Arc<ImageStore>) -> Result<Self, Text> {
        let reach = t.offset.abs() + 70_000.0;
        if reach > t.rate as f64 / 2.0 || (t.rate as f64) < 1.1 * RATE {
            return Err(rsdr_core::text!(
                "Hace falta un perfil de 250 kHz o más, con la señal entera adentro (150 kHz).",
                "A profile of 250 kHz or more is needed, with the whole signal inside (150 kHz)."
            ));
        }
        Ok(Self {
            channel: Channel::new(t.rate as f64, t.offset, RATE, 72_000.0),
            freq: (t.center as f64 + t.offset) as u64,
            lrpt: Lrpt::new(RATE),
            packets: Packets::default(),
            picture: Picture::default(),
            store,
            id: 0,
            x: Vec::new(),
            since: 0,
            heard: 0,
        })
    }

    /// Manda la franja `i`, a la mitad de tamaño para no gastar tantos datos.
    fn show(&self, i: usize, out: &mut Vec<DspOutput>) {
        let full = self.picture.rgb(i, self.picture.colors());
        let rgb = (0..4)
            .flat_map(|y| (0..WIDTH / 2).map(move |x| (y * 2 * WIDTH + x * 2) * 3))
            .flat_map(|at| [full[at], full[at + 1], full[at + 2]])
            .collect();
        out.push(DspOutput::ImageRows {
            id: self.id,
            y: (i * 4) as u16,
            rgb,
        });
    }

    fn finish(&mut self) -> Vec<ImageInfo> {
        let picture = std::mem::take(&mut self.picture);
        if picture.strips() < MIN_STRIPS {
            return Vec::new();
        }
        let save = |(name, rgb): (String, Vec<u8>)| {
            let info = new_info(self.since, self.freq, &name);
            let height = rgb.len() / 3 / WIDTH;
            self.store
                .save(info, &rgb, WIDTH, height)
                .map_err(|e| tracing::warn!("no se guardó la imagen del satélite: {e}"))
                .ok()
        };
        picture.finish().into_iter().filter_map(save).collect()
    }
}

impl IqMode for Meteor {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>) {
        self.x.clear();
        self.channel.process(iq, &mut self.x);
        let mut frames = Vec::new();
        self.lrpt.process(&self.x, &mut frames);
        let mut packets = Vec::new();
        for f in &frames {
            self.packets.frame(f, &mut packets);
        }
        let before = self.picture.strips();
        for p in &packets {
            self.picture.packet(p);
        }
        let strips = self.picture.strips();
        if !packets.is_empty() {
            self.heard = now;
        }
        if before == 0 && strips > 0 {
            self.since = now;
            self.id = self.id.wrapping_add(1);
            out.push(DspOutput::ImageStart {
                mode: DigitalMode::Meteor,
                id: self.id,
                format: "Meteor",
                width: WIDTH / 2,
                height: 0,
            });
        }
        // La última todavía puede estar llegando.
        while self.picture.shown + 1 < strips {
            self.show(self.picture.shown, out);
            self.picture.shown += 1;
        }
        if strips > 0 && (now - self.heard > GONE || strips >= MAX_STRIPS) {
            let saved = self.finish();
            let ends: Vec<Option<ImageInfo>> = if saved.is_empty() {
                vec![None]
            } else {
                saved.into_iter().map(Some).collect()
            };
            out.extend(ends.into_iter().map(|image| DspOutput::ImageEnd {
                mode: DigitalMode::Meteor,
                id: self.id,
                image,
            }));
        }
    }
}

impl Drop for Meteor {
    /// Lo que se llegó a recibir se guarda igual.
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Escribe bits; al revés que [`Bits`].
    #[derive(Default)]
    struct Writer {
        bits: Vec<bool>,
    }

    impl Writer {
        fn put(&mut self, v: u32, n: usize) {
            self.bits.extend((0..n).rev().map(|i| v >> i & 1 == 1));
        }

        fn symbol(&mut self, sizes: &[u8; 16], values: &[u8], value: u8) {
            let index = values.iter().position(|&v| v == value).unwrap();
            let (mut first, mut seen) = (0u32, 0usize);
            for (len, &n) in (1..=16).zip(sizes) {
                if index < seen + usize::from(n) {
                    return self.put(first + (index - seen) as u32, len);
                }
                seen += usize::from(n);
                first = (first + u32::from(n)) << 1;
            }
        }

        fn bytes(mut self) -> Vec<u8> {
            while !self.bits.len().is_multiple_of(8) {
                self.bits.push(true);
            }
            self.bits
                .chunks(8)
                .map(|c| c.iter().fold(0, |v, &b| v << 1 | u8::from(b)))
                .collect()
        }
    }

    /// Paquete con 14 cuadraditos lisos, con ese gris.
    fn packet(apid: u16, seq: usize, first: usize, gray: u8) -> Vec<u8> {
        let mut w = Writer::default();
        // Con calidad 50 el término constante va dividido por 16: 8 grises son 4 unidades.
        let dc = (i32::from(gray) - 128) / 2;
        for i in 0..BLOCKS {
            let v = if i == 0 { dc } else { 0 };
            let n = 32 - v.unsigned_abs().leading_zeros();
            w.symbol(&DC_SIZES, &DC_VALUES, n as u8);
            let code = if v < 0 { v + (1 << n) - 1 } else { v };
            w.put(code as u32, n as usize);
            w.symbol(&AC_SIZES, &AC_VALUES, 0);
        }
        let data = w.bytes();
        let mut p = vec![0x08 | (apid >> 8) as u8, apid as u8];
        p.extend((seq as u16 | 0xC000).to_be_bytes());
        p.extend((data.len() as u16 + 13).to_be_bytes());
        p.extend([0; 8]);
        p.extend([(first * BLOCKS) as u8, 0, 0, 0, 0, 50]);
        p.extend(data);
        p
    }

    /// Reparte los paquetes en bloques, como el satélite.
    fn frames(packets: &[Vec<u8>]) -> Vec<[u8; FRAME]> {
        const ROOM: usize = FRAME - 10;
        let stream = packets.concat();
        let mut starts = Vec::new();
        let mut at = 0;
        for p in packets {
            starts.push(at);
            at += p.len();
        }
        stream
            .as_chunks::<ROOM>()
            .0
            .iter()
            .enumerate()
            .map(|(i, data)| {
                let mut f = [0; FRAME];
                f[0] = 0x40;
                f[1] = 5;
                f[2..5].copy_from_slice(&(i as u32).to_be_bytes()[1..]);
                let start = starts
                    .iter()
                    .find(|&&s| s >= i * ROOM && s < (i + 1) * ROOM);
                let start = start.map_or(0x7FF, |s| s - i * ROOM) as u16;
                f[8..10].copy_from_slice(&start.to_be_bytes());
                f[10..].copy_from_slice(data);
                f
            })
            .collect()
    }

    /// Tres canales, `strips` franjas: cada canal con su gris, más claro hacia la derecha.
    fn pass(strips: usize) -> Vec<Vec<u8>> {
        let mut seq = SEQUENCE - 100;
        let mut all = Vec::new();
        for _ in 0..strips {
            for (c, apid) in [64, 65, 68].into_iter().enumerate() {
                for first in 0..PACKETS {
                    let gray = 40 + 60 * c + 4 * first;
                    all.push(packet(apid, seq % SEQUENCE, first, gray as u8));
                    seq += 1;
                }
            }
            all.push(packet(70, seq % SEQUENCE, 0, 10));
            seq += 1;
        }
        all
    }

    fn read(frames: &[[u8; FRAME]]) -> Picture {
        let (mut packets, mut picture) = (Packets::default(), Picture::default());
        let mut list = Vec::new();
        for f in frames {
            packets.frame(f, &mut list);
        }
        list.iter().for_each(|p| picture.packet(p));
        picture
    }

    #[test]
    fn builds_the_picture() {
        let all = frames(&pass(12));
        let whole = read(&all);
        // La primera vuelta se usa para saber dónde empiezan.
        assert_eq!(whole.strips(), 11);
        assert_eq!(whole.colors(), [65, 65, 64]);
        for (c, apid) in [64, 65, 68].into_iter().enumerate() {
            for i in 0..10 {
                let s = whole.strip(apid, i).unwrap();
                for (x, want) in [(0, 40 + 60 * c), (WIDTH - 1, 92 + 60 * c)] {
                    assert!(s[x + WIDTH * 3].abs_diff(want as u8) <= 1, "{apid} {i} {x}");
                }
            }
        }
        // Si se pierden bloques, lo demás no se corre de lugar.
        let mut holes = all.clone();
        holes.drain(9..14);
        let picture = read(&holes);
        assert_eq!(picture.strips(), 11);
        for apid in [64, 65, 68] {
            assert_eq!(picture.strip(apid, 9), whole.strip(apid, 9));
        }
    }

    #[test]
    fn receives_a_pass_over_the_air() {
        let sent = frames(&pass(60));
        let signal = rsdr_dsp::lrpt::modulate(&sent[..70], 288_000.0);
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ImageStore::open(dir.path().join("images")));
        let tuning = Tuning {
            center: 137_900_000,
            rate: 288_000,
            offset: 0.0,
        };
        let mut mode = Meteor::new(tuning, store.clone()).unwrap();
        let mut out = Vec::new();
        for (i, c) in signal.chunks(14_400).enumerate() {
            mode.process(c, 1_000_000 + 50 * i as i64, &mut out);
        }
        mode.process(&[Complex32::default(); 100], 10_000_000, &mut out);
        assert!(matches!(out[0], DspOutput::ImageStart { .. }));
        let rows = out
            .iter()
            .filter(|o| matches!(o, DspOutput::ImageRows { .. }));
        assert!(rows.count() >= 30);
        let names: Vec<String> = out
            .iter()
            .filter_map(|o| match o {
                DspOutput::ImageEnd { image, .. } => Some(image.clone().unwrap().format),
                _ => None,
            })
            .collect();
        assert_eq!(
            names,
            [
                "Meteor canal 1",
                "Meteor canal 2",
                "Meteor canal 5",
                "Meteor 221"
            ]
        );
        assert_eq!(store.list().len(), 4);
    }

    /// `VCDU=archivo OUT=carpeta cargo test ... -- --ignored lrpt`: lo que deja la prueba de rsdr-dsp.
    #[test]
    #[ignore]
    fn recorded_frames() {
        let raw = std::fs::read(std::env::var("VCDU").unwrap()).unwrap();
        let frames: Vec<[u8; FRAME]> = raw.as_chunks::<FRAME>().0.to_vec();
        let picture = read(&frames);
        for b in &picture.bands {
            println!("canal {}: {} franjas", b.apid - 63, b.strips.len());
        }
        let out = std::path::PathBuf::from(std::env::var("OUT").unwrap());
        for (name, rgb) in picture.finish() {
            let height = rgb.len() / 3 / WIDTH;
            let png = super::super::images::png(&rgb, WIDTH, height).unwrap();
            std::fs::write(out.join(format!("{name}.png")), png).unwrap();
        }
    }
}
