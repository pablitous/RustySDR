# Arquitectura de la reescritura en Rust de OpenWebRX+

Dec 20, 2026 · @pablitous

## Resumen y objetivos

Propongo un único binario Rust (**RustySDR**) que hace de servidor SDR y sirve una web GUI nueva en TypeScript; el mismo núcleo se empaqueta como app de escritorio con Tauri 2 y como imagen Docker de un solo contenedor. El DSP en caliente (FFT, demodulación analógica, audio) se escribe en Rust puro; los decodificadores digitales complejos (WSJT, Direwolf, dump1090, etc.) siguen siendo procesos externos opcionales, como hoy.

Objetivos concretos:

- **Rendimiento y simplicidad:** reemplazar Python + pycsdr + csdr + nmux + conectores por un solo proceso Rust con hilos y canales.
- **GUI moderna:** cascada (waterfall) por WebGL2, panel de demodulación claro, tema oscuro/claro, uso cómodo en móvil.
- **Configuración simple:** un solo `config.toml` legible, autodetección de hardware y un asistente de primer arranque en la web.
- **Multiplataforma:** escritorio en Windows, Linux y macOS (instaladores nativos) y servidor web en Docker (amd64 y arm64, Raspberry Pi incluida).
- **Compatibilidad gradual:** misma funcionalidad central que OpenWebRX+ en el MVP; los modos digitales se suman por fases.

Licencia: OpenWebRX+ es **AGPL-3.0**. Si portamos lógica o assets de su código, la reescritura también debe ser AGPL-3.0 (incluye publicar el código del servidor desplegado). Lo asumo así salvo que decidas reescribir sin copiar código.

## Análisis de OpenWebRX+ actual

OpenWebRX+ (commit de [main](https://github.com/0xAF/openwebrxplus) del 17-sep-2026) son unas 44.500 líneas de Python y 11.000 de JavaScript propio, más decenas de binarios externos. La complejidad está en orquestar procesos, no en el DSP en sí.

| Capa | Cómo funciona hoy | Archivos clave | Qué hacemos en Rust |
| --- | --- | --- | --- |
| Fuentes SDR | Un proceso externo por receptor (`rtl_connector`, `soapy_connector`, `sddc_connector`…) entrega IQ por TCP; `nmux` lo reparte. 31 tipos de fuente | `owrx/source/*.py`, `owrx/feature.py` | Driver nativo en proceso: SoapySDR (crate `soapysdr` 0.5) + RTL-SDR directo + rtl\_tcp + archivo IQ |
| DSP | Cadenas de módulos `pycsdr` (C++ con bindings Python) por cliente: Shift, FirDecimate, Bandpass, FmDemod, Agc, Squelch, Fft, LogPower, FftAdpcm | `csdr/chain/*.py`, `owrx/dsp.py` (984 líneas) | Grafo DSP propio en Rust (`rustfft` + filtros propios) |
| Modos | 89 modos (analógicos, digitales, servicios). Los digitales llaman binarios externos: wsjtx, direwolf, dump1090, dumphfdl, rtl\_433, multimon, dream, nrsc5… | `owrx/modes.py`, `csdr/module/*.py` | Analógicos y los simples (CW, RTTY, PSK31) nativos; el resto como plugins de proceso externo |
| Protocolo | Un solo WebSocket (`/ws/`), handshake de texto, JSON para control y frames binarios con 1 byte de tipo | `owrx/connection.py`, `htdocs/openwebrx.js` | Protocolo v2 tipado (ver más abajo) |
| Frontend | jQuery 3.2, Bootstrap, un `openwebrx.js` de 1.829 líneas con estado global; cascada en canvas 2D; AudioWorklet | `htdocs/`, `htdocs/lib/*.js` | SPA nueva en TypeScript con WebGL2 |
| Configuración | `config_webrx.py` (388 líneas de Python), `settings.json`, migraciones, panel admin con 36 secciones de formulario | `owrx/config/*.py`, `owrx/controllers/settings/` | `config.toml` + asistente + panel reducido |
| Servicios | Decodificación en segundo plano, mapa, reportes PSKReporter/WSPRnet/APRS-IS, MQTT, chat | `owrx/service/`, `owrx/reporting/`, `owrx/map.py` | Fase 3 |

### Protocolo actual (verificado en el código y con REA)

REA (`rea analyze-javascript-application`) confirmó que el frontend abre un único `WebSocket` (`openwebrx.js:1298`). El flujo es:

1. Cliente envía `SERVER DE CLIENT client=openwebrx.js type=receiver` (o `type=map`); servidor responde `CLIENT DE SERVER server=openwebrx version=…`.
2. Mensajes de texto JSON del cliente: `dspcontrol` (parámetros y `start`), `setsdr`, `selectprofile`, `setfrequency` (con `magic_key` opcional), `connectionproperties`, `sendmessage` (chat).
3. Mensajes JSON del servidor (`{type, value}`): `config`, `receiver_details`, `profiles`, `modes`, `features`, `bookmarks`, `bands`, `smeter`, `metadata`, `secondary_demod`, `cpuusage`, `clients`, `sdr_error`, `backoff`, `chat_message`, entre otros.
4. Frames binarios: byte 0 = tipo. `0x01` FFT principal, `0x02` audio (12 kHz), `0x03` FFT secundaria, `0x04` audio HD (48 kHz). FFT y audio pueden ir comprimidos con IMA-ADPCM.

Lo que conviene mejorar: el estado global del frontend, la falta de versión de protocolo, el ADPCM como única compresión de audio (Opus da mejor calidad a menos bits) y la cantidad de procesos externos solo para leer el receptor.

## Arquitectura propuesta: backend Rust

Un proceso, un workspace de Cargo con crates separados para que el núcleo sea el mismo en servidor y escritorio. El receptor se lee una vez; la FFT de la cascada se calcula una vez y se reparte a todos; cada oyente tiene solo su propia cadena de demodulación.

![Un solo proceso Rust sirve al navegador y a la app de escritorio](arquitectura.png)

El IQ sube desde el hardware a un hilo por receptor; de ahí sale una sola FFT compartida y una cadena DSP por oyente. Los decodificadores externos reciben audio o IQ de esa cadena y devuelven sus resultados al servidor.

| Crate | Responsabilidad | Dependencias principales |
| --- | --- | --- |
| `rsdr-core` | Tipos comunes, perfiles, modos, bandas, bookmarks, bus de eventos | `serde`, `tokio` |
| `rsdr-device` | Trait `SdrDevice` con drivers: SoapySDR, RTL-SDR nativo, rtl\_tcp, archivo IQ, dispositivo simulado para tests | `soapysdr`, `rtlsdr` |
| `rsdr-dsp` | FFT, filtros, decimación, demoduladores, AGC, squelch, reducción de ruido | `rustfft`, `realfft`, SIMD con `std::simd`/`wide` |
| `rsdr-codec` | Opus para audio, ADPCM (compatibilidad), compresión de FFT | `opus` (libopus) |
| `rsdr-decoders` | Plugins de decodificadores externos (procesos hijos con stdin/stdout) | `tokio::process` |
| `rsdr-server` | HTTP, WebSocket, auth, API REST, servir la SPA embebida | `axum`, `tower-http`, `rust-embed` |
| `rsdr-config` | Carga y validación de `config.toml`, recarga en caliente, migración desde OpenWebRX+ | `figment`, `toml` |
| `apps/rustysdr` | Binario servidor (CLI y Docker) | — |
| `apps/desktop` | App Tauri que arranca `rsdr-server` embebido | `tauri` 2.x |

Modelo de concurrencia:

- **Hilo dedicado por receptor** que lee IQ del driver (bloqueante) y publica bloques en un canal de difusión sin copias (`Arc<[Complex32]>`).
- **Tarea FFT por receptor** que calcula la cascada a N fps y la difunde a todos los clientes suscritos con `tokio::sync::broadcast`.
- **Cadena DSP por cliente** en el pool de `rayon` o un hilo propio: desplazamiento de frecuencia, decimación, demodulación, resampleo, codificación Opus.
- **Tareas async** (Tokio) para la red: WebSocket por cliente con contrapresión; si un cliente va lento se descartan frames de cascada, nunca de audio.
- Los receptores se abren al primer oyente y se cierran tras un tiempo sin uso, igual que hoy, para ahorrar CPU y USB.

## DSP y demoduladores

El DSP propio en Rust cubre todo lo que hoy hace pycsdr en el camino del audio y la cascada; lo que es un programa aparte en OpenWebRX+ sigue siendo un programa aparte, envuelto en un plugin.

Recomiendo **no** basar el núcleo en [FutureSDR](https://github.com/FutureSDR/FutureSDR) (0.6.0): es potente pero su API cambia entre versiones y su runtime agrega una capa que no necesitamos para cadenas lineales. Sí lo uso como referencia y podemos tomar bloques sueltos. Las cadenas son lineales y cortas, así que un trait simple alcanza:

```rust
trait Block<I, O> {
    fn process(&mut self, input: &[I], output: &mut Vec<O>);
}
```

| Fase | Nativo en Rust | Proceso externo (plugin) |
| --- | --- | --- |
| MVP | Cascada (FFT con ventana, log-power, promedio), AM, SAM, NFM, WFM estéreo con de-énfasis, USB/LSB, CW, AGC, squelch, reducción de ruido espectral, S-meter | — |
| Fase 2 | RDS, RTTY, PSK31/63, CW decoder, SSTV, FAX, POCSAG | FT8/FT4/WSPR (wsjtx `jt9`), APRS/Packet (direwolf), DMR/YSF/D-Star (digiham + codecserver) |
| Fase 3 | — | ADS-B (dump1090), HFDL, VDL2, ACARS, ISM (rtl\_433), DRM (dream), HD Radio (nrsc5), DAB, sondas, LoRa/Meshtastic |

Cada plugin declara en un manifiesto: binario requerido, formato de entrada (IQ o audio, tasa de muestreo), y cómo parsear su salida a eventos JSON. Así la GUI muestra solo los modos cuyo binario existe, como hoy hace `owrx/feature.py`, pero sin código Python por modo.

## Protocolo cliente-servidor

Se mantiene la idea buena del original (un WebSocket, control en JSON, datos en binario) pero con versión, tipos generados y mejor compresión.

- **Transporte:** WebSocket en `/api/v2/ws`. Primer mensaje `hello` con versión de protocolo y capacidades (Opus, WebGL2). El servidor responde `welcome` con la configuración pública.
- **Control (texto JSON):** mensajes tipados en Rust con `serde` y exportados a TypeScript con `ts-rs`, así el frontend y el backend nunca se desincronizan. Ejemplos: `tune {offset_hz, mode, low_cut, high_cut}`, `select_profile`, `set_squelch`, `subscribe {waterfall, audio, decoders}`.
- **Datos (binario):** cabecera de 8 bytes (tipo, flags, número de secuencia, timestamp corto) + payload.

| Tipo | Contenido | Formato |
| --- | --- | --- |
| `0x01` | Fila de cascada | `u8` cuantizado (0–255 sobre rango dB enviado en `welcome`); ¼ del tamaño de `f32` sin pérdida visible |
| `0x02` | Audio | Opus 48 kHz mono/estéreo en frames de 20 ms; ADPCM o PCM como alternativa |
| `0x03` | Cascada secundaria (modos digitales) | igual que `0x01` |
| `0x05` | Muestras IQ recortadas (opcional, para decodificar en el navegador) | `i16` |

- **API REST** aparte (`/api/v2/...`) para lo que no es tiempo real: estado, receptores, bookmarks, configuración de admin, métricas Prometheus.
- **Compatibilidad:** opcionalmente un adaptador del protocolo antiguo en `/ws/` para clientes existentes (apps de terceros y el mapa). Lo dejo como decisión abierta.

## Frontend moderno

SPA en **TypeScript + Svelte 5 + Vite**, compilada a archivos estáticos que el binario Rust embebe; la misma build corre en el navegador y dentro de Tauri. Elijo Svelte por ser liviano y rápido para una UI muy reactiva (frecuencia, S-meter, 30 filas de cascada por segundo); React sería la alternativa si preferís un ecosistema más grande.

| Pieza | Propuesta |
| --- | --- |
| Cascada y espectro | WebGL2: cada fila se sube como textura y un shader aplica la paleta; scroll por desplazamiento de textura. Zoom y arrastre con ratón, rueda y gestos táctiles. Canvas 2D como respaldo |
| Audio | AudioWorklet con buffer de jitter adaptativo; Opus decodificado con WebCodecs `AudioDecoder` (o `opus-decoder` en WASM si el navegador no lo soporta) |
| Sintonización | Clic en la cascada, display de frecuencia editable por dígito, atajos de teclado, pasos por banda, bookmarks visibles sobre la cascada |
| Paneles | Barra superior (receptor, perfil, banda), panel de modo y filtro, panel de decodificadores digitales plegable, mapa en pestaña propia (Leaflet/MapLibre) |
| Diseño | Tema oscuro y claro, diseño adaptable a móvil, accesible por teclado, textos traducibles (español e inglés de entrada) |
| Admin | Asistente de primer arranque + panel de ajustes con 5 secciones (Receptores, Perfiles, Usuarios, Decodificadores, Avanzado) en vez de las 36 actuales |
| Estado | Stores tipados por dominio (`receiver`, `tuning`, `audio`, `decoders`) en vez de variables globales; los tipos del protocolo vienen generados desde Rust |

## Plugins de terceros

Cualquiera puede publicar un plugin y el usuario lo instala sin recompilar RustySDR. Un plugin es una carpeta (o un `.zip`) con un `plugin.toml` que declara nombre, versión, versión mínima de RustySDR, permisos y qué partes trae. Se instala desde el panel de admin (subir archivo o pegar una URL de GitHub Releases) o copiándolo en `/data/plugins` en Docker y en la carpeta de datos de la app en escritorio.

| Tipo | Qué puede hacer | Cómo corre | Aislamiento |
| --- | --- | --- | --- |
| Decodificador externo | Agregar un modo digital (p. ej. un decodificador nuevo) | Proceso hijo que recibe audio o IQ por stdin y emite eventos JSON por stdout | Proceso separado; si se cuelga, RustySDR lo reinicia |
| DSP en WebAssembly | Bloques DSP o decodificadores portables a los 3 sistemas y a Docker sin compilar por plataforma | Módulo `.wasm` dentro de RustySDR con `wasmtime` | Sandbox WASM: sin acceso a disco ni red salvo lo declarado |
| Interfaz web | Paneles, overlays sobre la cascada, temas, atajos | Módulo JS/Web Component que la SPA carga con una API estable (`rustysdr.ui`, `rustysdr.events`) | Corre en el navegador; el admin lo habilita explícitamente |
| Integración | Enviar decodificaciones a servicios (MQTT, webhooks, PSKReporter) | Decodificador externo o WASM suscrito al bus de eventos | Permiso de red declarado en el manifiesto |

- **Permisos visibles:** al instalar, la GUI muestra lo que pide el plugin (red, audio, IQ, disco) y el admin lo acepta.
- **API versionada:** `plugin.toml` declara `api = "1"`; RustySDR rechaza plugins de una API incompatible en vez de romperse.
- **Catálogo opcional:** más adelante, un índice JSON en GitHub con plugins verificados para instalarlos con un clic.
- Los decodificadores propios (FT8, APRS, etc.) se implementan con este mismo sistema, así la API se prueba desde el día uno.

OpenWebRX+ ya tiene plugins de frontend (`htdocs/plugins`); el tipo “Interfaz web” cubre ese caso y suma los de backend, que hoy no existen.

## Configuración simplificada

Todo vive en un `config.toml` con valores por defecto sensatos; un receptor RTL-SDR enchufado debe funcionar sin escribir nada. Si no hay archivo, el servidor arranca el asistente web y lo genera.

```toml
[server]
port = 8073
name = "Mi receptor"
location = { lat = -34.6, lon = -58.4 }

[[receiver]]
id = "rtl"
device = "auto"          # autodetecta por SoapySDR / USB

  [[receiver.profile]]
  name = "FM broadcast"
  center = "98.0 MHz"
  sample_rate = "2.4 MHz"
  mode = "wfm"

  [[receiver.profile]]
  name = "2 m"
  center = "145.0 MHz"
  mode = "nfm"

[decoders]
enabled = ["ft8", "aprs"]  # solo los que tengan su binario instalado
```

- **Unidades legibles** (`"98.0 MHz"`, `"2.4 MHz"`) en lugar de enteros en Hz.
- **Variables de entorno** pisan cualquier valor (`RSDR_SERVER__PORT=8080`), ideal para Docker.
- **Recarga en caliente:** cambiar el archivo o guardar desde el panel aplica sin reiniciar; los errores se muestran con línea y campo.
- **Migración:** comando `rustysdr import-owrx /ruta/settings.json` que convierte una instalación de OpenWebRX+ (receptores, perfiles, bookmarks, usuarios).
- **Usuarios:** un admin creado en el asistente; hash Argon2; oyentes anónimos por defecto, con límite de clientes configurable.

## Empaquetado: escritorio y Docker

Un solo código, dos envoltorios. En los dos el servidor Rust y la SPA son idénticos; cambia solo quién abre la ventana.

| Destino | Cómo se arma | Entregable | Notas |
| --- | --- | --- | --- |
| Windows 10/11 | Tauri 2 (WebView2) con `rsdr-server` dentro del proceso | Instalador `.msi` / NSIS `.exe` | Incluye SoapySDR y driver RTL-SDR (WinUSB vía Zadig documentado) |
| macOS 12+ | Tauri 2 (WKWebView), binario universal Intel + Apple Silicon | `.dmg` firmado y notarizado | Requiere cuenta Apple Developer para firmar |
| Linux | Tauri 2 (WebKitGTK) | `.AppImage`, `.deb`, `.rpm` | Reglas udev para RTL-SDR incluidas |
| Docker | Binario estático + SPA embebida | Imagen multi-arch `amd64`/`arm64` en GHCR | Variante `-full` con decodificadores externos |

En escritorio, la app escucha en `127.0.0.1` por defecto y tiene un interruptor “Compartir en la red” que abre el mismo servidor a la LAN: el escritorio también puede publicar.

Docker en una línea:

```yaml
# compose.yaml
services:
  rsdr:
    image: ghcr.io/<usuario>/rsdr:latest
    ports: ["8073:8073"]
    devices: ["/dev/bus/usb:/dev/bus/usb"]
    volumes: ["./data:/data"]     # config.toml, usuarios, bookmarks
    restart: unless-stopped
```

- Imagen base `debian:stable-slim` con `libsoapysdr` y módulos; objetivo menos de 80 MB la básica (la actual `openwebrxplus-full` pesa varios cientos de MB por los decodificadores).
- Healthcheck en `/api/v2/health`, logs en JSON a stdout, usuario no root.
- CI en GitHub Actions: matriz de builds Tauri para los 3 sistemas y `docker buildx` multi-arch, con releases automáticos por tag.

## Plan por fases, riesgos y decisiones abiertas

El proyecto vive en `D:\desarrollo\rust-sdr-2027` con esta estructura: `crates/` (núcleo), `apps/rustysdr` (servidor), `apps/desktop` (Tauri), `web/` (SPA), `docker/`, `docs/`.

1. **Fase 0 – Esqueleto (1–2 semanas):** workspace Cargo, SPA vacía embebida, CI de 3 sistemas + Docker, dispositivo simulado que genera señales de prueba. Criterio: la app abre en Windows y en Docker y muestra una cascada sintética.
2. **Fase 1 – MVP receptor (4–6 semanas):** RTL-SDR y SoapySDR, cascada WebGL2, AM/FM/WFM/SSB/CW con audio Opus, perfiles, bookmarks, varios oyentes, `config.toml` + asistente. Criterio: reemplaza a OpenWebRX+ para escucha analógica.
3. **Fase 2 – Digitales comunes:** plugins FT8/FT4/WSPR, APRS, DMR/YSF, RDS, RTTY/PSK; importador de OpenWebRX+; admin completo; instaladores firmados.
4. **Fase 3 – Paridad avanzada:** mapa, servicios en segundo plano, reportes (PSKReporter, WSPRnet, APRS-IS), ADS-B, HFDL, DRM, DAB, MQTT, chat.

| Riesgo | Impacto | Mitigación |
| --- | --- | --- |
| Calidad del DSP propio inferior a csdr | Audio peor que el original | Tests comparando salida contra pycsdr con grabaciones IQ reales |
| Drivers SDR en Windows y macOS | Instalación difícil para usuarios | Empaquetar SoapySDR y módulos en el instalador; guía de Zadig |
| Decodificadores externos no existen en Windows/macOS | Menos modos en escritorio | Mostrar solo lo disponible; priorizar puertos nativos de los más usados |
| Firma de código (Apple, Windows SmartScreen) | Avisos de seguridad al instalar | Cuenta Apple Developer y certificado de firma antes de Fase 2 |
| Alcance: 89 modos | Proyecto interminable | MVP estricto; cada modo nuevo es un plugin independiente |

Decisiones para que revises:

- [ ] Licencia AGPL-3.0 (recomendado, por derivar de OpenWebRX+) o reescritura limpia con otra licencia.
- [ ] Svelte (recomendado) o React para el frontend.
- [ ] Mantener compatibilidad con el protocolo WebSocket antiguo o solo el nuevo v2.
- [x] Nombre definitivo: **RustySDR** (ejecutable `rustysdr`).
- [ ] Qué hardware tenés para probar (RTL-SDR, SDRplay, HackRF…), para priorizar drivers.

## Fuentes

- [OpenWebRX+ en GitHub](https://github.com/0xAF/openwebrxplus) (rama main, revisada el 20-dic-2026)
- [REA](https://github.com/morluto/rea) 7.2.0, usado para el análisis estático del frontend
- [Tauri 2](https://v2.tauri.app/release/tauri/v2.12.0/) (línea 2.x vigente)
- [FutureSDR](https://github.com/FutureSDR/FutureSDR) 0.6.0
- [Crate soapysdr](https://docs.rs/crate/soapysdr/latest) 0.5.1
