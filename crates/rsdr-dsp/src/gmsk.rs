//! Ráfagas GMSK de AIS (9600 baudios), con detección coherente.
//!
//! Cada ráfaga empieza con 24 bits alternados y una bandera, siempre iguales: con eso se la ubica
//! y se mide su frecuencia. Después se la lee entera de una vez, siguiendo la fase con las muestras
//! de antes y de después de cada bit. Rinde varios dB más que un discriminador de FM, que es la
//! diferencia entre leer o no los barcos lejanos. Si así no sale una trama válida (la fase cambia
//! por el camino, o el transmisor no es preciso), se vuelve a leer como FM.

use crate::Complex32;
use crate::fir::lowpass;
use rustfft::{Fft, FftPlanner};
use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

const BAUD: f64 = 9600.0;
/// Producto ancho de banda × tiempo del filtro gaussiano del transmisor.
const BT: f32 = 0.4;
/// Bits del comienzo que se buscan: los últimos 16 alternados y la bandera.
const SYNC: usize = 24;
/// La transmisión más larga (5 turnos de 256 bits).
const MAX_BITS: usize = 1280;
/// Parecido mínimo con el comienzo esperado (0 a 1). Con ruido solo se pasa unas pocas veces por
/// segundo, y a esas las descarta el código de control de la trama.
const SIMILAR: f32 = 0.6;

pub struct BurstDemod {
    /// Muestras por bit.
    spb: f64,
    /// Filtro de canal: deja pasar la señal aunque esté corrida.
    taps: Vec<f32>,
    /// Filtro de la frecuencia, para la lectura no coherente.
    smooth: Vec<f32>,
    /// Filtro adaptado al pulso, para cada fracción de muestra.
    pulses: Vec<Vec<f32>>,
    input: VecDeque<Complex32>,
    /// Señal del canal que todavía hace falta.
    line: Vec<Complex32>,
    /// Desde dónde falta buscar comienzos.
    pos: usize,
    /// Giro entre bits vecinos en los comienzos posibles.
    syncs: [Vec<Complex32>; 4],
    fft: Arc<dyn Fft<f32>>,
}

impl BurstDemod {
    /// `rate`: unos 48 kHz, con la señal centrada en el canal.
    pub fn new(rate: f64) -> Self {
        let spb = rate / BAUD;
        let taps = lowpass(31, (6_500.0 / rate) as f32);
        let mut demod = Self {
            spb,
            input: VecDeque::from(vec![Complex32::default(); taps.len()]),
            taps,
            smooth: lowpass(21, (5_500.0 / rate) as f32),
            pulses: (0..PHASES)
                .map(|k| pulse(spb as f32, k as f32 / PHASES as f32))
                .collect(),
            line: Vec::new(),
            pos: 0,
            syncs: Default::default(),
            fft: FftPlanner::new().plan_fft_forward(FFT),
        };
        // Los bits alternados pueden terminar en 0 o en 1, y el nivel inicial es cualquiera.
        for (i, sync) in [(true, false), (true, true), (false, false), (false, true)]
            .into_iter()
            .enumerate()
        {
            demod.syncs[i] = demod.template(sync.0, sync.1);
        }
        demod
    }

    /// El comienzo esperado, pasado por el mismo filtro que la señal.
    fn template(&self, ends_in_one: bool, inverted: bool) -> Vec<Complex32> {
        const EXTRA: usize = 8;
        let mut bits: Vec<bool> = (0..SYNC - 8 + EXTRA)
            .map(|i| (i % 2 == 1) == ends_in_one)
            .collect();
        bits.extend([false, true, true, true, true, true, true, false]);
        bits.extend([true, false, true, false]);
        let signal = modulate(&bits, self.spb * BAUD, inverted);
        let filtered = |at: usize| -> Complex32 {
            let start = at - self.taps.len() / 2;
            let part = &signal[start..start + self.taps.len()];
            part.iter().zip(&self.taps).map(|(x, t)| x * t).sum()
        };
        // `modulate` termina cada bit en un múltiplo de `spb`.
        let end = |i: usize| filtered(((EXTRA + i) as f64 * self.spb).round() as usize);
        (0..SYNC)
            .map(|i| unit(end(i + 1) * end(i).conj()))
            .collect()
    }

    /// Le da a `accept` los bits (ya sin NRZI) que siguen a cada bandera inicial. De una misma
    /// ráfaga puede dar varias lecturas, hasta que `accept` dice que una es buena. Después del
    /// final del mensaje hay ruido: quien llama busca la bandera de cierre.
    pub fn process(&mut self, iq: &[Complex32], mut accept: impl FnMut(&[bool]) -> bool) {
        for &x in iq {
            self.input.pop_front();
            self.input.push_back(x);
            let y = self.input.iter().zip(&self.taps).map(|(x, t)| x * t).sum();
            self.line.push(y);
        }
        let need = ((SYNC + MAX_BITS + 2) as f64 * self.spb) as usize + 4;
        while self.pos + need < self.line.len() {
            match self.search(self.pos) {
                Some((at, next)) => {
                    // La lectura por fase aguanta más ruido; la otra, los transmisores que no
                    // giran justo un cuarto de vuelta por bit.
                    let _ = AROUND.iter().any(|&n| accept(&self.read_phase(at, n)))
                        || self.read_freq(at, &mut accept);
                    self.pos = next;
                }
                None => self.pos += 1,
            }
        }
        // Se limpia cada tanto, para no correr todo en cada bloque.
        const MARGIN: usize = 32;
        if self.pos > 20_000 {
            self.line.drain(..self.pos - MARGIN);
            self.pos = MARGIN;
        }
    }

    /// Cuánto se parece lo que hay desde `at` a un comienzo (0 a 1), y su corrimiento de
    /// frecuencia en radianes por bit.
    fn similar(&self, at: usize) -> (f32, f32) {
        let mut turns = [Complex32::default(); SYNC];
        let sample = |i: usize| self.line[at + (i as f64 * self.spb).round() as usize];
        for (i, z) in turns.iter_mut().enumerate() {
            *z = unit(sample(i + 1) * sample(i).conj());
        }
        self.syncs
            .iter()
            .map(|sync| {
                let sum: Complex32 = turns.iter().zip(sync).map(|(z, s)| z * s.conj()).sum();
                let own: f32 = sync.iter().map(|s| s.norm_sqr()).sum();
                (sum.norm() / (SYNC as f32 * own).sqrt(), sum.arg())
            })
            .fold((0.0, 0.0), |a, b| if b.0 > a.0 { b } else { a })
    }

    /// Si en `at` empieza a parecerse, busca el mejor punto. Devuelve dónde y desde dónde seguir.
    fn search(&self, at: usize) -> Option<(Start, usize)> {
        let first = self.similar(at).0;
        if first < SIMILAR {
            return None;
        }
        // Los bits alternados también se parecen a sí mismos corridos: gana el mejor parecido.
        let near = (10.0 * self.spb) as usize;
        let scores: Vec<(f32, f32)> = (at..at + near).map(|i| self.similar(i)).collect();
        let best = (0..near - 1).max_by(|&a, &b| scores[a].0.total_cmp(&scores[b].0))?;
        // Entre muestra y muestra, el máximo de la parábola.
        let before = best.checked_sub(1).map_or(first, |i| scores[i].0);
        let (peak, after) = (scores[best].0, scores[best + 1].0);
        let bend = before - 2.0 * peak + after;
        let shift = if bend < -1e-6 {
            (0.5 * (before - after) / bend).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let start = Start {
            at: (at + best) as f64 + shift as f64,
            freq: scores[best].1,
        };
        Some((start, at + best + self.spb as usize))
    }

    /// Lectura coherente. `around`: bits a cada lado con los que se sigue la fase.
    fn read_phase(&self, start: Start, around: usize) -> Vec<bool> {
        // Un valor por bit. Sacando el cuarto de vuelta fijo de cada uno, quedan todos sobre una
        // recta (dos sentidos), que gira despacio según la frecuencia y la fase.
        let count = SYNC + MAX_BITS;
        let mut bits: Vec<Complex32> = (0..=count)
            .map(|i| {
                let turn = -(PI / 2.0) * (i % 4) as f32;
                self.at(start.at + i as f64 * self.spb, start) * Complex32::from_polar(1.0, turn)
            })
            .collect();
        let rest = self.fine_freq(&bits[..SHORTEST]);
        for (i, b) in bits.iter_mut().enumerate() {
            *b *= Complex32::from_polar(1.0, -rest * i as f32);
        }
        // Al elevar al cuadrado los dos sentidos se juntan: el promedio de los vecinos da la fase.
        let squares: Vec<Complex32> = bits.iter().map(square).collect();
        let mut sum: Complex32 = squares[..around].iter().sum();
        let mut angle = 0.0;
        let mut signs = Vec::with_capacity(bits.len());
        for i in 0..bits.len() {
            if let Some(s) = squares.get(i + around) {
                sum += s;
            }
            if i > around {
                sum -= squares[i - around - 1];
            }
            // La media vuelta que no se puede distinguir se resuelve por continuidad.
            let half = 0.5 * sum.arg();
            angle = half + PI * ((angle - half) / PI).round();
            let v = bits[i] * Complex32::from_polar(1.0, -angle);
            signs.push(v.re > 0.0);
        }
        // Cada signo acumula los niveles, y el NRZI compara cada nivel con el anterior: queda la
        // comparación con el signo de dos bits antes.
        (SYNC + 1..signs.len())
            .map(|i| signs[i] == signs[i - 2])
            .collect()
    }

    /// Lectura por frecuencia: en cada bit, si está arriba o abajo del centro. Como el centro y
    /// el momento exactos dependen del transmisor, prueba unos cuantos.
    fn read_freq(&self, start: Start, accept: &mut impl FnMut(&[bool]) -> bool) -> bool {
        const HZ: f32 = TAU / BAUD as f32;
        let from = start.at as usize;
        let to = (start.at + (SYNC + MAX_BITS + 2) as f64 * self.spb) as usize;
        let center = start.freq / self.spb as f32;
        let turns: Vec<f32> = self.line[from..to.min(self.line.len())]
            .windows(2)
            .map(|w| {
                let t = (w[1] * w[0].conj()).arg() - center;
                // Con mucho corrimiento puede quedar del otro lado de la media vuelta.
                (t - TAU * (t / TAU).round()) * self.spb as f32
            })
            .collect();
        let half = self.smooth.len() / 2;
        let smooth: Vec<f32> = (0..turns.len())
            .map(|i| {
                let near = &turns[i.saturating_sub(half)..(i + half + 1).min(turns.len())];
                near.iter().zip(&self.smooth).map(|(x, t)| x * t).sum()
            })
            .collect();
        // `turns` está media muestra más adelante, y el medio del bit, medio bit.
        let middle = start.at.fract() + 0.5 * self.spb - 0.5;
        for level in [0.0, 300.0, -300.0, 600.0, -600.0] {
            for early in [0.0, -1.0, 1.0] {
                let high = |i: usize| {
                    let at = middle + early * self.spb / 5.0 + i as f64 * self.spb;
                    smooth
                        .get(at.round() as usize)
                        .is_some_and(|&x| x > level * HZ)
                };
                let bits: Vec<bool> = (SYNC..SYNC + MAX_BITS)
                    .map(|i| high(i) == high(i - 1))
                    .collect();
                if accept(&bits) {
                    return true;
                }
            }
        }
        false
    }

    /// Lo que quedó de frecuencia (radianes por bit), mirando todo el mensaje más corto.
    fn fine_freq(&self, bits: &[Complex32]) -> f32 {
        let mut buf = vec![Complex32::default(); FFT];
        buf.iter_mut().zip(bits).for_each(|(o, b)| *o = square(b));
        self.fft.process(&mut buf);
        // El comienzo ya la da con unos ±150 Hz: más lejos sería otra cosa.
        let reach = (2.0 * 200.0 / BAUD * FFT as f64) as isize;
        let power = |k: isize| buf[k.rem_euclid(FFT as isize) as usize].norm();
        let best = (-reach..=reach)
            .max_by(|&a, &b| power(a).total_cmp(&power(b)))
            .unwrap_or(0);
        let (a, b, c) = (power(best - 1), power(best), power(best + 1));
        let shift = 0.5 * (a - c) / (a - 2.0 * b + c).min(-1e-20);
        (best as f32 + shift.clamp(-0.5, 0.5)) * TAU / FFT as f32 / 2.0
    }

    /// La señal en `pos`, centrada según la frecuencia de `start` y con el filtro adaptado.
    fn at(&self, pos: f64, start: Start) -> Complex32 {
        let i = pos.floor();
        let pulse = &self.pulses[((pos - i) * PHASES as f64) as usize];
        let from = i as isize - (pulse.len() / 2) as isize;
        let step = -(start.freq as f64 / self.spb);
        let angle = step * (from as f64 - start.at) % std::f64::consts::TAU;
        let mut turn = Complex32::from_polar(1.0, angle as f32);
        let step = Complex32::from_polar(1.0, step as f32);
        let mut sum = Complex32::default();
        for (t, k) in pulse.iter().zip(from..) {
            if let Some(x) = usize::try_from(k).ok().and_then(|k| self.line.get(k)) {
                sum += x * turn * t;
            }
            turn *= step;
        }
        sum
    }
}

/// Bits que tiene al menos cualquier mensaje, desde los que se buscan al principio.
const SHORTEST: usize = 200;
const FFT: usize = 1024;
/// Bits a cada lado con los que se sigue la fase: muchos para las señales débiles, y pocos para
/// las que cambian de fase por el camino.
const AROUND: [usize; 2] = [24, 6];

/// Solo la dirección. La ganancia automática del receptor puede cambiar varias veces el volumen
/// dentro de una ráfaga, y las partes fuertes no tienen que pesar más.
fn unit(z: Complex32) -> Complex32 {
    z / z.norm().max(1e-20)
}

fn square(z: &Complex32) -> Complex32 {
    let z = unit(*z);
    z * z
}

/// Fracciones de muestra en que se calcula el filtro adaptado.
const PHASES: usize = 16;

#[derive(Clone, Copy)]
struct Start {
    at: f64,
    freq: f32,
}

/// Forma de cada bit en GMSK (primer pulso de Laurent, aproximado): medio coseno de dos bits de
/// largo, redondeado por el filtro gaussiano. Centrado `shift` muestras más adelante.
fn pulse(spb: f32, shift: f32) -> Vec<f32> {
    let half = (1.6 * spb).round() as i32;
    let sigma = (2f32.ln()).sqrt() / (TAU * BT) * spb;
    let cosine = |x: f32| {
        if x.abs() < spb {
            (PI * x / (2.0 * spb)).cos()
        } else {
            0.0
        }
    };
    let mut taps: Vec<f32> = (-half..=half)
        .map(|i| {
            (-40..=40)
                .map(|k| {
                    let u = k as f32 / 10.0;
                    cosine(i as f32 - shift - u * sigma) * (-u * u / 2.0).exp()
                })
                .sum()
        })
        .collect();
    let sum: f32 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= sum);
    taps
}

/// Señal GMSK de estos bits, con NRZI (para armar los comienzos y para las pruebas).
pub fn modulate(bits: &[bool], rate: f64, inverted: bool) -> Vec<Complex32> {
    const STEPS: usize = 8;
    let spb = rate / BAUD * STEPS as f64;
    let mut level = if inverted { -1.0f32 } else { 1.0 };
    let levels: Vec<f32> = bits
        .iter()
        .map(|&b| {
            if !b {
                level = -level;
            }
            level
        })
        .collect();
    let sigma = (2f32.ln()).sqrt() / (TAU * BT) * spb as f32;
    let reach = (3.0 * sigma) as i32;
    let gauss: Vec<f32> = (-reach..=reach)
        .map(|k| (-(k as f32 / sigma).powi(2) / 2.0).exp())
        .collect();
    let total: f32 = gauss.iter().sum();
    let count = (bits.len() as f64 * spb) as i32;
    let mut phase = 0.0f32;
    let mut out = Vec::with_capacity(count as usize / STEPS + 1);
    for i in 0..count {
        if (i as usize).is_multiple_of(STEPS) {
            out.push(Complex32::from_polar(1.0, phase));
        }
        let freq: f32 = gauss
            .iter()
            .zip(-reach..)
            .map(|(g, k)| {
                let at = ((i + k).max(0) as f64 / spb) as usize;
                g * levels[at.min(levels.len() - 1)]
            })
            .sum();
        phase = (phase + freq / total * PI / 2.0 / spb as f32) % TAU;
    }
    out
}
