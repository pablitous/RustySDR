//! Reed-Solomon sobre GF(256). Los bloques son de 255 bytes; uno más corto lleva
//! ceros adelante.

pub const N: usize = 255;
/// Bytes de control, como mucho.
const MAX: usize = 32;

type Poly = [u8; MAX + 1];

/// Un código: sus tablas de potencias y logaritmos en la base que usa, y su primera raíz.
pub struct Code {
    exp: [u8; 510],
    log: [u8; 256],
    first: usize,
}

/// El de los aviones, en VDL2 y en UAT.
pub static AVIATION: Code = Code::new(0x187, 1, 120);
/// El de los satélites (CCSDS).
pub static CCSDS: Code = Code::new(0x187, 11, 112);
/// El de las radiosondas RS41.
pub static VAISALA: Code = Code::new(0x11D, 1, 0);

impl Code {
    /// `poly` define el campo. Las raíces son β^first, β^(first+1)..., con β = α^step.
    const fn new(poly: u16, step: usize, first: usize) -> Self {
        let mut alpha = [0u8; 255];
        let mut x = 1u16;
        let mut i = 0;
        while i < 255 {
            alpha[i] = x as u8;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= poly;
            }
            i += 1;
        }
        let (mut exp, mut log) = ([0; 510], [0; 256]);
        let mut i = 0;
        while i < 255 {
            let v = alpha[i * step % 255];
            exp[i] = v;
            exp[i + 255] = v;
            log[v as usize] = i as u8;
            i += 1;
        }
        Self { exp, log, first }
    }

    fn mul(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            return 0;
        }
        self.exp[usize::from(self.log[a as usize]) + usize::from(self.log[b as usize])]
    }

    fn pow(&self, e: usize) -> u8 {
        self.exp[e % 255]
    }

    fn inv(&self, a: u8) -> u8 {
        self.pow(255 - usize::from(self.log[a as usize]))
    }

    /// Valor de un polinomio, con el término independiente primero.
    fn eval(&self, p: &[u8], x: u8) -> u8 {
        p.iter().rev().fold(0, |v, &c| self.mul(v, x) ^ c)
    }

    fn syndromes(&self, block: &[u8; N], roots: usize) -> [u8; MAX] {
        std::array::from_fn(|i| {
            if i >= roots {
                return 0;
            }
            let x = self.pow(self.first + i);
            block.iter().fold(0, |v, &c| self.mul(v, x) ^ c)
        })
    }

    /// Corrige un bloque con `roots` bytes de control, de los que los últimos `missing` no se
    /// transmitieron. Devuelve cuántos bytes estaban mal, o `None` si no se puede.
    pub fn correct(&self, block: &mut [u8; N], roots: usize, missing: usize) -> Option<usize> {
        let s = self.syndromes(block, roots);
        if s == [0; MAX] {
            return Some(0);
        }
        // Localizador: ya incluye los lugares que faltan (Berlekamp-Massey con borraduras).
        let mut lambda: Poly = [0; MAX + 1];
        lambda[0] = 1;
        for place in 0..missing {
            let x = self.pow(place);
            for j in (1..=roots).rev() {
                lambda[j] ^= self.mul(lambda[j - 1], x);
            }
        }
        let mut b = lambda;
        let mut size = missing;
        for r in missing + 1..=roots {
            let d = (0..r).fold(0, |d, i| d ^ self.mul(lambda[i], s[r - 1 - i]));
            let mut shifted: Poly = [0; MAX + 1];
            shifted[1..=roots].copy_from_slice(&b[..roots]);
            if d == 0 {
                b = shifted;
                continue;
            }
            let new: Poly = std::array::from_fn(|i| lambda[i] ^ self.mul(d, shifted[i]));
            if 2 * size < r + missing {
                size = r + missing - size;
                let k = self.inv(d);
                b = lambda.map(|c| self.mul(c, k));
            } else {
                b = shifted;
            }
            lambda = new;
        }
        let degree = lambda.iter().rposition(|&c| c != 0)?;
        // Lugares donde se anula: `place` es el exponente de cada byte (0 el último).
        let places: Vec<usize> = (0..N)
            .filter(|&p| self.eval(&lambda, self.pow(255 - p)) == 0)
            .collect();
        if places.len() != degree || degree == 0 {
            return None;
        }
        let omega: Vec<u8> = (0..roots)
            .map(|i| (0..=i).fold(0, |v, j| v ^ self.mul(s[j], lambda[i - j])))
            .collect();
        for &p in &places {
            let x = self.pow(255 - p);
            // Derivada: quedan los términos impares.
            let slope = (1..=roots).step_by(2).fold(0, |v, i| {
                v ^ self.mul(lambda[i], self.pow((255 - p) * (i - 1)))
            });
            if slope == 0 {
                return None;
            }
            // Forney, con las raíces corridas.
            let scale = self.pow((255 - p) * (self.first + 255 - 1));
            block[N - 1 - p] ^= self.mul(self.mul(self.eval(&omega, x), scale), self.inv(slope));
        }
        (self.syndromes(block, roots) == [0; MAX])
            .then_some(places.iter().filter(|&&p| p >= missing).count())
    }

    /// Calcula los bytes de control: los últimos `roots`.
    pub fn encode(&self, block: &mut [u8; N], roots: usize) {
        let mut g = vec![1u8];
        for i in 0..roots {
            let mut next = vec![0; g.len() + 1];
            for (j, &c) in g.iter().enumerate() {
                next[j] ^= c;
                next[j + 1] ^= self.mul(c, self.pow(self.first + i));
            }
            g = next;
        }
        let mut rest = vec![0u8; roots];
        for &d in &block[..N - roots] {
            let f = d ^ rest[0];
            rest.rotate_left(1);
            rest[roots - 1] = 0;
            for (r, &c) in rest.iter_mut().zip(&g[1..]) {
                *r ^= self.mul(f, c);
            }
        }
        block[N - roots..].copy_from_slice(&rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrects_up_to_its_limit() {
        let mut state = 5u32;
        let mut random = move |n: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as usize % n
        };
        let aviation = [(6, 0), (6, 2), (6, 4), (12, 0), (14, 0), (20, 0)].map(|x| (&AVIATION, x));
        for (code, (roots, missing)) in aviation
            .into_iter()
            .chain([(&CCSDS, (32, 0)), (&VAISALA, (24, 0))])
        {
            let mut good = [0; N];
            good[..60].iter_mut().for_each(|b| *b = random(256) as u8);
            code.encode(&mut good, roots);
            assert_eq!(code.syndromes(&good, roots), [0; MAX]);
            for _ in 0..200 {
                let mut b = good;
                b[N - missing..].fill(0);
                let errors = (roots - missing) / 2;
                for _ in 0..errors {
                    b[random(60)] = random(256) as u8;
                }
                assert!(code.correct(&mut b, roots, missing).unwrap() <= errors);
                assert_eq!(b, good);
            }
        }
    }
}
