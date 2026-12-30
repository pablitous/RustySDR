// Arma la web del proyecto en `site/dist`: en inglés, y en castellano en `es/`. Uso: node site/build.mjs
import { cpSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import en from './en.mjs';
import es from './es.mjs';

const HERE = import.meta.dirname;
const OUT = join(HERE, 'dist');
const URL_ = 'https://pablitous.github.io/RustySDR/';
const REPO = 'https://github.com/pablitous/RustySDR';
const LOGO = readFileSync(join(HERE, '../web/public/favicon.svg'), 'utf8');

const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/"/g, '&quot;');

/** Ancho y alto de una imagen WebP, para que la página no salte al cargarla. */
function size(file) {
  const b = readFileSync(file);
  const kind = b.toString('latin1', 12, 16);
  if (kind === 'VP8 ') return [b.readUInt16LE(26) & 0x3fff, b.readUInt16LE(28) & 0x3fff];
  if (kind === 'VP8X') return [b.readUIntLE(24, 3) + 1, b.readUIntLE(27, 3) + 1];
  if (kind === 'VP8L') {
    const n = b.readUInt32LE(21);
    return [(n & 0x3fff) + 1, ((n >> 14) & 0x3fff) + 1];
  }
  throw new Error(`${file} no es WebP`);
}

function page(t) {
  const root = t.lang === 'en' ? '' : '../';
  const img = (name, alt, attrs = 'loading="lazy"') => {
    const [w, h] = size(join(HERE, 'img', t.lang, `${name}.webp`));
    return `<img src="${root}img/${t.lang}/${name}.webp" width="${w}" height="${h}" alt="${esc(alt)}" ${attrs}>`;
  };
  const full = (name, inner) => `<a href="${root}img/${t.lang}/${name}.webp" title="${esc(t.open)}">${inner}</a>`;
  const shot = ([name, text]) => `<figure>${full(name, img(name, text))}<figcaption>${esc(text)}</figcaption></figure>`;
  const list = (items) => `<dl class="points">${items.map(([a, b]) => `<div><dt>${esc(a)}</dt><dd>${esc(b)}</dd></div>`).join('')}</dl>`;
  const [other, otherLang] = t.other;
  const otherHref = t.lang === 'en' ? 'es/' : '../';
  const { hero, listen, decode, map, share, settings, download } = t;
  const guide = `${REPO}/blob/main/${t.lang === 'en' ? 'README.md' : 'README.es.md'}`;

  return `<!doctype html>
<html lang="${t.lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(t.title)}</title>
<meta name="description" content="${esc(t.description)}">
<link rel="canonical" href="${URL_}${t.lang === 'en' ? '' : 'es/'}">
<link rel="alternate" hreflang="en" href="${URL_}">
<link rel="alternate" hreflang="es" href="${URL_}es/">
<meta property="og:title" content="${esc(t.title)}">
<meta property="og:description" content="${esc(t.description)}">
<meta property="og:image" content="${URL_}img/social.jpg">
<meta name="twitter:card" content="summary_large_image">
<link rel="icon" href="${root}favicon.svg" type="image/svg+xml">
<link rel="stylesheet" href="${root}style.css">
</head>
<body>
<header class="top">
  <a class="brand" href="#top">${LOGO}<span>RustySDR</span></a>
  <nav>${Object.entries(t.nav).map(([id, name]) => `<a href="#${id}">${esc(name)}</a>`).join('')}</nav>
  <a class="lang" href="${otherHref}" hreflang="${otherLang}" lang="${otherLang}">${other}</a>
</header>
<main id="top">
<section class="hero">
  <div class="text">
    <h1>${esc(hero.h1)}</h1>
    <p>${esc(hero.p)}</p>
    <p class="actions"><a class="button" href="${REPO}/releases/latest">${esc(hero.download)}</a><a class="button second" href="${REPO}">${esc(hero.code)}</a></p>
    <p class="note">${esc(hero.note)}</p>
  </div>
  <div class="screen">${full('fm', img('fm', hero.alt, 'fetchpriority="high"'))}</div>
</section>

<section id="listen">
  <div class="head"><h2>${esc(listen.h2)}</h2><p>${esc(listen.p)}</p></div>
  ${shot(listen.shot)}
  ${list(listen.items)}
</section>

<section id="decode" class="tint">
  <div class="head"><h2>${esc(decode.h2)}</h2><p>${esc(decode.p)}</p></div>
  <div class="pair">${decode.shots.map(shot).join('')}</div>
  <dl class="modes">${decode.groups.map(([a, b]) => `<div><dt>${esc(a)}</dt><dd>${esc(b)}</dd></div>`).join('')}</dl>
  <p class="note">${esc(decode.note)}</p>
</section>

<section id="map">
  <div class="head"><h2>${esc(map.h2)}</h2><p>${esc(map.p)}</p></div>
  ${shot(map.shots[0])}
  <div class="pair">${map.shots.slice(1).map(shot).join('')}</div>
  <p class="note">${esc(map.note)}</p>
</section>

<section id="share" class="tint">
  <div class="head"><h2>${esc(share.h2)}</h2><p>${esc(share.p)}</p></div>
  <div class="pair">${share.shots.map(shot).join('')}</div>
  ${list(share.items)}
  <div class="phone">
    <div><h3>${esc(share.phone)}</h3><p>${esc(share.phoneText)}</p></div>
    ${full('phone', img('phone', share.phoneAlt[0]))}
    ${full('phone-map', img('phone-map', share.phoneAlt[1]))}
  </div>
</section>

<section id="settings">
  <div class="head"><h2>${esc(settings.h2)}</h2><p>${esc(settings.p)}</p></div>
  <div class="settings">
    <div class="tabs">${settings.tabs
      .map(([id, name, text]) => `<a href="#set-${id}" id="tab-${id}"><strong>${esc(name)}</strong><span>${esc(text)}</span></a>`)
      .join('')}</div>
    <div class="panels">${settings.tabs
      .map(([id, name]) => `<div class="panel" id="set-${id}" tabindex="0" aria-labelledby="tab-${id}">${img(`settings-${id}`, `${t.nav.settings}: ${name}`)}</div>`)
      .join('')}</div>
  </div>
</section>

<section id="download" class="get">
  <div class="head"><h2>${esc(download.h2)}</h2><p>${esc(download.p)}</p></div>
  <div class="ways">
    <div>
      <h3>${esc(download.desktop)}</h3>
      <p>${esc(download.desktopText)}</p>
      <p><a class="button" href="${REPO}/releases/latest">${esc(download.get)}</a></p>
    </div>
    <div>
      <h3>${esc(download.docker)}</h3>
      <pre><code>curl -O https://raw.githubusercontent.com/pablitous/RustySDR/main/compose.yaml
docker compose up -d</code></pre>
      <p>${esc(download.dockerText)}</p>
    </div>
  </div>
  <h3>${esc(download.since)}</h3>
  <dl class="needs">${download.needs.map(([a, b]) => `<div><dt>${esc(a)}</dt><dd>${esc(b)}</dd></div>`).join('')}</dl>
  <p><a href="${guide}">${esc(download.guide)}</a></p>
</section>
</main>
<footer>
  <p>${esc(t.footer[0])}</p>
  <p><a href="${REPO}">${esc(t.footer[1])}</a><a href="${REPO}/issues">${esc(t.footer[2])}</a></p>
</footer>
<script>
{
  // Las pantallas de configuración, de a una. Sin JavaScript se ven todas.
  const tabs = [...document.querySelectorAll('.tabs a')];
  const panels = [...document.querySelectorAll('.panel')];
  const box = document.querySelector('.tabs');
  box.setAttribute('role', 'tablist');
  const pick = (i) => {
    tabs.forEach((t, k) => {
      t.setAttribute('aria-selected', k === i);
      t.tabIndex = k === i ? 0 : -1;
    });
    panels.forEach((p, k) => (p.hidden = k !== i));
  };
  tabs.forEach((t, i) => {
    t.setAttribute('role', 'tab');
    t.setAttribute('aria-controls', panels[i].id);
    panels[i].setAttribute('role', 'tabpanel');
    t.addEventListener('click', (e) => {
      e.preventDefault();
      pick(i);
    });
    t.addEventListener('keydown', (e) => {
      const step = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key];
      if (!step) return;
      e.preventDefault();
      const next = (i + step + tabs.length) % tabs.length;
      pick(next);
      tabs[next].focus();
    });
  });
  pick(0);
}
</script>
</body>
</html>
`;
}

mkdirSync(join(OUT, 'es'), { recursive: true });
writeFileSync(join(OUT, 'index.html'), page(en));
writeFileSync(join(OUT, 'es/index.html'), page(es));
cpSync(join(HERE, 'style.css'), join(OUT, 'style.css'));
cpSync(join(HERE, 'img'), join(OUT, 'img'), { recursive: true });
cpSync(join(HERE, '../web/public/favicon.svg'), join(OUT, 'favicon.svg'));
console.log(`Listo: ${OUT}`);
