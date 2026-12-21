// Decodificador IMA ADPCM (espejo de crates/rsdr-dsp/src/adpcm.rs).
// Cada trama trae su estado: [predictor i16 LE][índice u8][0][nibbles...].

const INDEX = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];
const STEP = [
  7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107,
  118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876, 963,
  1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894,
  6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
  32767,
];

export function decodeAdpcm(frame: Uint8Array): Float32Array {
  if (frame.length < 4) return new Float32Array(0);
  let predictor = (frame[0] | (frame[1] << 8)) << 16 >> 16;
  let index = Math.min(88, frame[2]);
  const out = new Float32Array((frame.length - 4) * 2);
  let o = 0;
  for (let i = 4; i < frame.length; i++) {
    for (let k = 0; k < 2; k++) {
      const nibble = k === 0 ? frame[i] & 0x0f : frame[i] >> 4;
      const step = STEP[index];
      let delta = step >> 3;
      if (nibble & 4) delta += step;
      if (nibble & 2) delta += step >> 1;
      if (nibble & 1) delta += step >> 2;
      predictor = nibble & 8 ? predictor - delta : predictor + delta;
      if (predictor > 32767) predictor = 32767;
      else if (predictor < -32768) predictor = -32768;
      index = Math.max(0, Math.min(88, index + INDEX[nibble]));
      out[o++] = predictor / 32768;
    }
  }
  return out;
}

export function decodePcm16(frame: Uint8Array): Float32Array {
  const view = new DataView(frame.buffer, frame.byteOffset, frame.byteLength);
  const out = new Float32Array(frame.byteLength >> 1);
  for (let i = 0; i < out.length; i++) out[i] = view.getInt16(i * 2, true) / 32768;
  return out;
}
