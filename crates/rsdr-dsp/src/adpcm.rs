//! IMA ADPCM: 4 bits por muestra (relación 4:1 con PCM de 16 bits).
//!
//! Cada trama lleva su estado inicial (predictor y paso), así se puede decodificar
//! aunque se pierdan tramas anteriores: `[predictor i16 LE][índice u8][0][nibbles...]`.

const INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];
const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

#[derive(Default, Clone)]
pub struct AdpcmEncoder {
    predictor: i32,
    index: i32,
}

impl AdpcmEncoder {
    pub fn encode_frame(&mut self, pcm: &[i16]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + pcm.len().div_ceil(2));
        out.extend_from_slice(&(self.predictor as i16).to_le_bytes());
        out.push(self.index as u8);
        out.push(0);
        for pair in pcm.chunks(2) {
            let lo = self.encode_sample(pair[0]);
            let hi = pair.get(1).map(|&s| self.encode_sample(s)).unwrap_or(0);
            out.push(lo | (hi << 4));
        }
        out
    }

    fn encode_sample(&mut self, sample: i16) -> u8 {
        let step = STEP_TABLE[self.index as usize];
        let mut diff = sample as i32 - self.predictor;
        let mut nibble = 0u8;
        if diff < 0 {
            nibble = 8;
            diff = -diff;
        }
        let mut delta = step >> 3;
        if diff >= step {
            nibble |= 4;
            diff -= step;
            delta += step;
        }
        if diff >= step >> 1 {
            nibble |= 2;
            diff -= step >> 1;
            delta += step >> 1;
        }
        if diff >= step >> 2 {
            nibble |= 1;
            delta += step >> 2;
        }
        self.predictor = if nibble & 8 != 0 {
            self.predictor - delta
        } else {
            self.predictor + delta
        };
        self.predictor = self.predictor.clamp(-32768, 32767);
        self.index = (self.index + INDEX_TABLE[nibble as usize]).clamp(0, 88);
        nibble
    }
}

/// Decodificador de referencia (el de la web hace lo mismo en TypeScript).
pub fn decode_frame(frame: &[u8]) -> Vec<i16> {
    if frame.len() < 4 {
        return Vec::new();
    }
    let mut predictor = i16::from_le_bytes([frame[0], frame[1]]) as i32;
    let mut index = (frame[2] as i32).clamp(0, 88);
    let mut out = Vec::with_capacity((frame.len() - 4) * 2);
    for &b in &frame[4..] {
        for nibble in [b & 0x0f, b >> 4] {
            let step = STEP_TABLE[index as usize];
            let mut delta = step >> 3;
            if nibble & 4 != 0 {
                delta += step;
            }
            if nibble & 2 != 0 {
                delta += step >> 1;
            }
            if nibble & 1 != 0 {
                delta += step >> 2;
            }
            predictor = if nibble & 8 != 0 {
                predictor - delta
            } else {
                predictor + delta
            };
            predictor = predictor.clamp(-32768, 32767);
            index = (index + INDEX_TABLE[nibble as usize]).clamp(0, 88);
            out.push(predictor as i16);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_tracks_signal() {
        let pcm: Vec<i16> = (0..2400)
            .map(|i| ((i as f32 * 0.05).sin() * 12000.0) as i16)
            .collect();
        let mut enc = AdpcmEncoder::default();
        let mut decoded = Vec::new();
        for chunk in pcm.chunks(240) {
            let frame = enc.encode_frame(chunk);
            assert_eq!(frame.len(), 4 + 120);
            decoded.extend(decode_frame(&frame));
        }
        let err: f64 = pcm[200..]
            .iter()
            .zip(&decoded[200..])
            .map(|(a, b)| ((*a as f64) - (*b as f64)).powi(2))
            .sum::<f64>()
            / (pcm.len() - 200) as f64;
        assert!(err.sqrt() < 400.0, "error rms {}", err.sqrt());
    }
}
