/** Arma la fila completa de la cascada a partir de una reducida (ver `reduce_row` en rsdr-dsp):
 *  toda la banda con poco detalle y, encima, la parte visible con más. */
export function expandRow(data: Uint8Array): Uint8Array {
  const v = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const row = new Uint8Array(v.getUint32(0, true));
  const start = v.getUint32(4, true);
  const count = v.getUint32(8, true);
  const coarse = v.getUint16(12, true);
  const detail = v.getUint16(14, true);
  const from = 16 + Math.ceil(row.length / coarse);
  for (let i = 16, x = 0; i < from; i++, x += coarse) row.fill(data[i], x, x + coarse);
  for (let i = 0, x = start; i < count; i++, x += detail) row.fill(data[from + i], x, x + detail);
  return row;
}
