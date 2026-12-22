//! Reed-Solomon sobre GF(256), con el polinomio 0x187 y raíces desde α^120: el que usan los aviones en
//! VDL2 y en UAT. Los bloques son de 255 bytes; uno más corto lleva ceros adelante.

pub const N: usize = 255;
/// Bytes de control, como mucho.
const MAX: usize = 20;
const FIRST: usize = 120;

type Poly = [u8; MAX + 1];

const fn tables() -> ([u8; 512], [u8; 256]) {
    let (mut exp, mut log) = ([0; 512], [0; 256]);
    let mut x = 1u16;
    let mut i = 0;
    while i < 255 {
        exp[i] = x as u8;
        exp[i + 255] = x as u8;
        log[x as usize] = i as u8;
        x <<= 1;
        if x & 0x100 != 0 {
            x ^= 0x187;
        }
        i += 1;
    }
    (exp, log)
}
const TABLES: ([u8; 512], [u8; 256]) = tables();

fn mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    TABLES.0[usize::from(TABLES.1[a as usize]) + usize::from(TABLES.1[b as usize])]
}

fn pow(e: usize) -> u8 {
    TABLES.0[e % 255]
}

fn inv(a: u8) -> u8 {
    pow(255 - usize::from(TABLES.1[a as usize]))
}

/// Valor de un polinomio, con el término independiente primero.
fn eval(p: &[u8], x: u8) -> u8 {
    p.iter().rev().fold(0, |v, &c| mul(v, x) ^ c)
}

fn syndromes(block: &[u8; N], roots: usize) -> [u8; MAX] {
    std::array::from_fn(|i| {
        if i >= roots {
            return 0;
        }
        let x = pow(FIRST + i);
        block.iter().fold(0, |v, &c| mul(v, x) ^ c)
    })
}

/// Corrige un bloque con `roots` bytes de control, de los que los últimos `missing` no se
/// transmitieron. Devuelve cuántos bytes estaban mal, o `None` si no se puede.
pub fn correct(block: &mut [u8; N], roots: usize, missing: usize) -> Option<usize> {
    let s = syndromes(block, roots);
    if s == [0; MAX] {
        return Some(0);
    }
    // Localizador: ya incluye los lugares que faltan (Berlekamp-Massey con borraduras).
    let mut lambda: Poly = [0; MAX + 1];
    lambda[0] = 1;
    for place in 0..missing {
        let x = pow(place);
        for j in (1..=roots).rev() {
            lambda[j] ^= mul(lambda[j - 1], x);
        }
    }
    let mut b = lambda;
    let mut size = missing;
    for r in missing + 1..=roots {
        let d = (0..r).fold(0, |d, i| d ^ mul(lambda[i], s[r - 1 - i]));
        let mut shifted: Poly = [0; MAX + 1];
        shifted[1..=roots].copy_from_slice(&b[..roots]);
        if d == 0 {
            b = shifted;
            continue;
        }
        let new: Poly = std::array::from_fn(|i| lambda[i] ^ mul(d, shifted[i]));
        if 2 * size < r + missing {
            size = r + missing - size;
            let k = inv(d);
            b = lambda.map(|c| mul(c, k));
        } else {
            b = shifted;
        }
        lambda = new;
    }
    let degree = lambda.iter().rposition(|&c| c != 0)?;
    // Lugares donde se anula: `place` es el exponente de cada byte (0 el último).
    let places: Vec<usize> = (0..N)
        .filter(|&p| eval(&lambda, pow(255 - p)) == 0)
        .collect();
    if places.len() != degree || degree == 0 {
        return None;
    }
    let omega: Vec<u8> = (0..roots)
        .map(|i| (0..=i).fold(0, |v, j| v ^ mul(s[j], lambda[i - j])))
        .collect();
    for &p in &places {
        let x = pow(255 - p);
        // Derivada: quedan los términos impares.
        let slope = (1..=roots)
            .step_by(2)
            .fold(0, |v, i| v ^ mul(lambda[i], pow((255 - p) * (i - 1))));
        if slope == 0 {
            return None;
        }
        // Forney, con las raíces corridas.
        let scale = pow((255 - p) * (FIRST + 255 - 1));
        block[N - 1 - p] ^= mul(mul(eval(&omega, x), scale), inv(slope));
    }
    (syndromes(block, roots) == [0; MAX])
        .then_some(places.iter().filter(|&&p| p >= missing).count())
}

/// Calcula los bytes de control: los últimos `roots`.
pub fn encode(block: &mut [u8; N], roots: usize) {
    let mut g = vec![1u8];
    for i in 0..roots {
        let mut next = vec![0; g.len() + 1];
        for (j, &c) in g.iter().enumerate() {
            next[j] ^= c;
            next[j + 1] ^= mul(c, pow(FIRST + i));
        }
        g = next;
    }
    let mut rest = vec![0u8; roots];
    for &d in &block[..N - roots] {
        let f = d ^ rest[0];
        rest.rotate_left(1);
        rest[roots - 1] = 0;
        for (r, &c) in rest.iter_mut().zip(&g[1..]) {
            *r ^= mul(f, c);
        }
    }
    block[N - roots..].copy_from_slice(&rest);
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
        for (roots, missing) in [(6, 0), (6, 2), (6, 4), (12, 0), (14, 0), (20, 0)] {
            let mut good = [0; N];
            good[..60].iter_mut().for_each(|b| *b = random(256) as u8);
            encode(&mut good, roots);
            assert_eq!(syndromes(&good, roots), [0; MAX]);
            for _ in 0..200 {
                let mut b = good;
                b[N - missing..].fill(0);
                let errors = (roots - missing) / 2;
                for _ in 0..errors {
                    b[random(60)] = random(256) as u8;
                }
                assert!(correct(&mut b, roots, missing).unwrap() <= errors);
                assert_eq!(b, good);
            }
        }
    }
}
