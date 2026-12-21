//! SSTV: imágenes por barrido lento, como hacen los radioaficionados.
//!
//! El brillo viaja como frecuencia: 1500 Hz es negro y 2300 Hz blanco, y cada renglón lleva un
//! pulso de sincronismo de 1200 Hz. Antes de la imagen va un código (VIS) que dice el formato.
//!
//! - El código también dice cuánto se erró la sintonía, y se corrige en toda la imagen.
//! - Si se perdió el código, el formato se reconoce por el tiempo entre pulsos y se recibe desde
//!   donde se pueda.
//! - Los relojes de quien transmite y quien recibe nunca coinciden, y la imagen saldría torcida:
//!   se ajusta una recta a todos los pulsos, y al final la imagen se arma de nuevo con ella.

use super::images::{ImageStore, new_info};
use super::{Decoder, DigitalMode};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_dsp::fir::{FirDecimator, lowpass, taps_for_transition};
use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::Arc;
use tokio::sync::mpsc;

const RATE: f64 = super::wsjt::RATE as f64;
/// Muestras por milisegundo.
const MS: f64 = RATE / 1000.0;
const SYNC_HZ: f32 = 1200.0;
const BLACK_HZ: f32 = 1500.0;
const WHITE_HZ: f32 = 2300.0;
/// Error de sintonía que se corrige.
const MAX_SHIFT_HZ: f32 = 150.0;
/// Segundos de señal que se guardan mientras no hay imagen.
const KEEP_S: f64 = 9.0;
/// Parte mínima de la imagen para guardarla.
const MIN_PART: f64 = 0.2;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Chan {
    R,
    G,
    B,
    /// Brillo, y el del segundo renglón en los formatos PD.
    Y,
    Y2,
    Cr,
    Cb,
    /// Robot 36: Cr en los renglones pares y Cb en los impares.
    Alternate,
}

/// Un tramo del renglón: dónde empieza respecto del pulso y cuánto dura (ms).
#[derive(Clone, Copy, Debug)]
struct Scan {
    chan: Chan,
    start: f64,
    len: f64,
}

#[derive(Clone, Copy, Debug)]
enum Layout {
    /// Verde, azul y rojo, después del pulso; duración de cada color.
    Martin(f64),
    /// Verde y azul antes del pulso, rojo después.
    Scottie(f64),
    /// Brillo y los dos colores a la mitad; tiempos respecto de los de Robot 72.
    Robot(f64),
    /// Brillo y un color por renglón.
    Robot36,
    /// Dos renglones de brillo por pulso, que comparten el color.
    Pd(f64),
}

pub struct Format {
    name: &'static str,
    vis: u8,
    width: usize,
    height: usize,
    /// Tiempo entre pulsos y duración del pulso (ms).
    period: f64,
    sync: f64,
    layout: Layout,
}

const FORMATS: [Format; 16] = {
    use Layout::*;
    const fn f(
        name: &'static str,
        vis: u8,
        (width, height): (usize, usize),
        period: f64,
        sync: f64,
        layout: Layout,
    ) -> Format {
        Format {
            name,
            vis,
            width,
            height,
            period,
            sync,
            layout,
        }
    }
    [
        f("Martin M1", 44, (320, 256), 446.446, 4.862, Martin(146.432)),
        f("Martin M2", 40, (320, 256), 226.798, 4.862, Martin(73.216)),
        f("Scottie S1", 60, (320, 256), 428.22, 9.0, Scottie(138.24)),
        f("Scottie S2", 56, (320, 256), 277.692, 9.0, Scottie(88.064)),
        f("Scottie DX", 76, (320, 256), 1050.3, 9.0, Scottie(345.6)),
        f("Robot 24", 4, (160, 120), 200.0, 6.0, Robot(2.0 / 3.0)),
        f("Robot 36", 8, (320, 240), 150.0, 9.0, Robot36),
        f("Robot 72", 12, (320, 240), 300.0, 9.0, Robot(1.0)),
        f("PD 50", 93, (320, 256), 388.16, 20.0, Pd(91.52)),
        f("PD 90", 99, (320, 256), 703.04, 20.0, Pd(170.24)),
        f("PD 120", 95, (640, 496), 508.48, 20.0, Pd(121.6)),
        f("PD 160", 98, (512, 400), 804.416, 20.0, Pd(195.584)),
        f("PD 180", 96, (640, 496), 754.24, 20.0, Pd(183.04)),
        f("PD 240", 97, (640, 496), 1000.0, 20.0, Pd(244.48)),
        f("PD 290", 94, (800, 616), 937.28, 20.0, Pd(228.8)),
        // Igual que Martin M1 con la mitad de renglones.
        f("Martin M3", 36, (320, 128), 446.446, 4.862, Martin(146.432)),
    ]
};

impl Format {
    fn scans(&self) -> Vec<Scan> {
        let scan = |chan, start, len| Scan { chan, start, len };
        match self.layout {
            Layout::Martin(c) => {
                let at = |i: f64| self.sync + 0.572 + i * (c + 0.572);
                vec![
                    scan(Chan::G, at(0.0), c),
                    scan(Chan::B, at(1.0), c),
                    scan(Chan::R, at(2.0), c),
                ]
            }
            Layout::Scottie(c) => vec![
                scan(Chan::G, -2.0 * c - 1.5, c),
                scan(Chan::B, -c, c),
                scan(Chan::R, self.sync + 1.5, c),
            ],
            Layout::Robot(k) => vec![
                scan(Chan::Y, 12.0 * k, 138.0 * k),
                scan(Chan::Cr, 156.0 * k, 69.0 * k),
                scan(Chan::Cb, 231.0 * k, 69.0 * k),
            ],
            Layout::Robot36 => vec![
                scan(Chan::Y, self.sync + 3.0, 88.0),
                scan(Chan::Alternate, self.sync + 3.0 + 88.0 + 6.0, 44.0),
            ],
            Layout::Pd(c) => {
                let at = |i: f64| self.sync + 2.08 + i * c;
                vec![
                    scan(Chan::Y, at(0.0), c),
                    scan(Chan::Cr, at(1.0), c),
                    scan(Chan::Cb, at(2.0), c),
                    scan(Chan::Y2, at(3.0), c),
                ]
            }
        }
    }

    /// Del final del código VIS al primer pulso de sincronismo (ms).
    fn first_sync(&self) -> f64 {
        match self.layout {
            // Un pulso extra al principio.
            Layout::Scottie(c) => 9.0 + 2.0 * (c + 1.5),
            _ => 0.0,
        }
    }

    /// Renglones de la imagen por cada pulso.
    fn rows(&self) -> usize {
        if matches!(self.layout, Layout::Pd(_)) {
            2
        } else {
            1
        }
    }

    fn lines(&self) -> usize {
        self.height / self.rows()
    }

    /// Pulsos que hay que juntar para tener el color completo.
    fn group(&self) -> usize {
        if matches!(self.layout, Layout::Robot36) {
            2
        } else {
            1
        }
    }
}

/// Lo que va pasando con las imágenes.
pub enum Event {
    Start {
        format: &'static Format,
    },
    /// Renglones seguidos desde `y`, en RGB.
    Rows {
        y: usize,
        rgb: Vec<u8>,
    },
    /// La imagen terminada (los renglones que llegaron), ya enderezada.
    End {
        format: &'static Format,
        rgb: Vec<u8>,
        height: usize,
    },
}

/// Audio (`wsjt::RATE`) a imágenes.
pub struct Sstv {
    phase: f32,
    filter: FirDecimator,
    prev: Complex32,
    /// La señal, centrada en [`MIX_HZ`]. La primera es la muestra `base`.
    signal: Vec<[i16; 2]>,
    base: usize,
    vis: VisDetector,
    pulses: PulseDetector,
    image: Option<Image>,
}

impl Default for Sstv {
    fn default() -> Self {
        let rate = RATE as f32;
        Self {
            phase: 0.0,
            filter: FirDecimator::new(lowpass(taps_for_transition(600.0 / rate), 900.0 / rate), 1),
            prev: Complex32::default(),
            signal: Vec::new(),
            base: 0,
            vis: VisDetector::default(),
            pulses: PulseDetector::default(),
            image: None,
        }
    }
}

const MIX_HZ: f32 = 1900.0;
/// De −1..1 a enteros, con margen para el sobrepaso del filtro.
const SCALE: f32 = 20_000.0;

/// Frecuencia según lo que gira la señal entre dos muestras. Sumar varios giros antes de
/// convertir da un promedio en el que pesa más la señal que el ruido.
fn hz(turn: Complex32) -> f32 {
    MIX_HZ + turn.arg() * RATE as f32 / TAU
}

impl Sstv {
    pub fn process(&mut self, audio: &[f32], events: &mut Vec<Event>) {
        let mixed: Vec<Complex32> = audio
            .iter()
            .map(|&x| {
                self.phase = (self.phase - TAU * MIX_HZ / RATE as f32) % TAU;
                Complex32::from_polar(x, self.phase)
            })
            .collect();
        let mut base = Vec::new();
        self.filter.process(&mixed, &mut base);
        for z in base {
            let turn = z * self.prev.conj();
            self.prev = z;
            self.signal
                .push([(z.re * SCALE) as i16, (z.im * SCALE) as i16]);
            let now = self.base + self.signal.len();
            if let Some((format, shift)) = self.vis.push(z, now) {
                self.finish(events);
                let sync = self.vis.end as f64 + format.first_sync() * MS;
                self.start(format, sync, shift, events);
            }
            if self.image.is_none()
                && let Some((format, sync)) = self.pulses.push(turn, now)
            {
                let signal = Samples::new(&self.signal, self.base);
                let shift = signal.mean(sync, sync + format.sync * MS) - SYNC_HZ;
                if shift.abs() < MAX_SHIFT_HZ {
                    self.start(format, sync, shift, events);
                }
            }
        }
        if let Some(image) = &mut self.image {
            image.advance(Samples::new(&self.signal, self.base), events);
            if image.done {
                self.finish(events);
            }
        } else if self.signal.len() as f64 > 1.5 * KEEP_S * RATE {
            let extra = self.signal.len() - (KEEP_S * RATE) as usize;
            self.signal.drain(..extra);
            self.base += extra;
        }
    }

    fn start(&mut self, format: &'static Format, sync: f64, shift: f32, events: &mut Vec<Event>) {
        self.image = Some(Image::new(format, sync, shift));
        events.push(Event::Start { format });
    }

    /// Cierra la imagen en curso, si hay, con lo que haya llegado.
    pub fn finish(&mut self, events: &mut Vec<Event>) {
        self.pulses = PulseDetector::default();
        if let Some(image) = self.image.take() {
            let (rgb, height) = image.render_all(Samples::new(&self.signal, self.base));
            events.push(Event::End {
                format: image.format,
                rgb,
                height,
            });
        }
    }

    pub fn reset(&mut self, events: &mut Vec<Event>) {
        self.finish(events);
        self.base += self.signal.len();
        self.signal.clear();
        self.vis = VisDetector::default();
    }
}

/// La señal recibida, por número de muestra desde el arranque.
#[derive(Clone, Copy)]
struct Samples<'a> {
    signal: &'a [[i16; 2]],
    base: usize,
}

impl<'a> Samples<'a> {
    fn new(signal: &'a [[i16; 2]], base: usize) -> Self {
        Self { signal, base }
    }

    fn end(&self) -> f64 {
        (self.base + self.signal.len()) as f64
    }

    fn get(&self, at: i64) -> Complex32 {
        usize::try_from(at - self.base as i64)
            .ok()
            .and_then(|i| self.signal.get(i))
            .map_or_else(Complex32::default, |z| {
                Complex32::new(z[0] as f32, z[1] as f32)
            })
    }

    /// Frecuencia media entre dos momentos.
    fn mean(&self, from: f64, to: f64) -> f32 {
        let a = from.round() as i64;
        let b = (to.round() as i64).max(a + 1);
        let mut prev = self.get(a - 1);
        let mut turn = Complex32::default();
        for i in a..b {
            let z = self.get(i);
            turn += z * prev.conj();
            prev = z;
        }
        hz(turn)
    }
}

/// Cuánto se parece a un pulso de sincronismo: de −1 (imagen) a 1.
fn sync_level(f: f32) -> f32 {
    ((1350.0 - f) / 100.0).clamp(-1.0, 1.0)
}

/// Busca el código que anuncia una imagen: 300 ms de 1900 Hz, un bit de arranque de 1200 Hz,
/// ocho bits de 30 ms (1100 Hz = 1, 1300 Hz = 0; el último es de paridad) y uno de parada.
///
/// Cada bit se compara con los tonos exactos durante sus 30 ms, así se lo entiende aunque la
/// señal sea débil.
#[derive(Default)]
struct VisDetector {
    sum: Complex32,
    count: usize,
    phase: f32,
    /// La señal centrada en [`VIS_HZ`], una muestra por milisegundo.
    recent: VecDeque<Complex32>,
    /// Mejor coincidencia hasta ahora: parecido, formato, corrimiento y dónde termina.
    best: Option<(f32, &'static Format, f32, usize)>,
    /// Dónde terminó el último código aceptado.
    end: usize,
}

const VIS_HZ: f32 = 1500.0;
const VIS_BIT: usize = 30;
const VIS_BITS: usize = 10;
const VIS_LEADER: usize = 220;
const VIS_LEN: usize = VIS_BITS * VIS_BIT + VIS_LEADER;

impl VisDetector {
    fn push(&mut self, z: Complex32, now: usize) -> Option<(&'static Format, f32)> {
        self.phase = (self.phase + TAU * (MIX_HZ - VIS_HZ) / RATE as f32) % TAU;
        self.sum += z * Complex32::from_polar(1.0, self.phase);
        self.count += 1;
        if self.count < MS as usize {
            return None;
        }
        self.recent.push_back(self.sum);
        (self.sum, self.count) = (Complex32::default(), 0);
        if self.recent.len() > VIS_LEN {
            self.recent.pop_front();
            if let Some((score, format, shift)) = self.check()
                && self.best.as_ref().is_none_or(|b| score > b.0)
            {
                self.best = Some((score, format, shift, now));
            }
        }
        // Coincide durante varios milisegundos: vale el mejor.
        let &(_, format, shift, end) = self.best.as_ref()?;
        if now - end < 20 * MS as usize {
            return None;
        }
        self.best = None;
        self.end = end;
        self.recent.clear();
        Some((format, shift))
    }

    /// Qué parte de la energía de un tramo está en un tono (0 a 1).
    fn tone(&self, start: usize, len: usize, freq: f32) -> f32 {
        let turn = Complex32::from_polar(1.0, -TAU * (freq - VIS_HZ) / 1000.0);
        let mut osc = Complex32::new(1.0, 0.0);
        let (mut sum, mut energy) = (Complex32::default(), 0.0);
        for z in self.recent.range(start..start + len) {
            sum += z * osc;
            energy += z.norm_sqr();
            osc *= turn;
        }
        sum.norm_sqr() / (len as f32 * energy + 1e-20)
    }

    /// Si lo último que llegó es un código entero: parecido, formato y corrimiento de frecuencia.
    fn check(&self) -> Option<(f32, &'static Format, f32)> {
        // La portadora de 1900 Hz dice cuánto se erró la sintonía.
        let leader = VIS_LEADER - 15;
        let mut turn = Complex32::default();
        for (a, b) in self.recent.iter().zip(self.recent.range(1..leader)) {
            turn += b * a.conj();
        }
        let shift = turn.arg() * 1000.0 / TAU + VIS_HZ - 1900.0;
        if shift.abs() > MAX_SHIFT_HZ {
            return None;
        }
        let steady = (0..4)
            .map(|i| self.tone(i * 50, 50, 1900.0 + shift))
            .fold(1.0, f32::min);
        if steady < 0.3 {
            return None;
        }
        let bit = |i: usize, f: f32| self.tone(VIS_LEADER + i * VIS_BIT, VIS_BIT, f + shift);
        let mut score = bit(0, SYNC_HZ).min(bit(VIS_BITS - 1, SYNC_HZ));
        if score < 0.3 {
            return None;
        }
        let mut code = 0u8;
        for i in 0..8 {
            let (one, zero) = (bit(i + 1, 1100.0), bit(i + 1, 1300.0));
            if one.max(zero) < 0.25 || one.max(zero) < 2.0 * one.min(zero) {
                return None;
            }
            code |= ((one > zero) as u8) << i;
            score += one.max(zero);
        }
        if !code.count_ones().is_multiple_of(2) {
            return None;
        }
        let format = FORMATS.iter().find(|f| f.vis == code & 0x7f)?;
        Some((score, format, shift))
    }
}

/// Reconoce una imagen ya empezada por el ritmo de sus pulsos.
#[derive(Default)]
struct PulseDetector {
    window: VecDeque<Complex32>,
    sum: Complex32,
    since: Option<usize>,
    /// Centro y duración (muestras) de los últimos pulsos.
    pulses: VecDeque<(f64, f64)>,
}

/// Pulsos seguidos que tienen que caer a tiempo.
const PULSES: usize = 7;

impl PulseDetector {
    /// Devuelve el formato y dónde empieza su primer pulso.
    fn push(&mut self, turn: Complex32, now: usize) -> Option<(&'static Format, f64)> {
        self.sum += turn;
        self.window.push_back(turn);
        // Promedio de 3 ms.
        let len = 3.0 * MS;
        if self.window.len() as f64 > len {
            self.sum -= self.window.pop_front().unwrap_or_default();
        }
        let on = sync_level(hz(self.sum)) > 0.0;
        match self.since {
            None if on => self.since = Some(now),
            Some(start) if !on => {
                self.since = None;
                let center = (start + now) as f64 / 2.0 - len / 2.0;
                self.pulses.push_back((center, (now - start) as f64));
                while self
                    .pulses
                    .front()
                    .is_some_and(|p| p.0 < center - (KEEP_S - 0.5) * RATE)
                {
                    self.pulses.pop_front();
                }
                return self.find();
            }
            _ => {}
        }
        None
    }

    fn find(&self) -> Option<(&'static Format, f64)> {
        let &(last, _) = self.pulses.back()?;
        let mut found: Option<(&'static Format, f64)> = None;
        for format in &FORMATS {
            let half = |len: f64| (len / (format.sync * MS)).clamp(0.0, 9.0);
            // Un formato con el doble de tiempo entre pulsos también coincidiría.
            if found.is_some_and(|(f, _)| f.period <= format.period) {
                continue;
            }
            let at = |k: usize| {
                let want = last - k as f64 * format.period * MS;
                let slack = (0.7 + 0.15 * k as f64) * MS;
                self.pulses
                    .iter()
                    .find(|p| (p.0 - want).abs() < slack && (0.6..1.6).contains(&half(p.1)))
            };
            let run = (0..).take_while(|&k| at(k).is_some()).count();
            if run >= PULSES {
                let first = at(run - 1)?.0 - format.sync * MS / 2.0;
                found = Some((format, first));
            }
        }
        found
    }
}

/// Una imagen que se está recibiendo.
struct Image {
    format: &'static Format,
    scans: Vec<Scan>,
    /// Corrimiento de frecuencia por error de sintonía.
    shift: f32,
    /// Recta que da el momento de cada pulso.
    first: f64,
    period: f64,
    /// Dónde se vio cada pulso; `None` si no se lo encontró.
    syncs: Vec<Option<f64>>,
    /// Robot 36: a favor (positivo) o en contra de que los renglones pares lleven Cr.
    parity: f32,
    done: bool,
}

impl Image {
    fn new(format: &'static Format, first: f64, shift: f32) -> Self {
        Self {
            format,
            scans: format.scans(),
            shift,
            first,
            period: format.period * MS,
            syncs: Vec::new(),
            parity: 0.0,
            done: false,
        }
    }

    /// Momento del pulso de un renglón según la recta.
    fn on_line(&self, line: usize) -> f64 {
        self.first + line as f64 * self.period
    }

    /// Momento del pulso de un renglón. Sigue la recta, salvo que los pulsos vecinos muestren un
    /// salto (audio que se cortó) o un reloj que no es parejo.
    fn sync(&self, line: usize) -> f64 {
        let near = 6;
        let from = line.saturating_sub(near);
        let to = (line + near + 1).min(self.syncs.len());
        let mut off: Vec<f64> = (from..to)
            .filter_map(|k| self.syncs[k].map(|p| p - self.on_line(k)))
            .collect();
        off.sort_by(f64::total_cmp);
        let jump = off.get(off.len() / 2).copied().unwrap_or(0.0);
        let real = off.len() >= 3 && jump.abs() > 0.3 * MS;
        self.on_line(line) + if real { jump } else { 0.0 }
    }

    /// Dónde se espera el próximo pulso, según los últimos vistos.
    fn expected(&self, line: usize) -> f64 {
        let mut last: Vec<f64> = (0..self.syncs.len())
            .rev()
            .take(8)
            .filter_map(|k| self.syncs[k].map(|p| p + (line - k) as f64 * self.period))
            .take(3)
            .collect();
        last.sort_by(f64::total_cmp);
        last.get(last.len() / 2)
            .copied()
            .unwrap_or_else(|| self.on_line(line))
    }

    /// Procesa los renglones que ya llegaron enteros.
    fn advance(&mut self, s: Samples, events: &mut Vec<Event>) {
        let last = self.scans.last().map_or(0.0, |c| c.start + c.len);
        while !self.done && s.end() > self.expected(self.syncs.len()) + (last + 15.0) * MS {
            let line = self.syncs.len();
            let sync = self.find_sync(s, line);
            self.syncs.push(sync);
            self.fit();
            self.vote_parity(s, line);
            let group = self.format.group();
            if (line + 1).is_multiple_of(group) {
                let first = line + 1 - group;
                let rows = self.format.rows();
                events.push(Event::Rows {
                    y: first * rows,
                    rgb: self.render(s, first),
                });
            }
            self.done = line + 1 == self.format.lines() || self.lost();
        }
    }

    /// Busca el pulso de un renglón cerca de donde tiene que estar: donde más se concentra la
    /// energía en el tono de sincronismo.
    fn find_sync(&self, s: Samples, line: usize) -> Option<f64> {
        let len = (self.format.sync * MS).round() as usize;
        // Al principio, con más margen: hay programas que omiten el pulso extra de Scottie.
        // También si se dejaron de ver.
        let sure = line >= 4 && self.syncs.iter().rev().take(3).flatten().count() > 0;
        let reach = if sure { 3.0 * MS } else { 12.0 * MS } as usize;
        let from = self.expected(line).round() as i64 - reach as i64;
        let turn = Complex32::from_polar(1.0, -TAU * (SYNC_HZ + self.shift - MIX_HZ) / RATE as f32);
        let mut osc = Complex32::new(1.0, 0.0);
        let mut sums = vec![(Complex32::default(), 0.0f32)];
        for i in 0..2 * reach + len {
            let z = s.get(from + i as i64);
            sums.push((sums[i].0 + z * osc, sums[i].1 + z.norm_sqr()));
            osc *= turn;
        }
        let score = |i: usize| {
            let (a, b) = (sums[i], sums[i + len]);
            (b.0 - a.0).norm_sqr() / (len as f32 * (b.1 - a.1) + 1.0)
        };
        let (best, level) = (0..=2 * reach)
            .map(|i| (i, score(i)))
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        (level > 0.5).then_some((from + best as i64) as f64)
    }

    /// Ajusta la recta a los pulsos vistos, sin contar los que quedan muy lejos.
    fn fit(&mut self) {
        let nominal = self.format.period * MS;
        let mut points: Vec<(f64, f64)> = self
            .syncs
            .iter()
            .enumerate()
            .filter_map(|(k, p)| p.map(|p| (k as f64, p)))
            .collect();
        if points.len() < 3 {
            return;
        }
        let median = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        // Al principio el ritmo se da por bueno; después se mide.
        let mut line = (
            median(&mut points.iter().map(|p| p.1 - p.0 * nominal).collect()),
            nominal,
        );
        for _ in 0..3 {
            let off = |p: &(f64, f64)| (p.1 - line.0 - p.0 * line.1).abs();
            let limit = 3.0 * median(&mut points.iter().map(off).collect()) + 2.0;
            if points.len() < 10 {
                break;
            }
            // El primer paso tolera el desvío acumulado por la diferencia de relojes.
            let drift = if line.1 == nominal {
                0.002 * nominal
            } else {
                0.0
            };
            points.retain(|p| off(p) <= limit + drift * p.0);
            let n = points.len() as f64;
            let (mx, my) = points
                .iter()
                .fold((0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n));
            let (sxx, sxy) = points.iter().fold((0.0, 0.0), |a, p| {
                let dx = p.0 - mx;
                (a.0 + dx * dx, a.1 + dx * (p.1 - my))
            });
            let slope = sxy / sxx;
            if !(slope / nominal - 1.0).abs().lt(&0.005) {
                break;
            }
            line = (my - slope * mx, slope);
        }
        (self.first, self.period) = line;
    }

    /// Robot 36 avisa qué color manda cada renglón: 1500 Hz para Cr y 2300 Hz para Cb.
    fn vote_parity(&mut self, s: Samples, line: usize) {
        if self.format.group() == 1 {
            return;
        }
        let start = self.sync(line) + (self.format.sync + 3.0 + 88.0) * MS;
        let f = s.mean(start + 0.8 * MS, start + 3.7 * MS) - self.shift;
        let vote = ((1900.0 - f) / 400.0).clamp(-1.0, 1.0);
        self.parity += if line.is_multiple_of(2) { vote } else { -vote };
    }

    /// La señal se fue: casi ninguno de los últimos pulsos se vio.
    fn lost(&self) -> bool {
        let recent = (5000.0 / self.format.period).clamp(8.0, 20.0) as usize;
        self.syncs.len() > recent
            && self.syncs.iter().rev().take(recent).flatten().count() * 6 < recent
    }

    /// Un tramo del renglón, de 0 (negro) a 255.
    fn scan(&self, s: Samples, line: usize, scan: &Scan) -> Vec<f32> {
        let width = self.format.width;
        let scale = self.period / self.format.period;
        let start = self.sync(line) + scan.start * scale;
        let step = scan.len * scale / width as f64;
        // Los puntos muy cortos se promedian con los vecinos (menos ruido), sin salirse del tramo.
        let half = step.max(3.0) / 2.0;
        // El filtro mezcla el comienzo y el final con lo de al lado; en el color se nota más.
        let edge = match scan.chan {
            Chan::Cr | Chan::Cb | Chan::Alternate => 4.0,
            _ => 1.0,
        };
        let (low, high) = (start + half + edge, start + scan.len * scale - half - edge);
        (0..width)
            .map(|x| {
                let at = (start + (x as f64 + 0.5) * step).clamp(low, high);
                let f = s.mean(at - half, at + half) - self.shift;
                ((f - BLACK_HZ) / (WHITE_HZ - BLACK_HZ) * 255.0).clamp(0.0, 255.0)
            })
            .collect()
    }

    /// Los renglones que dependen de los pulsos `line`… (un grupo), en RGB.
    fn render(&self, s: Samples, line: usize) -> Vec<u8> {
        let mut lumas = Vec::new();
        let (mut r, mut g, mut b) = (Vec::new(), Vec::new(), Vec::new());
        let (mut cr, mut cb) = (Vec::new(), Vec::new());
        for k in line..line + self.format.group() {
            for scan in &self.scans {
                let v = self.scan(s, k, scan);
                match scan.chan {
                    Chan::R => r = v,
                    Chan::G => g = v,
                    Chan::B => b = v,
                    Chan::Y | Chan::Y2 => lumas.push(v),
                    Chan::Cr => cr = v,
                    Chan::Cb => cb = v,
                    Chan::Alternate if k.is_multiple_of(2) == (self.parity >= 0.0) => cr = v,
                    Chan::Alternate => cb = v,
                }
            }
        }
        let mut out = Vec::new();
        if lumas.is_empty() {
            for x in 0..self.format.width {
                out.extend([r[x] as u8, g[x] as u8, b[x] as u8]);
            }
        }
        for y in lumas {
            for x in 0..self.format.width {
                let (cr, cb) = (cr[x] - 128.0, cb[x] - 128.0);
                out.extend([
                    (y[x] + 1.402 * cr) as u8,
                    (y[x] - 0.344 * cb - 0.714 * cr) as u8,
                    (y[x] + 1.772 * cb) as u8,
                ]);
            }
        }
        out
    }

    /// La imagen con la recta definitiva, hasta el último renglón que se vio llegar.
    fn render_all(&self, s: Samples) -> (Vec<u8>, usize) {
        let group = self.format.group();
        // En el ruido también aparece algún pulso suelto.
        let steady = |k: &usize| {
            let near = &self.syncs[k.saturating_sub(5)..=*k];
            near[near.len() - 1].is_some() && near.iter().flatten().count() * 3 >= near.len() * 2
        };
        let seen = (0..self.syncs.len()).rev().find(steady);
        let lines = if self.syncs.len() == self.format.lines() && !self.lost() {
            self.syncs.len()
        } else {
            seen.map_or(0, |k| k + 1)
        };
        let lines = lines / group * group;
        let rgb = (0..lines)
            .step_by(group)
            .flat_map(|k| self.render(s, k))
            .collect();
        (rgb, lines * self.format.rows())
    }
}

/// El modo SSTV de un oyente.
pub struct SstvDecoder {
    mode: DigitalMode,
    inner: Sstv,
    tx: mpsc::Sender<DspOutput>,
    store: Arc<ImageStore>,
    dial: u64,
    /// Número de la imagen en curso, para que la web no mezcle renglones de dos.
    id: u16,
}

impl SstvDecoder {
    pub fn new(mode: DigitalMode, ctx: &super::Context) -> Self {
        Self {
            mode,
            inner: Sstv::default(),
            tx: ctx.tx.clone(),
            store: ctx.images.clone(),
            dial: 0,
            id: 0,
        }
    }

    fn emit(&mut self, events: Vec<Event>) {
        for ev in events {
            let out = match ev {
                Event::Start { format } => {
                    self.id = self.id.wrapping_add(1);
                    DspOutput::ImageStart {
                        mode: self.mode,
                        id: self.id,
                        format: format.name,
                        width: format.width,
                        height: format.height,
                    }
                }
                Event::Rows { y, rgb } => DspOutput::ImageRows {
                    id: self.id,
                    y: y as u16,
                    rgb,
                },
                Event::End {
                    format,
                    rgb,
                    height,
                } => {
                    self.save(format, rgb, height);
                    continue;
                }
            };
            let _ = self.tx.try_send(out);
        }
    }

    /// Guarda la imagen sin demorar el audio, y avisa.
    fn save(&self, format: &'static Format, rgb: Vec<u8>, height: usize) {
        let keep = height as f64 >= MIN_PART * format.height as f64;
        let info = new_info(super::wsjt::now_ms(), self.dial, format.name);
        let (tx, store) = (self.tx.clone(), self.store.clone());
        let (mode, id) = (self.mode, self.id);
        let work = move || {
            let image = keep
                .then(|| store.save(info, &rgb, format.width, height))
                .and_then(|r| {
                    r.inspect_err(|e| tracing::warn!("no se pudo guardar la imagen: {e:#}"))
                        .ok()
                });
            let _ = tx.blocking_send(DspOutput::ImageEnd { mode, id, image });
        };
        let _ = std::thread::Builder::new()
            .name("sstv-png".into())
            .spawn(work);
    }
}

impl Decoder for SstvDecoder {
    fn audio(&mut self, pcm: &[i16], dial: u64) {
        self.dial = dial;
        let audio: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();
        let mut events = Vec::new();
        self.inner.process(&audio, &mut events);
        self.emit(events);
    }

    fn retune(&mut self) {
        let mut events = Vec::new();
        self.inner.reset(&mut events);
        self.emit(events);
    }
}

/// Al cambiar de modo o desconectarse, lo recibido no se pierde.
impl Drop for SstvDecoder {
    fn drop(&mut self) {
        self.retune();
    }
}

#[cfg(test)]
mod tests {
    use super::super::text::testing::noise;
    use super::*;

    fn format(name: &str) -> &'static Format {
        FORMATS.iter().find(|f| f.name == name).unwrap()
    }

    /// Imagen de prueba: degradés y un recuadro.
    fn pixel(f: &Format, x: usize, y: usize) -> [f32; 3] {
        let (u, v) = (x as f32 / f.width as f32, y as f32 / f.height as f32);
        if (0.3..0.5).contains(&u) && (0.2..0.7).contains(&v) {
            [230.0, 60.0, 40.0]
        } else {
            [40.0 + 180.0 * u, 200.0 - 150.0 * v, 60.0 + 120.0 * v]
        }
    }

    /// Transmisor. `clock` es el error de reloj (1 = ninguno) y `shift` el de sintonía.
    struct Tx {
        out: Vec<f32>,
        phase: f64,
        time: f64,
        clock: f64,
        shift: f64,
    }

    impl Tx {
        fn tone(&mut self, freq: f64, ms: f64) {
            self.time += ms * MS * self.clock;
            while (self.out.len() as f64) < self.time {
                self.phase = (self.phase + (freq + self.shift) / RATE) % 1.0;
                self.out
                    .push((self.phase * std::f64::consts::TAU).sin() as f32 * 0.3);
            }
        }

        fn image(f: &Format, vis: bool, clock: f64, shift: f64) -> Vec<f32> {
            let mut tx = Tx {
                out: Vec::new(),
                phase: 0.0,
                time: 0.0,
                clock,
                shift,
            };
            tx.tone(1900.0, 50.0);
            if vis {
                tx.tone(1900.0, 300.0);
                tx.tone(1200.0, 10.0);
                tx.tone(1900.0, 300.0);
                tx.tone(1200.0, 30.0);
                let parity = (f.vis.count_ones() as u8 & 1) << 7;
                for i in 0..8 {
                    let one = (f.vis | parity) >> i & 1 == 1;
                    tx.tone(if one { 1100.0 } else { 1300.0 }, 30.0);
                }
                tx.tone(1200.0, 30.0);
            }
            if f.first_sync() > 0.0 {
                tx.tone(1200.0, 9.0);
            }
            // Los tramos y el pulso, en orden; lo que queda entre ellos es negro.
            let mut parts: Vec<(f64, f64, Option<Chan>)> = vec![(0.0, f.sync, None)];
            parts.extend(f.scans().iter().map(|s| (s.start, s.len, Some(s.chan))));
            parts.sort_by(|a, b| a.0.total_cmp(&b.0));
            let start = -f.first_sync().min(1.0) * (f.first_sync() - 9.0);
            for line in 0..f.lines() {
                let mut at = start;
                for &(from, len, chan) in &parts {
                    let mark = if chan == Some(Chan::Alternate) && line % 2 == 1 {
                        2300.0
                    } else {
                        1500.0
                    };
                    tx.tone(mark, from - at);
                    at = from + len;
                    let Some(chan) = chan else {
                        tx.tone(1200.0, len);
                        continue;
                    };
                    for x in 0..f.width {
                        let y = line * f.rows() + (chan == Chan::Y2) as usize;
                        let [r, g, b] = pixel(f, x, y);
                        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
                        let (cr, cb) = (128.0 + (r - luma) / 1.402, 128.0 + (b - luma) / 1.772);
                        let v = match chan {
                            Chan::R => r,
                            Chan::G => g,
                            Chan::B => b,
                            Chan::Y | Chan::Y2 => luma,
                            Chan::Cr => cr,
                            Chan::Cb => cb,
                            Chan::Alternate if line % 2 == 0 => cr,
                            Chan::Alternate => cb,
                        };
                        let freq = 1500.0 + v as f64 * 800.0 / 255.0;
                        tx.tone(freq, len / f.width as f64);
                    }
                }
                tx.tone(1500.0, start + f.period - at);
            }
            tx.out.extend([0.0; 2400]);
            tx.out
        }
    }

    /// Imágenes terminadas: formato, puntos y alto.
    fn decode(audio: &[f32]) -> Vec<(&'static Format, Vec<u8>, usize)> {
        let mut sstv = Sstv::default();
        let mut events = Vec::new();
        for block in audio.chunks(240) {
            sstv.process(block, &mut events);
        }
        sstv.finish(&mut events);
        let ended = events.into_iter().filter_map(|e| match e {
            Event::End {
                format,
                rgb,
                height,
            } => Some((format, rgb, height)),
            _ => None,
        });
        ended.collect()
    }

    /// Error medio por color, suponiendo que la imagen empieza en el renglón `top`.
    fn error(f: &Format, rgb: &[u8], top: usize) -> f32 {
        let total: f32 = rgb
            .chunks(3)
            .enumerate()
            .map(|(i, p)| {
                let want = pixel(f, i % f.width, top + i / f.width);
                (0..3).map(|c| (p[c] as f32 - want[c]).abs()).sum::<f32>()
            })
            .sum();
        total / rgb.len() as f32
    }

    #[test]
    fn formats_add_up() {
        for f in &FORMATS {
            let scans = f.scans();
            let first = scans.iter().fold(0.0f64, |a, s| a.min(s.start));
            let last = scans.iter().fold(0.0f64, |a, s| a.max(s.start + s.len));
            assert!(
                (-0.001..2.0).contains(&(f.period - (last - first))),
                "{}: {}",
                f.name,
                f.period - (last - first)
            );
            assert!(FORMATS.iter().filter(|o| o.vis == f.vis).count() == 1);
        }
    }

    #[test]
    fn decodes_with_clock_and_tuning_errors() {
        for (name, clock, shift) in [
            ("Robot 36", 1.0002, 40.0),
            ("Martin M2", 0.9997, -70.0),
            ("Scottie S2", 1.0015, 0.0),
            ("PD 50", 0.9999, 90.0),
        ] {
            let f = format(name);
            let images = decode(&Tx::image(f, true, clock, shift));
            let [(got, rgb, height)] = &images[..] else {
                panic!("{name}: {} imágenes", images.len());
            };
            assert_eq!((got.name, *height), (name, f.height));
            let e = error(f, rgb, 0);
            assert!(e < 6.0, "{name}: error {e}");
        }
    }

    #[test]
    fn tolerates_noise() {
        // SNR de unos 6 dB en 3 kHz.
        let f = format("Martin M2");
        let mut n = noise(0.15);
        let audio: Vec<f32> = Tx::image(f, true, 1.0001, 20.0)
            .iter()
            .map(|x| x + n())
            .collect();
        let images = decode(&audio);
        assert_eq!(images.len(), 1);
        assert_eq!((images[0].0.name, images[0].2), ("Martin M2", 256));
        let e = error(f, &images[0].1, 0);
        assert!(e < 40.0, "error {e}");
    }

    /// Sin el código, o empezando por la mitad, se reconoce por el ritmo.
    #[test]
    fn joins_in_the_middle() {
        for name in ["Robot 36", "Robot 72", "Scottie S2"] {
            let f = format(name);
            let audio = Tx::image(f, false, 1.0001, 15.0);
            let skip = 40;
            let from = ((f.first_sync() + (skip as f64 - 0.5) * f.period) * MS) as usize;
            let images = decode(&audio[from..]);
            let [(got, rgb, height)] = &images[..] else {
                panic!("{name}: {} imágenes", images.len());
            };
            assert_eq!(got.name, name);
            assert!(*height + skip + 4 > f.height, "{name}: {height}");
            let e = error(f, rgb, f.height - height);
            assert!(e < 12.0, "{name}: error {e}");
        }
    }

    /// Se perdieron 5 ms de audio por la mitad.
    #[test]
    fn survives_a_gap() {
        let f = format("Robot 36");
        let mut audio = Tx::image(f, true, 1.0, 0.0);
        let half = audio.len() / 2;
        audio.drain(half..half + 60);
        let images = decode(&audio);
        assert_eq!((images.len(), images[0].2), (1, 240));
        let e = error(f, &images[0].1, 0);
        assert!(e < 6.0, "error {e}");
    }

    #[test]
    fn keeps_what_arrived() {
        let f = format("Martin M2");
        let mut audio = Tx::image(f, true, 1.0, 0.0);
        audio.truncate(audio.len() / 2);
        let mut n = noise(0.1);
        audio.extend((0..RATE as usize * 10).map(|_| n()));
        let images = decode(&audio);
        assert_eq!(images.len(), 1);
        assert!((120..=132).contains(&images[0].2), "{}", images[0].2);
        let e = error(f, &images[0].1, 0);
        assert!(e < 7.0, "error {e}");
    }

    #[test]
    fn stays_quiet_on_noise() {
        let mut n = noise(0.3);
        let audio: Vec<f32> = (0..RATE as usize * 60).map(|_| n()).collect();
        assert!(decode(&audio).is_empty());
    }

    /// Grabaciones reales: `SSTV_RAW=archivo.raw` (16 bits, 12 kHz) `SSTV_OUT=carpeta`.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let path = std::path::PathBuf::from(std::env::var("SSTV_RAW").unwrap());
        let out = std::path::PathBuf::from(std::env::var("SSTV_OUT").unwrap());
        let raw = std::fs::read(&path).unwrap();
        let audio: Vec<f32> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
            .collect();
        for (i, (f, rgb, height)) in decode(&audio).iter().enumerate() {
            println!("{} {}x{height}", f.name, f.width);
            if *height > 0 {
                let name = format!("{}-{i}.png", path.file_stem().unwrap().to_string_lossy());
                let png = super::super::images::png(rgb, f.width, *height).unwrap();
                std::fs::write(out.join(name), png).unwrap();
            }
        }
    }
}
