//! Códigos de corrección de errores de la radio digital (ETSI TS 102 361-1, anexo B).

/// Código de Hamming: `K` bits de datos y uno de paridad por ecuación. Cada ecuación es la
/// máscara de los datos que suma (el bit 0 es el primer dato).
pub struct Hamming {
    pub data: usize,
    pub parity: &'static [u16],
}

pub const HAMMING_7_4: Hamming = Hamming {
    data: 4,
    parity: &[0b0111, 0b1110, 0b1011],
};
pub const HAMMING_13_9: Hamming = Hamming {
    data: 9,
    parity: &[0b0_0110_1011, 0b0_1101_0111, 0b1_1010_1111, 0b1_0011_0101],
};
pub const HAMMING_15_11: Hamming = Hamming {
    data: 11,
    parity: &[
        0b001_1010_1111,
        0b011_0101_1110,
        0b110_1011_1100,
        0b100_1101_0111,
    ],
};
pub const HAMMING_16_11: Hamming = Hamming {
    data: 11,
    parity: &[
        0b001_1010_1111,
        0b011_0101_1110,
        0b110_1011_1100,
        0b100_1101_0111,
        0b111_0110_0101,
    ],
};

impl Hamming {
    pub fn size(&self) -> usize {
        self.data + self.parity.len()
    }

    /// Corrige hasta un error. `false` si se detectan más.
    pub fn correct(&self, bits: &mut [bool]) -> bool {
        let syndrome = self.parity.iter().enumerate().fold(0u16, |s, (j, mask)| {
            let sum = (0..self.data)
                .filter(|i| mask >> i & 1 == 1)
                .fold(bits[self.data + j], |a, i| a ^ bits[i]);
            s | u16::from(sum) << j
        });
        if syndrome == 0 {
            return true;
        }
        let column = |i: usize| match i.checked_sub(self.data) {
            Some(j) => 1 << j,
            None => self
                .parity
                .iter()
                .enumerate()
                .fold(0u16, |c, (j, mask)| c | (mask >> i & 1) << j),
        };
        match (0..self.size()).find(|&i| column(i) == syndrome) {
            Some(i) => {
                bits[i] ^= true;
                true
            }
            None => false,
        }
    }
}

/// Código cíclico extendido con un bit de paridad: los datos, el resto de dividir por
/// `generator` (de grado `degree`) y la paridad de todo.
pub const fn cyclic(value: u32, generator: u32, degree: u32) -> u32 {
    let mut rest = value << degree;
    let mut bit = 31;
    while bit >= degree {
        if rest >> bit & 1 == 1 {
            rest ^= generator << (bit - degree);
        }
        bit -= 1;
    }
    let word = value << degree | rest;
    word << 1 | (word.count_ones() & 1)
}

/// Golay (20,8): 8 bits de datos; corrige hasta 3 errores.
pub fn golay_20_8(value: u32) -> u32 {
    cyclic(value, 0xC75, 11)
}

/// Golay (24,12): 12 bits de datos; corrige hasta 3 errores.
pub fn golay_24_12(value: u32) -> u32 {
    cyclic(value, 0xC75, 11)
}

/// Residuo cuadrático (16,7): 7 bits de datos; corrige hasta 2 errores.
pub fn qr_16_7(value: u32) -> u32 {
    cyclic(value, 0x139, 8)
}

/// La palabra (de `bits` de datos) más parecida a la recibida, y en cuántos bits difiere.
pub fn nearest(received: u32, bits: u32, encode: fn(u32) -> u32) -> (u32, u32) {
    (0..1 << bits)
        .map(|v| (v, (encode(v) ^ received).count_ones()))
        .min_by_key(|x| x.1)
        .expect("hay al menos un valor")
}

pub fn to_u32(bits: &[bool]) -> u32 {
    bits.iter().fold(0, |a, &b| a << 1 | u32::from(b))
}

pub fn to_bytes(bits: &[bool]) -> Vec<u8> {
    bits.chunks(8).map(|c| to_u32(c) as u8).collect()
}

const COLS: usize = 15;
const ROWS: usize = 13;

/// Posición en el aire de la celda `i` del BPTC (la 0 está reservada).
const fn bptc_place(i: usize) -> usize {
    i * 181 % 196
}

/// BPTC (196,96): Hamming por filas y por columnas, con los bits entrelazados.
pub fn bptc_decode(raw: &[bool]) -> Option<Vec<u8>> {
    let mut m: Vec<bool> = (1..196).map(|i| raw[bptc_place(i)]).collect();
    let mut clean = false;
    for _ in 0..5 {
        let before = m.clone();
        clean = true;
        for c in 0..COLS {
            let mut col: Vec<bool> = (0..ROWS).map(|r| m[r * COLS + c]).collect();
            clean &= HAMMING_13_9.correct(&mut col);
            for (r, b) in col.into_iter().enumerate() {
                m[r * COLS + c] = b;
            }
        }
        for row in m.chunks_mut(COLS).take(9) {
            clean &= HAMMING_15_11.correct(row);
        }
        if m == before {
            break;
        }
        clean = false;
    }
    clean.then(|| {
        let data: Vec<bool> = (0..9)
            .flat_map(|r| &m[r * COLS..r * COLS + 11])
            .skip(3)
            .copied()
            .collect();
        to_bytes(&data)
    })
}

/// Reed-Solomon (12,9) sobre GF(256): solo comprueba que no haya errores.
pub fn rs_12_9_ok(bytes: &[u8]) -> bool {
    let mul = |a: u8, b: u8| {
        (0..8).rev().fold(0u8, |p, i| {
            let doubled = p << 1 ^ if p & 0x80 != 0 { 0x1D } else { 0 };
            doubled ^ if b >> i & 1 == 1 { a } else { 0 }
        })
    };
    [2u8, 4, 8]
        .iter()
        .all(|&root| bytes.iter().fold(0u8, |s, &b| mul(s, root) ^ b) == 0)
}

/// CRC-CCITT invertido, como lo usan los bloques de control y de datos.
pub fn crc_ccitt(bytes: &[u8]) -> u16 {
    !bytes.iter().fold(0u16, |crc, &b| {
        (0..8).fold(crc ^ u16::from(b) << 8, |c, _| {
            c << 1 ^ if c & 0x8000 != 0 { 0x1021 } else { 0 }
        })
    })
}

/// Código convolucional: los dos bits que manda al entrar uno. El primer dato son los bits
/// anteriores, con el más nuevo en el bit 0.
pub type Convolve = fn(usize, bool) -> [bool; 2];

/// El de YSF, de largo 5.
pub fn ysf_code(state: usize, bit: bool) -> [bool; 2] {
    let d = |i: usize| state >> (i - 1) & 1 == 1;
    [bit ^ d(3) ^ d(4), bit ^ d(1) ^ d(2) ^ d(4)]
}

/// Viterbi para un código de tasa 1/2 con esa cantidad de estados (hasta 16). Los datos terminan
/// en ceros, que lo dejan en el estado 0. Devuelve los datos y cuántos bits no coinciden.
pub fn viterbi(bits: &[bool], states: usize, convolve: Convolve) -> (Vec<bool>, u32) {
    const BAD: u32 = u32::MAX / 2;
    let mut cost = [BAD; 16];
    cost[0] = 0;
    let mut from = Vec::with_capacity(bits.len() / 2);
    for pair in bits.chunks(2) {
        let mut next = [BAD; 16];
        let mut back = [0usize; 16];
        for (to, (cost_to, back)) in next.iter_mut().zip(&mut back).enumerate().take(states) {
            for old in [to >> 1, (to >> 1) | (states / 2)] {
                let sent = convolve(old, to & 1 == 1);
                let c = cost[old] + u32::from(sent[0] != pair[0]) + u32::from(sent[1] != pair[1]);
                if c < *cost_to {
                    (*cost_to, *back) = (c, old);
                }
            }
        }
        cost = next;
        from.push(back);
    }
    let mut state = 0;
    let mut data: Vec<bool> = from
        .iter()
        .rev()
        .map(|back| {
            let bit = state & 1 == 1;
            state = back[state];
            bit
        })
        .collect();
    data.reverse();
    (data, cost[0])
}

/// Viterbi con bits blandos (positivo = 1) para un código de largo `k`, con un bit de salida por
/// polinomio (el bit más nuevo es el 0). Empieza en ceros y termina en cualquier estado.
pub fn viterbi_soft(soft: &[f32], k: usize, polys: &[u32]) -> Vec<bool> {
    let states = 1usize << (k - 1);
    // Los bits que manda cada transición: el estado anterior y el bit que entra.
    let sent: Vec<u32> = (0..2 * states as u32)
        .map(|r| {
            polys
                .iter()
                .enumerate()
                .fold(0, |v, (i, p)| v | ((r & p).count_ones() & 1) << i)
        })
        .collect();
    let mut score = vec![f32::MIN / 4.0; states];
    score[0] = 0.0;
    let mut from = Vec::with_capacity(soft.len() / polys.len());
    let mut gain = vec![0.0f32; 1 << polys.len()];
    for step in soft.chunks_exact(polys.len()) {
        for (c, g) in gain.iter_mut().enumerate() {
            *g = step
                .iter()
                .enumerate()
                .map(|(i, s)| if c >> i & 1 == 1 { *s } else { -*s })
                .sum();
        }
        let mut next = vec![0.0f32; states];
        let mut back = vec![false; states];
        for to in 0..states {
            let (a, b) = (to >> 1, (to >> 1) | (states / 2));
            let via = |old: usize| score[old] + gain[sent[old << 1 | to & 1] as usize];
            let (va, vb) = (via(a), via(b));
            (next[to], back[to]) = if vb > va { (vb, true) } else { (va, false) };
        }
        score = next;
        from.push(back);
    }
    let mut state = (0..states)
        .max_by(|&a, &b| score[a].total_cmp(&score[b]))
        .unwrap_or(0);
    let mut data: Vec<bool> = from
        .iter()
        .rev()
        .map(|back| {
            let bit = state & 1 == 1;
            state = (state >> 1) | (usize::from(back[state]) * states / 2);
            bit
        })
        .collect();
    data.reverse();
    data
}

/// Quita (o pone) el blanqueo: una secuencia seudoaleatoria de 9 bits.
pub fn whiten(bits: &mut [bool]) {
    let mut register = 0b1_1100_1001u16;
    for b in bits {
        let out = register & 1;
        *b ^= out == 1;
        register = register >> 1 | (register >> 4 & 1 ^ out) << 8;
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;

    pub fn to_bits(v: u32, n: usize) -> Vec<bool> {
        (0..n).rev().map(|i| v >> i & 1 == 1).collect()
    }

    pub fn encode(code: &Hamming, bits: &mut [bool]) {
        for (j, mask) in code.parity.iter().enumerate() {
            bits[code.data + j] =
                (0..code.data).fold(false, |a, i| a ^ (mask >> i & 1 == 1 && bits[i]));
        }
    }

    pub fn convolutional(data: &[bool], states: usize, convolve: Convolve) -> Vec<bool> {
        let mut state = 0;
        data.iter()
            .flat_map(|&b| {
                let out = convolve(state, b);
                state = (state << 1 | usize::from(b)) & (states - 1);
                out
            })
            .collect()
    }

    pub fn bptc_encode(bytes: &[u8]) -> Vec<bool> {
        let mut data = vec![false; 3];
        data.extend(bytes.iter().flat_map(|&b| to_bits(b as u32, 8)));
        let mut m = vec![false; COLS * ROWS];
        for r in 0..9 {
            m[r * COLS..r * COLS + 11].copy_from_slice(&data[r * 11..r * 11 + 11]);
            encode(&HAMMING_15_11, &mut m[r * COLS..(r + 1) * COLS]);
        }
        for c in 0..COLS {
            let mut col: Vec<bool> = (0..ROWS).map(|r| m[r * COLS + c]).collect();
            encode(&HAMMING_13_9, &mut col);
            for (r, b) in col.into_iter().enumerate() {
                m[r * COLS + c] = b;
            }
        }
        let mut raw = vec![false; 196];
        for (i, b) in m.into_iter().enumerate() {
            raw[bptc_place(i + 1)] = b;
        }
        raw
    }

    /// Los tres bytes de control del Reed-Solomon.
    pub fn rs_12_9(data: &[u8]) -> [u8; 3] {
        // Son pocos: se buscan los que cumplen la comprobación, de a uno por la linealidad.
        let mut rest = [0u8; 3];
        let mul = |a: u8, b: u8| {
            (0..8).rev().fold(0u8, |p, i| {
                (p << 1 ^ if p & 0x80 != 0 { 0x1D } else { 0 })
                    ^ if b >> i & 1 == 1 { a } else { 0 }
            })
        };
        for &d in data {
            let lead = d ^ rest[0];
            rest = [
                rest[1] ^ mul(lead, 14),
                rest[2] ^ mul(lead, 56),
                mul(lead, 64),
            ];
        }
        rest
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn hamming_corrects_any_single_error() {
        for code in [&HAMMING_7_4, &HAMMING_13_9, &HAMMING_15_11, &HAMMING_16_11] {
            for v in [0u32, 1, 0b1010, 0b1101] {
                let mut good = to_bits(v, code.data);
                good.resize(code.size(), false);
                encode(code, &mut good);
                for i in 0..code.size() {
                    let mut bad = good.clone();
                    bad[i] ^= true;
                    assert!(code.correct(&mut bad));
                    assert_eq!(bad, good);
                }
            }
        }
    }

    #[test]
    fn block_codes_have_their_distance() {
        // Valores conocidos de la norma.
        assert_eq!(golay_20_8(1), 0x18EB);
        assert_eq!(qr_16_7(1), 0x0273);
        let min = |n: u32, f: fn(u32) -> u32| (1..=n).map(|v| f(v).count_ones()).min().unwrap();
        assert_eq!(min(255, golay_20_8), 8);
        assert_eq!(min(127, qr_16_7), 6);
        assert_eq!(min(4095, golay_24_12), 8);
    }

    #[test]
    fn bptc_survives_scattered_errors() {
        let data: Vec<u8> = (0..12u8).map(|i| i.wrapping_mul(37)).collect();
        let mut raw = bptc_encode(&data);
        for i in [3, 40, 90, 91, 150] {
            raw[i] ^= true;
        }
        assert_eq!(bptc_decode(&raw).unwrap(), data);
    }

    #[test]
    fn viterbi_corrects_scattered_errors() {
        let mut data: Vec<bool> = (0..176).map(|i| i * i % 7 < 3).collect();
        data.extend([false; 4]);
        let mut sent = convolutional(&data, 16, ysf_code);
        for i in (5..360).step_by(29) {
            sent[i] ^= true;
        }
        assert_eq!(viterbi(&sent, 16, ysf_code), (data, 13));
    }

    #[test]
    fn whitening_sequence() {
        // El comienzo que da la norma de YSF: 93 D7 51.
        let mut bits = [false; 24];
        whiten(&mut bits);
        assert_eq!(to_bytes(&bits), [0x93, 0xD7, 0x51]);
    }

    #[test]
    fn reed_solomon_detects_errors() {
        let mut w: Vec<u8> = vec![0, 0, 0, 0, 0, 91, 34, 200, 7];
        let p = rs_12_9(&w);
        w.extend(p);
        assert!(rs_12_9_ok(&w));
        w[4] ^= 1;
        assert!(!rs_12_9_ok(&w));
    }
}
