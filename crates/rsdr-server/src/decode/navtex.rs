//! NAVTEX y demás transmisiones SITOR-B: avisos a los barcos, con corrección de errores.
//!
//! Es FSK de 170 Hz a 100 baudios con el código CCIR 476: siete bits por carácter, siempre
//! cuatro en 1. Cada carácter se manda dos veces, la segunda cinco lugares después, intercalada
//! con las primeras. Esa repetición sirve para encontrar el encuadre y para corregir: se suman
//! las dos copias y se elige el carácter más parecido.
//!
//! La señal llega centrada en 700 Hz: se sintoniza el medio de los dos tonos.

use super::text::TextDecoder;
use super::tone::ToneFilter;
use std::collections::VecDeque;

const BAUD: f32 = 100.0;
const SHIFT_HZ: f32 = 170.0;

/// Bits de un carácter.
const CHAR: usize = 7;
/// Un carácter nuevo y una repetición.
const SLOT: usize = 2 * CHAR;
/// Bits entre las dos copias de un carácter.
const REPEAT: usize = 5 * CHAR;
/// Caracteres que se recuperan hacia atrás al enganchar.
const REPLAY: usize = 12;
const HISTORY: usize = REPEAT + CHAR + REPLAY * SLOT;

/// Fracción de copias iguales para enganchar y para soltar. En el ruido coinciden 2 de cada 1000.
const LOCK: f32 = 0.3;
const UNLOCK: f32 = 0.05;
/// Diferencia mínima (de 4) entre el bit elegido más débil y el descartado más fuerte.
const MIN_MARGIN: f32 = 0.15;

const LETTERS_SHIFT: u8 = 90;
const FIGURES_SHIFT: u8 = 54;
/// Par de sincronismo, en lugar de texto: primera copia y repetición.
const PHASING: (u8, u8) = (15, 102);

pub struct Navtex {
    mark: ToneFilter,
    space: ToneFilter,
    /// Muestras por bit.
    bit: f32,
    /// Muestras desde el último bit tomado.
    clock: f32,
    prev: f32,
    /// Últimos bits, de −1 (0) a 1 (1).
    bits: VecDeque<f32>,
    /// Posición del bit dentro de un par de caracteres.
    pos: usize,
    /// Cuánto coinciden las copias en cada encuadre posible.
    score: [f32; SLOT],
    locked: Option<usize>,
    figures: bool,
    /// Caracteres dudosos: se muestran cuando llega uno bueno, o se descartan si la señal se fue.
    held: String,
}

impl Navtex {
    pub fn new(rate: f32, center: f32) -> Self {
        let bit = rate / BAUD;
        let tone = |f| ToneFilter::new(rate, f, bit.round() as usize);
        Self {
            mark: tone(center + SHIFT_HZ / 2.0),
            space: tone(center - SHIFT_HZ / 2.0),
            bit,
            clock: 0.0,
            prev: 0.0,
            bits: vec![0.0; HISTORY].into(),
            pos: 0,
            score: [0.0; SLOT],
            locked: None,
            figures: false,
            held: String::new(),
        }
    }

    /// Las dos copias del carácter que terminó hace `ago` bits.
    fn copies(&self, ago: usize) -> ([f32; CHAR], [f32; CHAR]) {
        let end = self.bits.len() - ago;
        let char_at = |start: usize| std::array::from_fn(|i| self.bits[start + i]);
        (char_at(end - CHAR - REPEAT), char_at(end - CHAR))
    }

    /// Si las dos copias llegaron iguales y válidas.
    fn matches(&self, ago: usize) -> bool {
        let (first, second) = self.copies(ago);
        let (a, b) = (hard(&first), hard(&second));
        (a == b && a.count_ones() == 4) || (a, b) == PHASING
    }

    fn push_bit(&mut self, soft: f32, out: &mut String) {
        self.bits.pop_front();
        self.bits.push_back(soft);
        self.pos = (self.pos + 1) % SLOT;
        let hit = self.matches(0) as u8 as f32;
        let score = &mut self.score[self.pos];
        *score += (hit - *score) / 8.0;
        let score = *score;
        // En un encuadre corrido unos bits también coinciden algunas copias, por eso se cambia si
        // aparece otro claramente mejor (otra estación, por ejemplo).
        let current = self.locked.map_or(0.0, |p| self.score[p]);
        if self.locked == Some(self.pos) {
            if score < UNLOCK {
                self.locked = None;
                self.figures = false;
                self.held.clear();
            } else {
                self.show(0, out);
            }
        } else if score > current + LOCK {
            self.locked = Some(self.pos);
            self.figures = false;
            self.held.clear();
            // Lo que llegó bien antes de enganchar también vale.
            let good = (1..=REPLAY).take_while(|k| self.matches(k * SLOT)).count();
            for k in (0..=good).rev() {
                self.show(k * SLOT, out);
            }
        }
    }

    fn show(&mut self, ago: usize, out: &mut String) {
        self.read_char(ago);
        if self.matches(ago) {
            out.push_str(&self.held);
            self.held.clear();
        }
    }

    fn read_char(&mut self, ago: usize) {
        let (first, second) = self.copies(ago);
        let sum: [f32; CHAR] = std::array::from_fn(|i| first[i] + second[i]);
        // El código más parecido tiene en 1 los cuatro bits más altos.
        let mut order: [usize; CHAR] = std::array::from_fn(|i| i);
        order.sort_by(|&a, &b| sum[b].total_cmp(&sum[a]));
        let code = order[..4].iter().fold(0u8, |c, &i| c | 1 << i);
        if similarity(&first, PHASING.0) + similarity(&second, PHASING.1) > similarity(&sum, code) {
            self.figures = false;
            return;
        }
        if sum[order[3]] - sum[order[4]] < MIN_MARGIN {
            self.held.push('_');
            return;
        }
        match code {
            LETTERS_SHIFT => self.figures = false,
            FIGURES_SHIFT => self.figures = true,
            _ => {
                if let Some(&(_, letter, figure)) = CODES.iter().find(|c| c.0 == code) {
                    let c = if self.figures { figure } else { letter };
                    if c != BELL {
                        self.held.push(c);
                    }
                }
            }
        }
    }
}

impl TextDecoder for Navtex {
    fn process(&mut self, audio: &[f32], out: &mut String) {
        for &x in audio {
            let (m, s) = (self.mark.push(x), self.space.push(x));
            let d = (m - s) / (m + s + 1e-9);
            // Los cambios de tono tienen que caer a mitad de camino entre dos bits.
            if (d > 0.0) != (self.prev > 0.0) {
                self.clock -= (self.clock - self.bit / 2.0) * 0.08;
            }
            self.prev = d;
            self.clock += 1.0;
            if self.clock >= self.bit {
                self.clock -= self.bit;
                self.push_bit(d, out);
            }
        }
    }

    fn reset(&mut self) {
        self.bits.iter_mut().for_each(|b| *b = 0.0);
        self.score = [0.0; SLOT];
        self.locked = None;
        self.figures = false;
        self.held.clear();
    }
}

/// El primer bit es el menos significativo.
fn hard(bits: &[f32; CHAR]) -> u8 {
    (0..CHAR).fold(0, |c, i| c | ((bits[i] > 0.0) as u8) << i)
}

fn similarity(bits: &[f32; CHAR], code: u8) -> f32 {
    (0..CHAR)
        .map(|i| {
            if code >> i & 1 == 1 {
                bits[i]
            } else {
                -bits[i]
            }
        })
        .sum()
}

const BELL: char = '\u{7}';

/// CCIR 476: código, letra y cifra. No están los que no se muestran (retorno de carro, control).
#[rustfmt::skip]
const CODES: [(u8, char, char); 28] = [
    (23, 'J', BELL), (27, 'F', '!'), (29, 'C', ':'), (30, 'K', '('),
    (39, 'W', '2'), (43, 'Y', '6'), (45, 'P', '0'), (46, 'Q', '1'),
    (53, 'G', '&'), (57, 'M', '.'), (58, 'X', '/'), (60, 'V', '='),
    (71, 'A', '-'), (75, 'S', '\''), (77, 'I', '8'), (78, 'U', '7'),
    (83, 'D', '$'), (85, 'R', '4'), (86, 'E', '3'), (89, 'N', ','),
    (92, ' ', ' '), (99, 'Z', '+'), (101, 'L', ')'), (105, 'H', '#'),
    (108, '\n', '\n'), (113, 'O', '9'), (114, 'B', '?'), (116, 'T', '5'),
];

#[cfg(test)]
mod tests {
    use super::super::text::testing::{RATE, noise, run};
    use super::*;
    use std::f32::consts::TAU;

    const TEXT: &str = "ZCZC LA75\n211200 UTC DEC\nGALE WARNING: WIND SW 8/9, SEA ROUGH.\nNNNN\n";

    fn encode(text: &str) -> Vec<u8> {
        let mut codes = Vec::new();
        let mut figures = false;
        for c in text.chars() {
            let &(code, l, f) = CODES.iter().find(|x| x.1 == c || x.2 == c).unwrap();
            if l != f && figures != (f == c) {
                figures = f == c;
                codes.push(if figures {
                    FIGURES_SHIFT
                } else {
                    LETTERS_SHIFT
                });
            }
            codes.push(code);
        }
        codes
    }

    /// Transmisor: sincronismo, texto y sincronismo, con cada carácter repetido.
    fn modulate(text: &str, center: f32) -> Vec<f32> {
        let text = encode(text);
        let copies = |i: isize| match usize::try_from(i).ok().and_then(|i| text.get(i)) {
            Some(&c) => (c, c),
            None => PHASING,
        };
        let mut out = Vec::new();
        let mut phase = 0.0f32;
        for i in -15..text.len() as isize + 5 {
            for code in [copies(i).0, copies(i - 2).1] {
                for b in 0..CHAR {
                    let half = SHIFT_HZ / 2.0;
                    let f = center + if code >> b & 1 == 1 { half } else { -half };
                    for _ in 0..(RATE / BAUD) as usize {
                        phase = (phase + TAU * f / RATE) % TAU;
                        out.push(phase.sin() * 0.3);
                    }
                }
            }
        }
        out
    }

    fn decode(audio: &[f32]) -> String {
        run(&mut Navtex::new(RATE, 700.0), audio)
    }

    #[test]
    fn code_table_is_valid() {
        for (i, c) in CODES.iter().enumerate() {
            assert_eq!(c.0.count_ones(), 4, "{c:?}");
            assert!(CODES[..i].iter().all(|o| o.0 != c.0));
        }
    }

    #[test]
    fn decodes_message() {
        assert_eq!(decode(&modulate(TEXT, 700.0)), TEXT);
    }

    #[test]
    fn tolerates_noise_and_mistuning() {
        let mut n = noise(0.45);
        let audio: Vec<f32> = modulate(TEXT, 715.0).iter().map(|x| x + n()).collect();
        assert_eq!(decode(&audio), TEXT);
    }

    /// Un corte de 0,25 s puede borrar una de las dos copias, no las dos.
    #[test]
    fn repetition_covers_a_fade() {
        let mut audio = modulate(TEXT, 700.0);
        audio[60_000..63_000].fill(0.0);
        assert_eq!(decode(&audio), TEXT);
    }

    /// Otra transmisión enseguida, con los caracteres corridos respecto de la primera.
    #[test]
    fn follows_the_next_station() {
        for bits in [1, 3, 7, 10, 13] {
            let mut audio = modulate(TEXT, 700.0);
            audio.resize(audio.len() + (28 + bits) * 120 + 40, 0.0);
            audio.extend(modulate(TEXT, 700.0));
            assert_eq!(decode(&audio), TEXT.repeat(2), "{bits} bits");
        }
    }

    #[test]
    fn stops_with_the_signal() {
        let mut n = noise(0.2);
        let mut audio = modulate(TEXT, 700.0);
        audio.truncate(audio.len() - 3 * SLOT * 120);
        audio.resize(audio.len() + RATE as usize * 20, 0.0);
        let audio: Vec<f32> = audio.iter().map(|x| x + n()).collect();
        assert_eq!(decode(&audio), TEXT);
    }

    #[test]
    fn stays_quiet_on_noise() {
        let mut n = noise(0.3);
        let audio: Vec<f32> = (0..RATE as usize * 60).map(|_| n()).collect();
        assert_eq!(decode(&audio), "");
    }
}
