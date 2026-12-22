//! Lector de telegrafía (CW): código Morse a texto.
//!
//! La señal llega cerca de 700 Hz. Se busca el tono más fuerte, se mide su nivel con un filtro
//! del ancho justo para la velocidad, y las duraciones se separan en puntos y rayas según lo que
//! se viene recibiendo. Hasta conocer la velocidad los signos se guardan, así no se pierde el
//! principio.

use super::text::TextDecoder;
use num_complex::Complex32;
use rsdr_dsp::fir::{FirDecimator, lowpass, taps_for_transition};
use rustfft::{Fft, FftPlanner};
use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::Arc;

/// Muestras por segundo después de decimar.
pub const RATE: f32 = 500.0;
/// Muestras en las que se busca el tono (2 s).
const SEARCH: usize = 1024;
/// Muestras guardadas: al encontrar el tono se decodifica lo que haya en ellas.
const HISTORY: usize = SEARCH + 4 * SEARCH_EVERY;
/// Cada cuánto se busca (0,25 s).
const SEARCH_EVERY: usize = 125;
/// Cuánto se puede errar la sintonía.
const RANGE_HZ: f32 = 80.0;
/// Potencia del tono respecto del ruido en unos 5 Hz para creer que hay señal.
const MIN_TONE: f32 = 5.0;
/// Nivel de los signos de una letra respecto del ruido para mostrarla.
const MIN_CONTRAST: f32 = 3.3;
/// Nivel de un signo respecto del ruido para tenerlo en cuenta; los picos de ruido llegan a 2.
const MIN_MARK: f32 = 2.4;
/// Silencio (s) después del cual se vuelve a empezar.
const LOST_S: f32 = 4.0;
/// Letras dudosas seguidas que se rescatan al llegar una buena. Más que eso era ruido.
const MAX_HELD: usize = 3;
/// Signos que se recuerdan para medir la velocidad.
const MEMORY: usize = 14;

pub struct Cw {
    phase: f32,
    step: f32,
    decimator: FirDecimator,
    station: Station,
}

impl Cw {
    pub fn new(rate: f32, center: f32) -> Self {
        let taps = lowpass(taps_for_transition(100.0 / rate), 150.0 / rate);
        Self {
            phase: 0.0,
            step: -TAU * center / rate,
            decimator: FirDecimator::new(taps, (rate / RATE).round() as usize),
            station: Station::new(search_fft(), RANGE_HZ),
        }
    }
}

impl TextDecoder for Cw {
    fn process(&mut self, audio: &[f32], out: &mut String) {
        let mixed: Vec<Complex32> = audio
            .iter()
            .map(|&x| {
                self.phase = (self.phase + self.step) % TAU;
                Complex32::from_polar(x, self.phase)
            })
            .collect();
        let mut base = Vec::new();
        self.decimator.process(&mixed, &mut base);
        for x in base {
            self.station.push(x, out);
        }
    }

    fn reset(&mut self) {
        self.station.reset();
    }
}

/// La FFT con la que se busca el tono: la misma sirve para muchas estaciones.
pub fn search_fft() -> Arc<dyn Fft<f32>> {
    FftPlanner::new().plan_fft_forward(SEARCH)
}

/// Una estación cerca de una frecuencia: de la señal centrada ahí, a [`RATE`], a texto.
pub struct Station {
    fft: Arc<dyn Fft<f32>>,
    /// Hasta dónde se la busca, a cada lado (Hz).
    range: f32,
    history: VecDeque<Complex32>,
    since_search: usize,
    /// Tono encontrado en la búsqueda anterior.
    candidate: Option<f32>,
    power: f32,
    signal: Option<Signal>,
}

impl Station {
    pub fn new(fft: Arc<dyn Fft<f32>>, range: f32) -> Self {
        Self {
            fft,
            range,
            history: VecDeque::new(),
            since_search: 0,
            candidate: None,
            power: 0.0,
            signal: None,
        }
    }

    /// Dónde está, si se la oye.
    pub fn freq(&self) -> Option<f32> {
        self.signal.as_ref().map(|s| s.freq)
    }

    /// Potencia del tono en la última búsqueda (0 si no hay nada).
    pub fn power(&self) -> f32 {
        self.power
    }

    pub fn push(&mut self, x: Complex32, out: &mut String) {
        self.history.push_back(x);
        if let Some(signal) = &mut self.signal {
            signal.push(x, out);
            if signal.lost() {
                self.signal = None;
                self.history.clear();
            }
        }
        self.since_search += 1;
        if self.history.len() > HISTORY {
            self.history.pop_front();
        }
        if self.history.len() >= SEARCH && self.since_search >= SEARCH_EVERY {
            self.since_search = 0;
            self.search(out);
        }
    }

    fn reset(&mut self) {
        self.history.clear();
        self.signal = None;
    }

    fn search(&mut self, out: &mut String) {
        let current = self.freq();
        let last = self.history.len() - SEARCH;
        let recent = &self.history.make_contiguous()[last..];
        let Some((freq, power)) = find_tone(&*self.fft, recent, current, self.range) else {
            if self.signal.is_none() {
                self.power = 0.0;
            }
            return;
        };
        self.power = power;
        if let Some(signal) = &mut self.signal {
            // Sigue la deriva; un salto es otra estación.
            if (signal.freq - freq).abs() < 15.0 {
                signal.freq += (freq - signal.freq) * 0.3;
                return;
            }
        }
        // Una estación que recién empieza todavía no deja medir bien el tono.
        let before = self.candidate.replace(freq);
        if before.is_none_or(|b| (b - freq).abs() > 5.0) {
            return;
        }
        let mut signal = Signal::new(freq);
        signal.measure_levels(&self.history);
        for &x in &self.history {
            signal.push(x, out);
        }
        self.signal = Some(signal);
    }
}

/// Frecuencia (Hz) y potencia del tono más fuerte; para dejar el actual, el otro tiene que ser el cuádruple.
fn find_tone(
    fft: &dyn Fft<f32>,
    x: &[Complex32],
    current: Option<f32>,
    range: f32,
) -> Option<(f32, f32)> {
    let n = x.len();
    let mut spectrum: Vec<Complex32> = x
        .iter()
        .enumerate()
        .map(|(i, s)| s * (1.0 - (TAU * i as f32 / n as f32).cos()))
        .collect();
    fft.process(&mut spectrum);
    let bin = RATE / n as f32;
    let limit = (range / bin) as i32;
    let power = |k: i32| spectrum[k.rem_euclid(n as i32) as usize].norm_sqr();
    // La manipulación ensancha el tono: se suman los casilleros vecinos.
    let smooth: Vec<f32> = (-limit..=limit)
        .map(|k| (-5..=5).map(|d| power(k + d)).sum())
        .collect();
    let (best, level) = smooth
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let mut sorted = smooth.clone();
    sorted.sort_by(f32::total_cmp);
    // El cuarto más bajo es ruido aunque haya otra estación cerca.
    if level <= MIN_TONE * sorted[sorted.len() / 4] {
        return None;
    }
    if let Some(f) = current {
        let k = (f / bin).round() as i32 + limit;
        let near = |i: i32| smooth.get(i as usize).copied().unwrap_or(0.0);
        let (k, here) = (k - 10..=k + 10)
            .map(|i| (i, near(i)))
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        if here * 4.0 > level {
            return Some(((k - limit) as f32 * bin, here));
        }
    }
    Some(((best as i32 - limit) as f32 * bin, level))
}

/// Una estación: de muestras a signos.
struct Signal {
    freq: f32,
    phase: f32,
    window: VecDeque<Complex32>,
    taps: Vec<f32>,
    peak: f32,
    floor: f32,
    down: bool,
    /// Muestras desde el último cambio.
    length: usize,
    /// Duración del silencio anterior al signo en curso.
    gap: usize,
    /// Suma del nivel durante el signo en curso.
    level: f32,
    keyer: Keyer,
}

/// Muestras del filtro mientras no se conoce la velocidad: sirve hasta unas 50 palabras por minuto.
const FIRST_FILTER: usize = 24;

impl Signal {
    fn new(freq: f32) -> Self {
        let mut s = Self {
            freq,
            phase: 0.0,
            window: VecDeque::new(),
            taps: Vec::new(),
            peak: 0.0,
            floor: 0.0,
            down: false,
            length: 0,
            gap: 0,
            level: 0.0,
            keyer: Keyer::default(),
        };
        s.set_filter(FIRST_FILTER);
        s
    }

    fn set_filter(&mut self, len: usize) {
        self.taps = (0..len)
            .map(|i| (1.0 - (TAU * (i as f32 + 0.5) / len as f32).cos()) / len as f32)
            .collect();
    }

    /// Nivel de la señal después de otra muestra.
    fn envelope(&mut self, x: Complex32) -> f32 {
        self.phase = (self.phase + TAU * self.freq / RATE) % TAU;
        self.window
            .push_front(x * Complex32::from_polar(1.0, -self.phase));
        self.window.truncate(MAX_FILTER);
        let sum: Complex32 = self.window.iter().zip(&self.taps).map(|(s, t)| s * t).sum();
        sum.norm()
    }

    /// Niveles iniciales de señal y ruido: entre lo más alto y lo más bajo de `history`.
    fn measure_levels(&mut self, history: &VecDeque<Complex32>) {
        let mut levels: Vec<f32> = history.iter().map(|&x| self.envelope(x)).collect();
        self.window.clear();
        levels.sort_by(f32::total_cmp);
        let n = levels.len();
        self.peak = levels[n * 97 / 100];
        // El promedio del ruido es algo menos del doble de su quinto más bajo.
        self.floor = (levels[n / 5] * 1.8).min(self.peak);
    }

    fn push(&mut self, x: Complex32, out: &mut String) {
        let e = self.envelope(x);

        // Nivel de la señal: sube rápido y baja en un par de segundos. El ruido se mide en los
        // silencios.
        let rate = if e > self.peak { 0.15 } else { 0.001 };
        self.peak += (e - self.peak) * rate;
        let middle = (self.peak + self.floor) / 2.0;
        if e < middle {
            self.floor += (e - self.floor) * 0.01;
        }
        let edge = (self.peak - self.floor) * 0.08;
        let down = e > if self.down {
            middle - edge
        } else {
            middle + edge
        };

        self.length += 1;
        if self.down {
            self.level += e;
        }
        if down != self.down {
            self.change(down, out);
        } else if !down {
            self.keyer.end(self.length as f32, out);
            self.fit_filter();
        }
    }

    fn change(&mut self, down: bool, out: &mut String) {
        // Un corte mucho más corto que un punto es ruido: sigue lo anterior.
        let blip = (self.length as f32) < self.keyer.dit.map_or(5.0, |d| d * 0.3);
        self.down = down;
        if down {
            if !blip || self.gap == 0 {
                self.gap = self.length;
                self.length = 0;
                self.level = 0.0;
            }
            return;
        }
        let contrast = self.level / self.length as f32 / (self.floor + 1e-12);
        if blip || contrast < MIN_MARK {
            self.length += self.gap;
            return;
        }
        let mark = Mark {
            gap: self.gap as f32,
            length: self.length as f32,
            contrast,
        };
        self.length = 0;
        self.keyer.mark(mark, out);
    }

    /// Adapta el filtro a la velocidad. Solo en un silencio más largo que el filtro: en medio de
    /// una letra parecería un signo.
    fn fit_filter(&mut self) {
        let Some(dit) = self.keyer.dit else { return };
        let len = ((dit * 1.2) as usize).clamp(12, MAX_FILTER);
        let old = self.taps.len();
        if self.length > len.max(old) && len.abs_diff(old) > old / 8 {
            self.set_filter(len);
        }
    }

    fn lost(&self) -> bool {
        !self.down && self.length as f32 > LOST_S * RATE
    }
}

const MAX_FILTER: usize = 60;

#[derive(Clone, Copy)]
struct Mark {
    /// Silencio anterior, en muestras.
    gap: f32,
    length: f32,
    contrast: f32,
}

/// De signos a letras.
#[derive(Default)]
struct Keyer {
    /// Duración de un punto, en muestras. `None` hasta que se la conoce.
    dit: Option<f32>,
    recent: VecDeque<Mark>,
    /// Signos recibidos sin conocer la velocidad.
    waiting: Vec<Mark>,
    /// Letra en curso: un 1 y después un bit por signo (raya = 1).
    code: u32,
    contrast: f32,
    count: f32,
    /// Últimos silencios entre letras o palabras.
    gaps: VecDeque<f32>,
    started: bool,
    /// Terminó una palabra: va un espacio antes de la próxima letra.
    space: bool,
    /// La letra anterior fue buena y está cerca.
    follows: bool,
    /// Letras dudosas: se muestran cuando llega una buena, o se descartan si la señal se fue.
    held: String,
}

impl Keyer {
    fn mark(&mut self, m: Mark, out: &mut String) {
        self.recent.push_back(m);
        if self.recent.len() > MEMORY {
            self.recent.pop_front();
        }
        let known = self.dit.is_some();
        self.dit = self.measure();
        if known {
            self.element(m, out);
        } else {
            self.waiting.push(m);
            if self.dit.is_some() {
                for m in std::mem::take(&mut self.waiting) {
                    self.element(m, out);
                }
            }
        }
    }

    /// Duración de un punto según los últimos signos.
    fn measure(&self) -> Option<f32> {
        let mut marks: Vec<f32> = self.recent.iter().map(|m| m.length).collect();
        marks.sort_by(f32::total_cmp);
        let n = marks.len();
        // El mayor salto separa los puntos de las rayas, si duran unas tres veces más.
        let groups = |i: usize| (marks[i / 2], marks[(i + n) / 2]);
        let split = (1..n)
            .filter(|&i| marks[i] > marks[i - 1] * 1.5)
            .filter(|&i| (2.0..5.0).contains(&(groups(i).1 / groups(i).0)))
            .max_by(|&a, &b| (marks[a] / marks[a - 1]).total_cmp(&(marks[b] / marks[b - 1])));
        if let Some(i) = split
            && n >= 4
        {
            let (dit, dah) = groups(i);
            return Some((dit + dah / 3.0) / 2.0);
        }
        if self.dit.is_some() || n < 10 {
            return self.dit;
        }
        // Todos iguales: los silencios entre signos duran un punto.
        let mut gaps: Vec<f32> = self.recent.iter().skip(1).map(|m| m.gap).collect();
        gaps.sort_by(f32::total_cmp);
        let (mark, gap) = (marks[n / 2], gaps[gaps.len() / 4]);
        Some(if mark > 2.0 * gap { mark / 3.0 } else { mark })
    }

    fn element(&mut self, m: Mark, out: &mut String) {
        let Some(dit) = self.dit else { return };
        self.end(m.gap, out);
        // El silencio anterior a la primera letra no cuenta.
        if m.gap > 2.0 * dit && self.started {
            self.gaps.push_back(m.gap);
            if self.gaps.len() > MEMORY {
                self.gaps.pop_front();
            }
        }
        self.started = true;
        self.code = self.code.max(1) << 1 | (m.length > 2.0 * dit) as u32;
        // Más signos que cualquier letra: no es Morse.
        self.code = self.code.min(1 << 12);
        self.contrast += m.contrast;
        self.count += 1.0;
    }

    /// Un silencio de `gap` muestras puede cerrar la letra y la palabra.
    fn end(&mut self, gap: f32, out: &mut String) {
        let Some(dit) = self.dit else { return };
        if gap > 2.0 * dit && self.code > 1 {
            self.letter(out);
        }
        if gap > self.word_gap(dit) {
            self.space = true;
        }
        if gap > 10.0 * dit {
            // Lo que venga ahora no tiene relación con lo anterior.
            self.follows = false;
            self.held.clear();
        }
    }

    fn letter(&mut self, out: &mut String) {
        let c = CODES.iter().find(|c| c.0 == self.code);
        let c = c.map_or("_", |c| c.1);
        // Una letra suelta y corta puede ser un pico de ruido; si sigue a una buena, no.
        let need = match self.count as u32 {
            _ if self.follows => 1.0,
            1 => 2.0,
            2 => 1.3,
            _ => 1.0,
        };
        let good = self.contrast >= need * MIN_CONTRAST * self.count;
        (self.code, self.contrast, self.count) = (0, 0.0, 0.0);
        self.follows = good;
        if !good {
            if std::mem::take(&mut self.space) {
                self.held.push(' ');
            }
            self.held.push_str(c);
            return;
        }
        let held = std::mem::take(&mut self.held);
        if held.split_whitespace().map(str::len).sum::<usize>() <= MAX_HELD {
            out.push_str(&held);
        } else {
            self.space = true;
        }
        if std::mem::take(&mut self.space) {
            out.push(' ');
        }
        out.push_str(c);
    }

    /// Silencio que separa palabras. En las prácticas lentas las letras van rápido pero muy
    /// separadas, así que depende de lo que se viene dejando entre ellas.
    fn word_gap(&self, dit: f32) -> f32 {
        let mut gaps: Vec<f32> = self.gaps.iter().copied().collect();
        gaps.sort_by(f32::total_cmp);
        let normal = 4.5 * dit;
        if gaps.len() < 4 {
            return normal;
        }
        normal.max(gaps[gaps.len() / 4] * 1.6)
    }
}

/// Código (un 1 y después un bit por signo, raya = 1) y texto.
#[rustfmt::skip]
const CODES: [(u32, &str); 55] = [
    (0b101, "A"), (0b11000, "B"), (0b11010, "C"), (0b1100, "D"), (0b10, "E"),
    (0b10010, "F"), (0b1110, "G"), (0b10000, "H"), (0b100, "I"), (0b10111, "J"),
    (0b1101, "K"), (0b10100, "L"), (0b111, "M"), (0b110, "N"), (0b1111, "O"),
    (0b10110, "P"), (0b11101, "Q"), (0b1010, "R"), (0b1000, "S"), (0b11, "T"),
    (0b1001, "U"), (0b10001, "V"), (0b1011, "W"), (0b11001, "X"), (0b11011, "Y"),
    (0b11100, "Z"),
    (0b111111, "0"), (0b101111, "1"), (0b100111, "2"), (0b100011, "3"), (0b100001, "4"),
    (0b100000, "5"), (0b110000, "6"), (0b111000, "7"), (0b111100, "8"), (0b111110, "9"),
    (0b1010101, "."), (0b1110011, ","), (0b1001100, "?"), (0b110010, "/"), (0b110001, "="),
    (0b101010, "+"), (0b1100001, "-"), (0b110110, "("), (0b1101101, ")"), (0b1111000, ":"),
    (0b1101010, ";"), (0b1011110, "'"), (0b1010010, "\""), (0b1011010, "@"), (0b1101011, "!"),
    // Señales de servicio y la eñe.
    (0b1000101, "<SK>"), (0b101000, "<AS>"), (0b111011, "Ñ"), (0b10001011, "$"),
];

#[cfg(test)]
pub(super) mod tests {
    use super::super::text::testing::{RATE, noise, run};
    use super::*;

    const TEXT: &str = "CQ CQ DE LU1ABC LU1ABC PSE K 599 = PUERTO MADRYN, 73 <SK>";

    /// Transmisor con flancos de 5 ms; `jitter` desparrama las duraciones, como a mano.
    pub fn modulate(text: &str, freq: f32, wpm: f32, jitter: f32) -> Vec<f32> {
        let dit = 1.2 / wpm;
        let mut rnd = noise(jitter);
        let mut keys: Vec<(bool, f32)> = vec![(false, 0.5)];
        for word in text.split_whitespace() {
            let letters: Vec<&str> = if word.starts_with('<') {
                vec![word]
            } else {
                word.split("").filter(|s| !s.is_empty()).collect()
            };
            for l in letters {
                let code = CODES.iter().find(|c| c.1 == l).unwrap().0;
                for i in (0..31 - code.leading_zeros()).rev() {
                    let len = if code >> i & 1 == 1 { 3.0 } else { 1.0 };
                    keys.push((true, dit * (len + rnd().clamp(-0.4, 0.4))));
                    keys.push((false, dit * (1.0 + rnd().clamp(-0.4, 0.4))));
                }
                keys.push((false, 2.0 * dit));
            }
            keys.push((false, 4.0 * dit));
        }
        keys.push((false, 2.0));
        let mut out = Vec::new();
        let mut level = 0.0f32;
        for (down, len) in keys {
            for _ in 0..(len * RATE) as usize {
                let edge = 1.0 / (0.005 * RATE);
                level = (level + if down { edge } else { -edge }).clamp(0.0, 1.0);
                let turn = (freq as f64 * out.len() as f64 / RATE as f64 % 1.0) as f32;
                out.push(level * 0.3 * (TAU * turn).sin());
            }
        }
        out
    }

    fn with_noise(audio: Vec<f32>, sigma: f32) -> Vec<f32> {
        let mut n = noise(sigma);
        audio.into_iter().map(|x| x + n()).collect()
    }

    fn decode(audio: &[f32]) -> String {
        run(&mut Cw::new(RATE, 700.0), audio).trim().to_string()
    }

    #[test]
    fn codes_are_unique() {
        for (i, c) in CODES.iter().enumerate() {
            assert!(CODES[..i].iter().all(|o| o.0 != c.0 && o.1 != c.1), "{c:?}");
        }
    }

    #[test]
    fn decodes_any_speed_and_mistuning() {
        for (wpm, off) in [
            (8.0, 0.0),
            (13.0, -60.0),
            (20.0, 25.0),
            (30.0, 60.0),
            (45.0, -10.0),
        ] {
            let audio = with_noise(modulate(TEXT, 700.0 + off, wpm, 0.0), 0.02);
            assert_eq!(decode(&audio), TEXT, "{wpm} ppm, {off} Hz");
        }
    }

    #[test]
    fn tolerates_noise() {
        // SNR de unos −4 dB en 2,5 kHz.
        let audio = with_noise(modulate(TEXT, 715.0, 18.0, 0.0), 0.5);
        assert_eq!(decode(&audio), TEXT);
    }

    #[test]
    fn tolerates_hand_keying() {
        let audio = with_noise(modulate(TEXT, 690.0, 16.0, 0.12), 0.1);
        assert_eq!(decode(&audio), TEXT);
    }

    #[test]
    fn follows_the_next_station() {
        let mut audio = modulate(TEXT, 700.0, 30.0, 0.0);
        audio.extend(vec![0.0; RATE as usize * 4]);
        audio.extend(modulate(TEXT, 730.0, 12.0, 0.0));
        assert_eq!(decode(&with_noise(audio, 0.05)), [TEXT; 2].join(" "));
    }

    /// En las pausas el AGC sube el ruido; no tiene que parecer telegrafía.
    #[test]
    fn copes_with_agc_in_pauses() {
        let mut audio = Vec::new();
        for _ in 0..3 {
            audio.extend(modulate(TEXT, 710.0, 22.0, 0.0));
            audio.extend(vec![0.0; RATE as usize * 6]);
        }
        let mut audio = with_noise(audio, 0.05);
        let mut agc = rsdr_dsp::agc::Agc::new(RATE);
        agc.set_slow(true);
        agc.process_in_place(&mut audio);
        assert_eq!(decode(&audio), [TEXT; 3].join(" "));
    }

    #[test]
    fn stays_quiet_on_noise_and_carriers() {
        let text = decode(&with_noise(vec![0.0; RATE as usize * 60], 0.3));
        assert!(text.len() <= 3, "{text:?}");
        let carrier: Vec<f32> = (0..RATE as usize * 10)
            .map(|i| (TAU * (705 * i % RATE as usize) as f32 / RATE).sin() * 0.3)
            .collect();
        assert_eq!(decode(&with_noise(carrier, 0.05)).trim(), "");
    }
}
