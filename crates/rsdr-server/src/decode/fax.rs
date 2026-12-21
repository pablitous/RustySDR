//! Fax meteorológico (WEFAX): mapas del tiempo y fotos de satélite en HF.
//!
//! Es como la SSTV pero lento: 120 renglones por minuto, de 1500 Hz (negro) a 2300 Hz (blanco).
//! Cada imagen empieza con un tono de aviso (blanco y negro alternados 300 veces por segundo),
//! sigue con renglones que solo marcan dónde empieza cada uno, y termina con otro tono de 450.
//! No dice cuántos renglones tiene. Si se llega con la imagen empezada, se la reconoce porque cada
//! renglón se parece al anterior; lo que no se puede saber entonces es dónde está el borde.

use super::images::{ImageStore, new_info};
use super::{Decoder, DigitalMode};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_dsp::fir::{FirDecimator, lowpass, taps_for_transition};
use std::f32::consts::TAU;
use std::sync::Arc;
use tokio::sync::mpsc;

const RATE: usize = super::wsjt::RATE as usize;
const MIDDLE: f32 = 1900.0;
/// De la mitad al negro o al blanco (Hz).
const SWING: f32 = 400.0;
/// Error de sintonía que se corrige (Hz).
const MAX_SHIFT: f32 = 200.0;
/// Puntos por renglón: índice de cooperación 576.
pub const WIDTH: usize = 1809;
/// La imagen en vivo va a la mitad de tamaño, para no gastar tantos datos.
const LIVE: usize = WIDTH / 2;
/// Renglones por minuto.
const SPEEDS: [usize; 4] = [120, 60, 240, 90];
/// Tonos de principio, de principio para imágenes de baja resolución, y de final.
const TONES: [f32; 3] = [300.0, 675.0, 450.0];
/// Tramo (muestras) en el que se busca un tono, y cuántos seguidos hacen falta.
const TONE_LEN: usize = RATE / 4;
const TONE_RUN: usize = 6;
/// Partes en que se divide un renglón para compararlo con otros.
const BINS: usize = 100;
/// Renglones parecidos seguidos para dar por empezada una imagen.
const ALIKE: usize = 16;
/// Renglones sin señal para darla por terminada, y mínimo para guardarla.
const LOST: usize = 40;
const MIN_LINES: usize = 60;
const MAX_LINES: usize = 6000;

pub enum Event {
    Start {
        speed: usize,
    },
    /// Un renglón de la imagen en vivo, en gris.
    Row {
        y: usize,
        gray: Vec<u8>,
    },
    End {
        speed: usize,
        gray: Vec<u8>,
        height: usize,
    },
}

/// Audio (`wsjt::RATE`) a imágenes.
pub struct Fax {
    phase: f32,
    filter: FirDecimator,
    prev: Complex32,
    /// Lo que gira la señal entre una muestra y la siguiente; la primera es la número `base`.
    turns: Vec<Complex32>,
    base: usize,
    tone_at: usize,
    /// Tono que se está oyendo, y desde hace cuántos tramos.
    tone: (Option<usize>, usize),
    /// Próxima vez que se miran los renglones.
    check_at: usize,
    /// Renglones parecidos seguidos.
    alike: usize,
    /// Error de sintonía (Hz).
    shift: f32,
    state: State,
}

enum State {
    Idle,
    /// Renglones de ajuste: velocidad y lugar de cada marca.
    Phasing {
        since: usize,
        speed: usize,
        marks: Vec<f64>,
        misses: usize,
    },
    Image(Image),
}

struct Image {
    speed: usize,
    /// Comienzo del próximo renglón, y su duración.
    next: f64,
    period: f64,
    gray: Vec<u8>,
    lines: usize,
    lost: usize,
}

impl Default for Fax {
    fn default() -> Self {
        let rate = RATE as f32;
        Self {
            phase: 0.0,
            filter: FirDecimator::new(lowpass(taps_for_transition(500.0 / rate), 900.0 / rate), 1),
            prev: Complex32::default(),
            turns: Vec::new(),
            base: 0,
            tone_at: 0,
            tone: (None, 0),
            check_at: 0,
            alike: 0,
            shift: 0.0,
            state: State::Idle,
        }
    }
}

/// Nivel que corresponde a un giro: de −1 (negro) a 1 (blanco).
fn level(turn: Complex32) -> f32 {
    turn.arg() * RATE as f32 / TAU / SWING
}

fn period_of(speed: usize) -> f64 {
    (60 * RATE / speed) as f64
}

impl Fax {
    pub fn process(&mut self, audio: &[f32], events: &mut Vec<Event>) {
        let mixed: Vec<Complex32> = audio
            .iter()
            .map(|&x| {
                self.phase = (self.phase - TAU * MIDDLE / RATE as f32) % TAU;
                Complex32::from_polar(x, self.phase)
            })
            .collect();
        let mut base = Vec::new();
        self.filter.process(&mixed, &mut base);
        for z in base {
            self.turns.push(z * self.prev.conj());
            self.prev = z;
        }
        while self.tone_at + TONE_LEN <= self.end() {
            self.tones(events);
            self.tone_at += TONE_LEN;
        }
        if matches!(self.state, State::Image(_)) {
            self.lines(events);
        }
        while !matches!(self.state, State::Image(_)) && self.check_at + RATE / 2 <= self.end() {
            self.check_at += RATE / 2;
            self.look(events);
        }
        // Mientras no hay imagen se guardan los últimos segundos.
        let keep = match &self.state {
            State::Image(i) => i.next as usize,
            _ => self.end().saturating_sub(12 * RATE),
        };
        let drop = keep.min(self.tone_at).saturating_sub(self.base);
        if drop > RATE {
            self.turns.drain(..drop.min(self.turns.len()));
            self.base += drop;
        }
    }

    fn end(&self) -> usize {
        self.base + self.turns.len()
    }

    /// Suma de los giros entre dos momentos: su dirección da la frecuencia media.
    fn sum(&self, from: f64, to: f64) -> Complex32 {
        let a = (from.round() as usize).saturating_sub(self.base);
        let b = (to.round() as usize)
            .saturating_sub(self.base)
            .min(self.turns.len());
        self.turns.get(a..b).unwrap_or_default().iter().sum()
    }

    /// Busca los tonos de principio y de final en el último tramo.
    fn tones(&mut self, events: &mut Vec<Event>) {
        const STEP: usize = 4;
        let at = self.tone_at - self.base;
        let v: Vec<f32> = self.turns[at..at + TONE_LEN]
            .chunks(STEP)
            .map(|c| level(c.iter().sum()).clamp(-2.0, 2.0))
            .collect();
        let count = v.len() as f32;
        let mean = v.iter().sum::<f32>() / count;
        let power: f32 = v.iter().map(|x| (x - mean).powi(2)).sum();
        let heard = TONES.iter().position(|f| {
            let turn = TAU * f * STEP as f32 / RATE as f32;
            let z: Complex32 = v
                .iter()
                .enumerate()
                .map(|(i, x)| Complex32::from_polar(x - mean, -turn * i as f32))
                .sum();
            // Parte de la potencia que está en ese tono: 1 si es puro.
            2.0 * z.norm_sqr() / (count * power + 1e-9) > 0.5 && power > 0.1 * count
        });
        if heard.is_some() && heard == self.tone.0 {
            self.tone.1 += 1;
        } else {
            self.tone = (heard, 1);
        }
        if self.tone.1 != TONE_RUN {
            return;
        }
        match self.tone.0 {
            Some(0 | 1) => {
                self.finish(events);
                // El tono pasa tanto tiempo en blanco como en negro: el medio dice cuánto se erró
                // la sintonía.
                self.shift = (mean * SWING).clamp(-MAX_SHIFT, MAX_SHIFT);
                self.state = State::Phasing {
                    since: self.end(),
                    speed: 120,
                    marks: Vec::new(),
                    misses: 0,
                };
            }
            Some(2) => self.finish(events),
            _ => {}
        }
    }

    /// Sin imagen: busca renglones de ajuste, o una imagen empezada.
    fn look(&mut self, events: &mut Vec<Event>) {
        let now = self.check_at;
        let mark = self.mark(now);
        let toned = matches!(self.tone.0, Some(0 | 1));
        match (&mut self.state, mark) {
            (
                State::Phasing {
                    speed,
                    marks,
                    misses,
                    ..
                },
                Some((s, at)),
            ) => {
                if *speed != s {
                    marks.clear();
                }
                *speed = s;
                // La misma marca se ve en varias miradas.
                if marks.last().is_none_or(|m| at - m > period_of(s) / 2.0) {
                    marks.push(at);
                }
                *misses = 0;
            }
            (
                State::Phasing {
                    since,
                    speed,
                    marks,
                    misses,
                },
                None,
            ) => {
                if toned && marks.is_empty() {
                    *since = now;
                    return;
                }
                *misses += 1;
                let speed = *speed;
                let period = period_of(speed);
                if let Some(&last) = marks.last() {
                    // Los renglones de ajuste se acabaron: la imagen empieza en el que sigue.
                    if *misses >= 2 {
                        let period = steady(marks, period);
                        self.begin(speed, last + period, period, events);
                    }
                } else if now - *since > 10 * RATE {
                    self.begin(speed, now as f64, period, events);
                }
            }
            (State::Idle, Some((speed, at))) => {
                self.state = State::Phasing {
                    since: now,
                    speed,
                    marks: vec![at],
                    misses: 0,
                };
            }
            (State::Idle, None) => {
                if toned || !self.repeats(now) {
                    self.alike = 0;
                    return;
                }
                self.alike += 1;
                if self.alike >= ALIKE {
                    let period = period_of(120);
                    let first = now as f64 - ALIKE as f64 * period;
                    self.shift = 0.0;
                    self.begin(120, first, period, events);
                }
            }
            (State::Image(_), _) => {}
        }
    }

    fn begin(&mut self, speed: usize, next: f64, period: f64, events: &mut Vec<Event>) {
        self.alike = 0;
        self.state = State::Image(Image {
            speed,
            next,
            period,
            gray: Vec::new(),
            lines: 0,
            lost: 0,
        });
        events.push(Event::Start { speed });
        self.lines(events);
    }

    /// Un renglón de ajuste es negro con una marca blanca del 5 % (o al revés). Si los últimos son
    /// así, devuelve la velocidad y el lugar de la marca del último.
    fn mark(&mut self, now: usize) -> Option<(usize, f64)> {
        for speed in SPEEDS {
            let period = 60 * RATE / speed;
            let Some(from) = now.checked_sub(4 * period).filter(|&f| f >= self.base) else {
                continue;
            };
            let step = period as f64 / BINS as f64;
            // Los cuatro renglones, uno encima del otro.
            let mut profile = [Complex32::default(); BINS];
            for line in 0..4 {
                for (i, p) in profile.iter_mut().enumerate() {
                    let a = (from + line * period) as f64 + i as f64 * step;
                    let z = self.sum(a, a + step);
                    *p += z / (z.norm() + 1e-12);
                }
            }
            let v = profile.map(level);
            let mut sorted = v;
            sorted.sort_by(f32::total_cmp);
            let base = sorted[BINS / 2];
            let (low, high) = (sorted[1], sorted[BINS - 2]);
            let peak = if high - base > base - low { high } else { low };
            if !(1.2..2.6).contains(&(peak - base).abs()) {
                continue;
            }
            // Cuánto de cada parte es marca, de 0 a 1.
            let part = v.map(|x| ((x - base) / (peak - base)).clamp(0.0, 1.0));
            let on = |i: usize| part[i % BINS] > 0.5;
            let count = (0..BINS).filter(|&i| on(i)).count();
            let edges = (0..BINS).filter(|&i| on(i) != on(i + 1)).count();
            let gray = part.iter().filter(|p| (0.2..0.8).contains(*p)).count();
            if !(2..=9).contains(&count) || edges != 2 || gray > 4 {
                continue;
            }
            let start = (0..BINS).find(|&i| !on(i) && on(i + 1))? + 1;
            // El centro de la marca, pesando cada muestra de los cuatro renglones.
            let near = 0.06 * period as f64;
            let center = from as f64 + (start as f64 + count as f64 / 2.0) * step;
            let (mut sum, mut weight) = (0.0, 0.0);
            for line in 0..4 {
                let c = center + (line * period) as f64;
                let mut t = c - near;
                while t < c + near && c + near < now as f64 {
                    let x = level(self.sum(t, t + 12.0));
                    let w = f64::from(((x - base) / (peak - base)).clamp(0.0, 1.0));
                    sum += w * (t + 6.0 - c);
                    weight += w;
                    t += 12.0;
                }
            }
            self.shift = ((peak + base) / 2.0 * SWING).clamp(-MAX_SHIFT, MAX_SHIFT);
            let mut at = center + sum / weight.max(1e-9) + (3 * period) as f64;
            if at > now as f64 {
                at -= period as f64;
            }
            return Some((speed, at));
        }
        None
    }

    /// Si el último medio segundo se parece al anterior, y es una imagen.
    fn repeats(&self, now: usize) -> bool {
        let period = RATE / 2;
        let Some(from) = now.checked_sub(2 * period).filter(|&f| f >= self.base) else {
            return false;
        };
        let step = period as f64 / BINS as f64;
        let line = |k: usize| -> [f32; BINS] {
            std::array::from_fn(|i| {
                let a = (from + k * period) as f64 + i as f64 * step;
                level(self.sum(a, a + step))
            })
        };
        let (a, b) = (line(0), line(1));
        let mean = |v: &[f32; BINS]| v.iter().sum::<f32>() / BINS as f32;
        let (ma, mb) = (mean(&a), mean(&b));
        let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
        for (x, y) in a.iter().zip(&b) {
            let (x, y) = (x - ma, y - mb);
            ab += x * y;
            aa += x * x;
            bb += y * y;
        }
        // Una portadora quieta también se repite, pero no tiene dibujo.
        let drawn = aa.min(bb) > 0.03 * BINS as f32;
        let inside = b.iter().filter(|x| x.abs() < 1.4).count() > BINS * 9 / 10;
        drawn && inside && ab > 0.6 * (aa * bb).sqrt() && self.clean(from as f64, now as f64)
    }

    /// Si hay señal: el fax tiene siempre la misma fuerza, y la del ruido salta todo el tiempo.
    fn clean(&self, from: f64, to: f64) -> bool {
        let a = (from.round() as usize).saturating_sub(self.base);
        let b = (to.round() as usize)
            .saturating_sub(self.base)
            .min(self.turns.len());
        let (mut mean, mut power) = (0.0, 0.0);
        for t in &self.turns[a.min(b)..b] {
            let p = t.norm();
            mean += p.sqrt();
            power += p;
        }
        // 1 si no cambia; 0,79 si es ruido.
        let count = (b - a.min(b)) as f32;
        mean * mean > 0.88 * count * power && power > 0.0
    }

    /// Dibuja los renglones que ya llegaron enteros.
    fn lines(&mut self, events: &mut Vec<Event>) {
        loop {
            let State::Image(image) = &self.state else {
                return;
            };
            let (start, period) = (image.next, image.period);
            if start + period + 2.0 > self.end() as f64 {
                return;
            }
            let step = period / WIDTH as f64;
            let row: Vec<u8> = (0..WIDTH)
                .map(|x| {
                    let a = start + x as f64 * step;
                    let v = level(self.sum(a, a + step)) - self.shift / SWING;
                    (127.5 + 127.5 * v).clamp(0.0, 255.0) as u8
                })
                .collect();
            let good = self.clean(start, start + period);
            let State::Image(image) = &mut self.state else {
                return;
            };
            image.lost = if good { 0 } else { image.lost + 1 };
            image.gray.extend(&row);
            image.lines += 1;
            image.next += period;
            // En vivo, cada dos renglones uno.
            if image.lines.is_multiple_of(2) {
                let last = &image.gray[image.gray.len() - 2 * WIDTH..];
                let gray = (0..LIVE)
                    .map(|x| {
                        let four = [2 * x, 2 * x + 1, WIDTH + 2 * x, WIDTH + 2 * x + 1];
                        (four.iter().map(|&i| u32::from(last[i])).sum::<u32>() / 4) as u8
                    })
                    .collect();
                events.push(Event::Row {
                    y: image.lines / 2 - 1,
                    gray,
                });
            }
            if image.lost >= LOST || image.lines >= MAX_LINES {
                self.finish(events);
            }
        }
    }

    /// Cierra la imagen en curso, si hay.
    pub fn finish(&mut self, events: &mut Vec<Event>) {
        let State::Image(mut image) = std::mem::replace(&mut self.state, State::Idle) else {
            return;
        };
        self.check_at = self.end();
        self.alike = 0;
        // Sobran el tono, que tarda en reconocerse, y el ruido del final.
        let extra = if self.tone.0.is_some() {
            (self.tone.1 * TONE_LEN) as f64 / image.period
        } else {
            image.lost as f64
        };
        image.lines -= (extra.ceil() as usize).min(image.lines);
        image.gray.truncate(image.lines * WIDTH);
        events.push(Event::End {
            speed: image.speed,
            gray: image.gray,
            height: image.lines,
        });
    }

    pub fn reset(&mut self, events: &mut Vec<Event>) {
        self.finish(events);
        self.state = State::Idle;
        self.tone = (None, 0);
        self.alike = 0;
    }
}

/// Duración real de un renglón, según las marcas: los relojes nunca coinciden del todo.
fn steady(marks: &[f64], period: f64) -> f64 {
    if marks.len() < 20 {
        return period;
    }
    let points: Vec<(f64, f64)> = marks
        .iter()
        .map(|m| (((m - marks[0]) / period).round(), m - marks[0]))
        .collect();
    let n = points.len() as f64;
    let (mx, my) = points
        .iter()
        .fold((0.0, 0.0), |s, p| (s.0 + p.0 / n, s.1 + p.1 / n));
    let (xx, xy) = points.iter().fold((0.0, 0.0), |s, p| {
        (s.0 + (p.0 - mx).powi(2), s.1 + (p.0 - mx) * (p.1 - my))
    });
    let slope = xy / xx;
    if (slope / period - 1.0).abs() < 3e-4 {
        slope
    } else {
        period
    }
}

/// El modo fax de un oyente.
pub struct FaxDecoder {
    inner: Fax,
    tx: mpsc::Sender<DspOutput>,
    store: Arc<ImageStore>,
    dial: u64,
    /// Número de la imagen en curso, para que la web no mezcle renglones de dos.
    id: u16,
}

impl FaxDecoder {
    pub fn new(ctx: &super::Context) -> Self {
        Self {
            inner: Fax::default(),
            tx: ctx.tx.clone(),
            store: ctx.images.clone(),
            dial: 0,
            id: 0,
        }
    }

    fn emit(&mut self, events: Vec<Event>) {
        let rgb = |gray: &[u8]| gray.iter().flat_map(|&g| [g; 3]).collect::<Vec<u8>>();
        for e in events {
            let out = match e {
                Event::Start { speed } => {
                    self.id = self.id.wrapping_add(1);
                    DspOutput::ImageStart {
                        mode: DigitalMode::Fax,
                        id: self.id,
                        format: name(speed),
                        width: LIVE,
                        // No se sabe hasta que termina.
                        height: 0,
                    }
                }
                Event::Row { y, gray } => DspOutput::ImageRows {
                    id: self.id,
                    y: y as u16,
                    rgb: rgb(&gray),
                },
                Event::End {
                    speed,
                    gray,
                    height,
                } => {
                    let (tx, store, id) = (self.tx.clone(), self.store.clone(), self.id);
                    let info = new_info(super::wsjt::now_ms(), self.dial, name(speed));
                    // Comprimir y escribir tarda: aparte, para no trabar el audio.
                    std::thread::spawn(move || {
                        let image = (height >= MIN_LINES)
                            .then(|| store.save(info, &rgb(&gray), WIDTH, height))
                            .and_then(|r| {
                                r.map_err(|e| tracing::warn!("no se guardó el fax: {e}"))
                                    .ok()
                            });
                        let _ = tx.blocking_send(DspOutput::ImageEnd {
                            mode: DigitalMode::Fax,
                            id,
                            image,
                        });
                    });
                    continue;
                }
            };
            let _ = self.tx.try_send(out);
        }
    }

    fn stop(&mut self) {
        let mut events = Vec::new();
        self.inner.reset(&mut events);
        self.emit(events);
    }
}

fn name(speed: usize) -> &'static str {
    match speed {
        60 => "Fax 60",
        90 => "Fax 90",
        240 => "Fax 240",
        _ => "Fax 120",
    }
}

impl Decoder for FaxDecoder {
    fn audio(&mut self, pcm: &[i16], dial: u64) {
        self.dial = dial;
        let audio: Vec<f32> = pcm.iter().map(|&x| f32::from(x) / 32_768.0).collect();
        let mut events = Vec::new();
        self.inner.process(&audio, &mut events);
        self.emit(events);
    }

    fn retune(&mut self) {
        self.stop();
    }
}

impl Drop for FaxDecoder {
    /// Lo que se llegó a recibir se guarda igual.
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::super::fsk::testing::noise;
    use super::*;

    /// Brillo (−1 a 1) de un punto: un degradé, una franja inclinada y un borde a la izquierda.
    fn picture(x: f64, y: usize) -> f32 {
        if x < 0.02 {
            return -1.0;
        }
        if ((x - 0.2 - y as f64 / 400.0) % 1.0).abs() < 0.05 {
            return 1.0;
        }
        (x * 1.6 - 0.8) as f32
    }

    /// Transmisión completa. `clock`: cuánto más lento va el reloj del transmisor.
    fn send(lines: usize, clock: f64, shift: f32, only_picture: bool) -> Vec<f32> {
        let mut levels: Vec<f32> = Vec::new();
        let rate = RATE as f64 * (1.0 + clock);
        let tone = |f: f64, s: f64, out: &mut Vec<f32>| {
            let n = (s * rate) as usize;
            out.extend((0..n).map(|i| {
                if (i as f64 / rate * f).fract() < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }));
        };
        if !only_picture {
            tone(300.0, 5.0, &mut levels);
            // La marca queda a caballo del comienzo del renglón.
            levels.extend((0..(30.0 * rate) as usize).map(|i| {
                let x = (i as f64 / rate * 2.0).fract();
                if (0.025..0.975).contains(&x) {
                    -1.0
                } else {
                    1.0
                }
            }));
        }
        let n = (lines as f64 * rate / 2.0) as usize;
        levels.extend((0..n).map(|i| {
            let t = i as f64 / rate * 2.0;
            picture(t.fract(), t as usize)
        }));
        if !only_picture {
            tone(450.0, 5.0, &mut levels);
            levels.extend(vec![-1.0; 2 * RATE]);
        }
        let mut phase = 0.0;
        levels
            .iter()
            .map(|v| {
                phase = (phase + TAU * (MIDDLE + shift + SWING * v) / RATE as f32) % TAU;
                0.2 * phase.sin()
            })
            .collect()
    }

    fn receive(audio: &[f32]) -> Vec<Event> {
        let mut fax = Fax::default();
        let mut events = Vec::new();
        for c in audio.chunks(1_000) {
            fax.process(c, &mut events);
            assert!(fax.turns.len() < 20 * RATE);
        }
        events
    }

    fn ends(events: &[Event]) -> Vec<(&[u8], usize)> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::End { gray, height, .. } => Some((gray.as_slice(), *height)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn whole_transmission() {
        for (clock, shift, level) in [(0.0, 0.0, 0.02), (60e-6, 70.0, 0.05)] {
            let mut x = noise(RATE * 3, level);
            x.extend(send(200, clock, shift, false));
            let n = noise(x.len(), level);
            x.iter_mut().zip(n).for_each(|(x, n)| *x += n);
            let events = receive(&x);
            let ends = ends(&events);
            assert_eq!(ends.len(), 1);
            let (gray, height) = ends[0];
            assert!((190..=204).contains(&height), "{height}");
            // Cada punto tiene que tener el brillo que se mandó, del primer renglón al último.
            let (mut wrong, mut count) = (0, 0);
            for y in (5..185).step_by(5) {
                for x in (0..WIDTH).step_by(9) {
                    let at = (x as f64 + 0.5) / WIDTH as f64;
                    // Lejos de los bordes del dibujo.
                    let flat = [-0.006, 0.006].map(|d| picture((at + d).clamp(0.0, 1.0), y));
                    if (flat[0] - flat[1]).abs() > 0.1 {
                        continue;
                    }
                    let want = 127.5 + 127.5 * picture(at, y);
                    count += 1;
                    let got = f32::from(gray[y * WIDTH + x]);
                    wrong += usize::from((got - want).abs() > 60.0);
                }
            }
            assert!(wrong * 50 < count, "{wrong} de {count}");
            let rows = events
                .iter()
                .filter(|e| matches!(e, Event::Row { gray, .. } if gray.len() == LIVE))
                .count();
            assert!(rows >= height / 2);
        }
    }

    #[test]
    fn joins_in_the_middle_and_notices_the_end() {
        let mut x = send(150, 0.0, 0.0, true);
        x.extend(vec![0.0; 30 * RATE]);
        let n = noise(x.len(), 0.03);
        x.iter_mut().zip(n).for_each(|(x, n)| *x += n);
        let events = receive(&x);
        let ends = ends(&events);
        assert_eq!(ends.len(), 1);
        assert!((140..=155).contains(&ends[0].1), "{}", ends[0].1);
    }

    #[test]
    fn other_sounds_are_not_a_fax() {
        let tone = |f: f32| -> Vec<f32> {
            (0..60 * RATE)
                .map(|i| 0.2 * (TAU * f * i as f32 / RATE as f32).sin())
                .collect()
        };
        let mut keyed = tone(1700.0);
        // Un tono que se corta cada medio segundo, como una baliza.
        for (i, x) in keyed.iter_mut().enumerate() {
            *x *= f32::from(u8::from(i % (RATE / 2) < 600));
        }
        for x in [noise(300 * RATE, 0.2), tone(1900.0), keyed] {
            assert!(receive(&x).is_empty());
        }
    }

    /// `FAX_FILE`: audio de 16 bits a 12 kHz, un canal, sin encabezado. Deja un PNG al lado.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let path = std::env::var("FAX_FILE").unwrap();
        let raw = std::fs::read(&path).unwrap();
        let x: Vec<f32> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / 32_768.0)
            .collect();
        let mut fax = Fax::default();
        let mut events = Vec::new();
        let began = std::time::Instant::now();
        for (i, c) in x.chunks(6_000).enumerate() {
            let n = events.len();
            fax.process(c, &mut events);
            for e in &events[n..] {
                match e {
                    Event::Start { speed } => println!("{} s: empieza ({speed})", i / 2),
                    Event::End { height, .. } => println!("{} s: termina, {height}", i / 2),
                    Event::Row { .. } => {}
                }
            }
        }
        fax.finish(&mut events);
        let took = began.elapsed();
        println!("{took:?}, {} s, corrida {} Hz", x.len() / RATE, fax.shift);
        for (i, (gray, height)) in ends(&events).into_iter().enumerate() {
            let rgb: Vec<u8> = gray.iter().flat_map(|&g| [g; 3]).collect();
            let png = super::super::images::png(&rgb, WIDTH, height).unwrap();
            std::fs::write(format!("{path}.{i}.png"), png).unwrap();
        }
    }
}
