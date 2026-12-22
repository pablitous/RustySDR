//! Viterbi con bits blandos para códigos convolucionales.

/// Bits blandos (positivo = 1) de un código de largo `k` (hasta 7), con un bit de salida por
/// polinomio (el bit más nuevo es el 0). Empieza en ceros y termina en cualquier estado.
pub fn soft(soft: &[f32], k: usize, polys: &[u32]) -> Vec<bool> {
    assert!(k <= 7);
    let states = 1usize << (k - 1);
    let half = states / 2;
    // Los bits que manda cada transición: el estado anterior y el bit que entra.
    let sent: Vec<usize> = (0..2 * states as u32)
        .map(|r| {
            polys.iter().enumerate().fold(0, |v, (i, p)| {
                v | (((r & p).count_ones() & 1) as usize) << i
            })
        })
        .collect();
    let mut score = [f32::MIN / 4.0; 64];
    score[0] = 0.0;
    // Por cada paso, un bit por estado: de cuál de los dos anteriores viene.
    let mut from: Vec<u64> = Vec::with_capacity(soft.len() / polys.len());
    let mut gain = vec![0.0f32; 1 << polys.len()];
    for step in soft.chunks_exact(polys.len()) {
        for (c, g) in gain.iter_mut().enumerate() {
            *g = step
                .iter()
                .enumerate()
                .map(|(i, s)| if c >> i & 1 == 1 { *s } else { -*s })
                .sum();
        }
        let mut next = [0.0f32; 64];
        let mut back = 0u64;
        for (to, n) in next.iter_mut().enumerate().take(states) {
            let via = |old: usize| score[old] + gain[sent[old << 1 | to & 1]];
            let (a, b) = (via(to >> 1), via(to >> 1 | half));
            *n = if b > a {
                back |= 1 << to;
                b
            } else {
                a
            };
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
            state = (state >> 1) | ((back >> state & 1) as usize * half);
            bit
        })
        .collect();
    data.reverse();
    data
}
