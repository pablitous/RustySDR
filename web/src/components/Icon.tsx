import { glyphBody, type GlyphName } from '../glyphs';

/** Un ícono de línea, del color del texto. Es adorno: el nombre lo pone el botón. */
export const Icon = ({ name, size = 16 }: { name: GlyphName; size?: number }) => (
  <svg
    className="glyph"
    viewBox="0 0 24 24"
    width={size}
    height={size}
    aria-hidden
    dangerouslySetInnerHTML={{ __html: glyphBody(name) }}
  />
);
