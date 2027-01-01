# RustySDR

[English](README.md) · **Español**

Receptor SDR web escrito en Rust, inspirado en [OpenWebRX+](https://github.com/0xAF/openwebrxplus). Conecta un receptor USB económico y
lo abre en cualquier navegador: para escuchar desde otro lado, desde el celular, o para compartirlo. La misma aplicación funciona como
**servidor web en Docker** y como **app de escritorio** en Windows, macOS y Linux.

**[Descargar](https://github.com/pablitous/RustySDR/releases/latest)** · [Sitio web](https://pablitous.github.io/RustySDR/es/)

![La banda de FM en RustySDR: espectro, cascada y controles](site/img/es/fm.webp)

## Qué hace

**Escuchar.** Cascada en vivo, AM, SAM, NFM, WFM, USB, LSB y CW, cada oyente en su frecuencia. Filtro que se arrastra, reducción de ruido,
squelch automático, RDS en FM y el nombre de las emisoras de onda corta que están al aire. Se puede [volver atrás](#volver-atrás-en-el-tiempo)
unos minutos, [grabar y escanear](#grabar-y-escanear).

![Onda corta, con las emisoras que figuran al aire](site/img/es/shortwave.webp)

**Decodificar 50 modos digitales**, con los mensajes al lado de la cascada:

| | |
| --- | --- |
| Radioaficionados | FT8, FT4, WSPR, JT65, JT9, Q65, FST4, FST4W, MSK144, JS8, APRS |
| Morse y texto | CW, RTTY, PSK31, PSK63, NAVTEX, y skimmers de CW y RTTY |
| Aviones | ADS-B, UAT 978, ACARS, VDL2, HFDL, SELCAL |
| Barcos | AIS, DSC en HF y VHF |
| Voz digital | DMR, YSF, D-Star, NXDN, P25, TETRA, M17 ([cuáles se oyen](#radio-digital-dmr-ysf-d-star-nxdn-p25-tetra-y-m17)) |
| Imágenes | SSTV, fax meteorológico, satélites Meteor-M |
| Sensores y redes | LoRa (APRS, Meshtastic, MeshCore, LoRaWAN), sensores ISM, radiosondas |
| Pagers y alertas | POCSAG, FLEX, EAS, DTMF y cinco tonos |

![Barcos recibidos por AIS](site/img/es/ais.webp)

**Verlo en el mapa.** Estaciones, barcos, aviones, globos y satélites. El receptor puede seguir decodificando solo cuando no hay nadie, y
llevar [estadísticas](#estadísticas) de lo que se recibe.

![Mapa de las estaciones recibidas en 24 horas](site/img/es/map.webp)

![Estadísticas de recepción](site/img/es/statistics.webp)

**Seguir satélites.** Muestra los [próximos pases](#próximos-pases-y-recepción-automática) y puede recibirlos solo.

![Próximos pases de satélites](site/img/es/satellites.webp)

**Compartir el receptor.** Un enlace con lo que se ve y se escucha, chat, límites de visitas, contraseña y bloqueos. Anda también
[en el celular](#en-el-celular).

<p>
<img src="site/img/es/phone.webp" width="260" alt="El receptor en un celular">
<img src="site/img/es/phone-map.webp" width="260" alt="El mapa en un celular">
</p>

**Configurar todo desde la web**, sin editar archivos. [Todas las pantallas](https://pablitous.github.io/RustySDR/es/#settings) están en el
sitio.

![Configuración: visitantes y chat](site/img/es/settings-visitors.webp)

## Guía

- **Empezar:** [Descargar](#descargar) · [Docker](#docker) · [RTL-SDR](#usar-tu-rtl-sdr) · [Otros SDR](#usar-otros-sdr-soapysdr) · [Configuración](#configuración-desde-la-web)
- **Escuchar:** [Filtro, bandas y favoritos](#filtro-bandas-y-favoritos) · [Celular](#en-el-celular) · [Ruido](#reducción-de-ruido) · [RDS](#fm-comercial-rds) · [Volver atrás](#volver-atrás-en-el-tiempo) · [Grabar y escanear](#grabar-y-escanear) · [Colores](#temas-de-color)
- **Decodificar:** [FT8, APRS, AIS y mapa](#ft8-wspr-js8-aprs-ais-y-mapa) · [Texto](#modos-de-texto-cw-rtty-psk31-y-navtex) · [SSTV](#imágenes-sstv) · [Fax](#fax-meteorológico) · [Meteor](#satélites-meteorológicos-meteor) · [Radio digital](#radio-digital-dmr-ysf-d-star-nxdn-p25-tetra-y-m17) · [Pagers](#pagers-pocsag-y-flex) · [Aviones](#aviones-ads-b-acars-vdl2-y-hfdl) · [Llamadas y alertas](#llamadas-y-alertas-dsc-selcal-tonos-y-eas) · [Radiosondas](#globos-meteorológicos-radiosondas) · [LoRa](#lora-aprs-meshtastic-meshcore-y-otras-redes) · [Sensores](#sensores-ism)
- **Servidor:** [Visitantes y chat](#visitantes-y-chat) · [Segundo plano](#segundo-plano) · [Grabaciones](#grabaciones-en-el-servidor) · [Reportes](#reportes-pskreporter-wsprnet-aprs-is-y-mqtt) · [API](#api-para-otros-programas) · [Estadísticas](#estadísticas) · [Audio](#compresión-del-audio) · [Equipo de radio](#sintonizar-a-la-par-con-un-equipo-de-radio) · [Agregados](#agregados-propios) · [Idiomas](#idiomas)
- [**Desarrollo**](#desarrollo)

## Descargar

Los instaladores para Windows, macOS y Linux están en [Releases](https://github.com/pablitous/RustySDR/releases/latest),
y la imagen de Docker, en `ghcr.io/pablitous/rustysdr` (ver [Docker](#docker)).

Los instaladores todavía no están firmados. En Windows, si aparece el aviso azul: **Más información → Ejecutar de todas formas**.
En macOS, la primera vez hay que autorizarlo en **Ajustes del Sistema → Privacidad y seguridad → Abrir igualmente**.

### Sistemas compatibles

| | Desde |
| --- | --- |
| Windows | 10, de 64 bits |
| macOS | 12.3 (Monterey), Intel o Apple Silicon |
| Linux | Ubuntu 22.04, Debian 12 o equivalentes, en PC de 64 bits |
| Docker | PC (amd64) o ARM de 64 bits (arm64) |
| Navegador, para la versión web | Safari 15.4, Chrome o Edge 111, Firefox 114 |

La app usa el motor web del sistema: en un Linux más viejo puede abrir en negro, y macOS avisa que no es compatible.

## Docker

```bash
docker compose up -d
# abrir http://localhost:8073
```

Usa la última versión publicada, para PC o ARM de 64 bits (Raspberry Pi). Para actualizar:
`docker compose pull && docker compose up -d`. Para compilar la imagen con el código de la carpeta: `docker compose up -d --build`.

La configuración vive en `./data/config.toml` (ver [config.example.toml](config.example.toml)).
Cualquier valor se puede pisar con variables de entorno: `RSDR_SERVER__PORT=8080`, `RSDR_SERVER__NAME="Mi receptor"`.

## Usar tu RTL-SDR

RustySDR habla directo con el RTL-SDR por USB (no necesita librtlsdr ni SoapySDR) y reconoce el RTL-SDR Blog V4,
incluido su upconverter para HF. Con `device = "auto"` usa el primero que encuentre.

- **Windows:** instalá el driver WinUSB con [Zadig](https://zadig.akeo.ie): Options → List All Devices,
  elegí "Bulk-In, Interface (Interface 0)", driver WinUSB, "Replace Driver". Se hace una sola vez.
- **Linux:** dale permisos USB a tu usuario (regla udev o grupo `plugdev`, ver `compose.yaml`). Si el driver de TV del
  kernel tomó el RTL-SDR, RustySDR se lo saca al abrirlo.
- **macOS:** funciona sin instalar nada.

Si el RTL-SDR está en otra máquina, compartilo con `rtl_tcp` y usá `device = "rtl_tcp:IP:1234"`.

## Usar otros SDR (SoapySDR)

Con [SoapySDR](https://github.com/pothosware/SoapySDR) 0.8 se pueden usar SDRplay, Airspy, HackRF, LimeSDR, PlutoSDR,
BladeRF, USRP y cualquier otro equipo que tenga un módulo. RustySDR busca la biblioteca al usarla: no hace falta para
compilar ni para el RTL-SDR.

1. Instalá SoapySDR y el módulo de tu equipo, y comprobá que `SoapySDRUtil --find` lo vea.
   - **Linux (Debian/Ubuntu):** `apt install libsoapysdr0.8 soapysdr-tools soapysdr0.8-module-airspy` (o el tuyo).
   - **Windows:** el instalador de [PothosSDR](https://downloads.myriadrf.org/builds/PothosSDR/).
   - **macOS:** `brew install soapysdr` y el módulo del equipo. Para SDRplay, ver [más abajo](#sdrplay-en-mac).
   - **Docker:** la imagen ya trae Airspy, BladeRF, HackRF, LimeSDR, Red Pitaya y SoapyRemote.
   - **SDRplay:** necesita además su API, que es cerrada y se baja de su sitio, y el módulo SoapySDRPlay3.
2. En Configuración → Receptores, elegí **SoapySDR** y después el equipo. Aparecen sus antenas, sus etapas de ganancia y
   sus anchos de banda.

Si el equipo no tiene el ancho de banda de un perfil, RustySDR usa el siguiente más grande y lo convierte. Si la
biblioteca está en otra carpeta, indicala con la variable `RSDR_SOAPY_LIB`.

Este driver está probado contra una biblioteca simulada, todavía no con equipos reales.

### SDRplay en Mac

Los RSP (RSP1, RSP1A, RSP2, RSPduo, RSPdx…) no andan con solo enchufarlos: necesitan SoapySDR, el módulo SoapySDRPlay3 y la API de
SDRplay. Hace falta RustySDR 0.1.2 o más nuevo.

**Mac con Intel:**

1. Instalá [MacPorts](https://www.macports.org/install.php) para tu versión de macOS.
2. En la Terminal: `sudo port install SoapySDRPlay3`. Instala también SoapySDR y la API de SDRplay.
3. Reiniciá la Mac con el equipo enchufado y ejecutá `SoapySDRUtil --find`. Tiene que aparecer con `driver = sdrplay`; si no
   aparece, el problema está en la instalación y no en RustySDR.
4. En RustySDR: Configuración → Receptores → **SoapySDR**, y elegí el equipo. No se elige solo: `device = "auto"` busca nada más que
   RTL-SDR.

**Mac con Apple Silicon:** el paquete de la API que trae MacPorts es solo para Intel. Hay que instalar la
[API de SDRplay](https://www.sdrplay.com/api/) y SoapySDR (`brew install soapysdr`), y compilar el módulo
[SoapySDRPlay3](https://github.com/pothosware/SoapySDRPlay3). Después, los pasos 3 y 4.

Si RustySDR no lo encuentra, el motivo aparece al elegir SoapySDR: «no está instalado» o «no se pudo cargar», con el detalle.

## Configuración desde la web

Botón **Configuración** arriba a la derecha (o `http://localhost:8073/settings`). Ahí se elige el hardware
(RTL-SDR por USB, rtl_tcp o simulado), la ganancia (automática/AGC o fija), la corrección en ppm, el bias-T,
y los perfiles de cada receptor (2 m, 40 m, FM…): frecuencia central, ancho de banda, modo inicial,
frecuencia inicial y paso de sintonía. **Guardar y aplicar** reescribe `config.toml` y reinicia los receptores
sin cortar el servidor; solo la dirección, el puerto y la compatibilidad con OpenWebRX piden reiniciar.

### De quién es y dónde está

En **Configuración → General** se cargan la señal distintiva o licencia, el nombre o apodo y la ubicación. El punto se marca en el
mapa o se busca por dirección; la **ciudad, provincia y país** y la **altura sobre el nivel del mar** se completan solas, y se pueden
corregir. Con eso, los visitantes ven los datos en la barra de arriba, junto con el cuadro (`GF05te`): en pantallas más
chicas, al pie, y en el celular, dentro del menú. También van al mapa y a los listados públicos. Todo es opcional, y el punto puede
ser uno cercano.

Las direcciones y ciudades salen de [OpenStreetMap](https://www.openstreetmap.org/copyright) (Nominatim) y la altura, de
[Open-Meteo](https://open-meteo.com/) (Copernicus DEM), que es gratis para uso no comercial. Las consultas las hace el navegador de
quien configura, y solo al buscar o al marcar un punto. Con `server.geocoder` se elige otro servidor compatible con Nominatim, o
ninguno (`""`).

Al actualizar RustySDR, los perfiles por defecto nuevos se agregan solos al final de la lista. Los que ya tenés no se tocan, y
los que borraste no vuelven. Un receptor que solo tiene perfiles propios queda como está.

La configuración está protegida con usuario y contraseña (`users.json`, junto a `config.toml`; mismo formato
que OpenWebRX+, así que se puede copiar el de una instalación existente). El primer usuario se crea:

- entrando a la pantalla de configuración **desde la misma computadora** (`http://127.0.0.1:8073/settings`), o
- por consola: `rustysdr user add admin` (en Docker: `docker compose exec rustysdr rustysdr user add admin`).

Otros comandos: `rustysdr user list`, `rustysdr user passwd <nombre>`, `rustysdr user remove <nombre>`.

## Filtro, bandas y favoritos

La **curva amarilla** sobre la escala es el filtro, con sus dos cortes en Hz. En USB, LSB, CW, AM, SAM y NFM se puede
correr sin cambiar la frecuencia sintonizada, para esquivar una señal vecina:

- arrastrando la curva (desde el medio se corre entera; desde un borde cambia solo ese lado), o
- con la **rueda sobre el espectro** o la escala. Sobre la cascada, la rueda sigue cambiando la frecuencia.
- El **clic del medio** vuelve al filtro normal del modo. **Ctrl+rueda** hace zoom.

La casilla **Espectro** lo muestra u oculta (sin él, la cascada usa todo el alto y el filtro se mueve desde la curva).
Las casillas **Bandas** y **Favoritos** muestran u ocultan el plan de bandas y las frecuencias conocidas (amarillo:
favoritos; verde: modos digitales); un clic en una la sintoniza. Son los que trae OpenWebRX+
([origen](crates/rsdr-server/data/openwebrxplus/README.md)), según la región ITU de la ubicación configurada.

### Emisoras de onda corta

La casilla **Emisoras** marca en celeste las que están al aire en este momento, y sobre la cascada dice cuáles transmiten en la
frecuencia sintonizada: nombre, idioma, desde dónde, hacia dónde y hasta qué hora. En el **Mapa** se ven las plantas
transmisoras, con un buscador por nombre, idioma, país o frecuencia; al tocar una frecuencia se sintoniza en el receptor. El escáner
también las recorre, si están a la vista.

Los horarios son los de [EiBi](http://www.eibispace.de/), que son de uso libre. El servidor los baja la primera vez que alguien
prende la casilla y después una vez por semana (`eibi.csv`, junto a `config.toml`). Que una emisora figure no asegura que se
la reciba. El modo no viene en la lista: es AM en radiodifusión y USB en las bandas de barcos y aviones.

### Compartir lo que se está viendo

El botón de compartir, al lado de la frecuencia, arma un enlace. Puede llevar **todo como lo ves** (perfil, frecuencia, modo,
filtro, paso, squelch, reducción de ruido, volumen, zoom, contraste, colores, idioma, qué se muestra y si estás escuchando) o
**solo la sintonía**. Lo que trae el enlace vale para esa visita: no cambia lo que cada uno tiene guardado. Si hay que cambiar el
perfil y hay otras personas conectadas, antes pregunta.

La dirección también se puede escribir a mano, y cambiarla no corta el audio. Todo es opcional, y lo que no está no se toca:

| Dirección | Qué hace |
|---|---|
| `/#freq=7.1` | Va a 7,1 MHz y deja el modo como está. Si el perfil no llega, pasa a uno que sí |
| `/#freq=7.1&mode=lsb` | También cambia el modo |
| `/#profile=VHF+marina&freq=156.8` | Elige el perfil por su nombre |

Las direcciones de antes, como `/?freq=9420000&mode=am` (en Hz), siguen andando.

### Elegir el perfil

La lista de perfiles tiene un buscador que filtra mientras escribís: por nombre, por modo o por frecuencia. Con una frecuencia
muestra los perfiles que la cubren, y cada cifra achica el rango: `14` son los de 14 MHz y también los de 140 a 149; `14.2`, solo los
que llegan a 14,2. También entiende rangos (`7-10`) y kHz (`7074`). Con las flechas y Enter se elige sin usar el mouse.

### Favoritos propios

El botón de la cinta, al lado de la frecuencia, guarda lo que estás escuchando con un nombre y una nota. Los tuyos se ven en rosa
sobre el espectro y en la lista del botón; si uno queda fuera de la banda visible, al elegirlo se pasa solo a un perfil que lo
incluya. Hay que iniciar sesión: se guardan en el servidor (`bookmarks.json`), así están también en el celular. Los ve solo su
dueño, salvo los marcados con «Que lo vean todos».

## En el celular

La misma página se acomoda sola a la pantalla:

- **Tocar** la cascada sintoniza; **◀ ▶** mueven la frecuencia de a un paso (mantenerlos apretados repite).
- **Pellizcar** con dos dedos hace zoom, y con zoom, arrastrar mueve la vista.
- El filtro se corre arrastrando la curva amarilla.
- El botón de los controles deslizantes, abajo a la derecha, abre filtro, paso, squelch, reducción de ruido y volumen. Los botones **SQ** (squelch) y **NR**
  (reducción de ruido) pasan por tres estados: apagado, a mano y automático. Mover el control deslizante lo pone a mano.
- El menú (las tres rayas) tiene el perfil, el mapa, la configuración, el idioma y qué partes se muestran.
- **Ahorro de datos** (en el menú) viene prendido: la cascada llega con el detalle justo para la pantalla y se pausa con
  la página oculta, mientras el audio sigue. Vale también para el ancho de banda de tu servidor.

## Reducción de ruido

El botón **NR** baja el ruido de fondo en SSB, AM, FM angosta y CW. A mano, el control deslizante elige cuánto (15 dB es un buen
punto de partida); en automático se ajusta solo a la señal: a las débiles las limpia más y a las fuertes casi no las toca. En la voz se mezclan un filtro que sigue el ruido de cada frecuencia y una red neuronal
([RNNoise](https://github.com/xiph/rnnoise), en su [versión para Rust](https://github.com/jneem/nnnoiseless)); en CW se usa
solo el filtro. Se procesa en el servidor, agrega 32 ms de retraso y cada oyente lo prende por su cuenta. Los
decodificadores reciben siempre el audio original. No es para música: los tonos largos se van apagando.

## FM comercial: RDS

Al escuchar una FM en **WFM**, sobre el espectro aparecen el nombre de la radio, el tipo de programa y el texto que manda, que suele
ser la canción. No hay que elegir nada: si la radio transmite RDS y llega bien, sale en unos segundos (el texto puede
tardar un poco más). Los tipos de programa son los de la norma europea; en Estados Unidos y Canadá usan otra lista.

## Volver atrás en el tiempo

En **Configuración → General** se puede reservar memoria para guardar los últimos minutos de toda la banda (viene apagado). Con eso,
el botón de la flecha circular, al lado de los modos, vuelve 15 segundos cada vez que se toca, y la barra que aparece permite ir a
cualquier momento guardado. Como se guarda la banda entera, se puede oír lo que pasó **en otra frecuencia o en otro modo**, también en
los digitales. **Volver al vivo** termina.

- Cada persona lo usa por separado: los demás siguen en vivo.
- A 2 MHz de ancho se usan unos 250 MB por minuto. Nunca se ocupa más de la mitad de la memoria del equipo.
- Se guarda mientras el receptor está encendido, y se vacía al cambiar de perfil o al minuto de que se fue la última persona.
- Lo que se decodifica volviendo atrás se ve en la lista, pero no va al mapa ni a los reportes.

## Grabar y escanear

**REC** graba lo que estás escuchando y, al parar, descarga un archivo con la hora UTC, la frecuencia y el modo en el nombre.
La grabación se arma en tu navegador: no ocupa lugar en el servidor, y el volumen no la afecta. El formato se elige en
**Configuración → General → Grabaciones**: WAV, MP3, FLAC (igual al WAV, pero más chico) u Opus (el que menos ocupa). Si el navegador
no puede grabar en el elegido, guarda en WAV y avisa.

**IQ** graba la señal sin demodular, para volver a decodificarla o analizarla con SDR#, SDR++, HDSDR, GNU Radio y otros. Viene
apagado: se habilita en **Configuración → General → IQ crudo**, con el ancho máximo (de 12 a 768 kHz) y si pueden usarlo los
visitantes. El botón aparece al lado de REC; mientras graba se puede sintonizar otra cosa. Se descarga un WAV de dos canales
(I y Q) con la frecuencia en el nombre y adentro. A 48 kHz son 12 MB por minuto.

**SCAN** busca señales en la banda visible y se queda en la primera que encuentra; 3 segundos después de que se corta, sigue. Puede
recorrer todos los favoritos, solo los tuyos, o todos los canales según el paso de sintonía. **Saltear** ignora una señal por dos
minutos. Como mira la cascada, revisa todas las frecuencias a la vez, sin sintonizarlas de a una.

## Temas de color

El botón **Colores** cambia los colores de la página (Noche, Negro, Gris, Claro, Verde, Ámbar y Rojo nocturno) y los de la cascada
(diez paletas, entre ellas Turbo, Viridis e Inferno). Cada uno elige los suyos y quedan guardados en su navegador; valen
también para el mapa y la configuración.

## Estado

El botón **Estado** muestra u oculta, abajo a la izquierda, las estadísticas de la conexión y del servidor: audio en
espera, muestras reproducidas, tráfico de audio y total de este navegador, CPU del equipo (con temperatura en Linux) y
oyentes conectados.

## FT8, WSPR, JS8, APRS, AIS y mapa

Elegí **FT8**, **FT4** o **WSPR** en los modos digitales (o un perfil como «FT8 20 m»): el audio USB de cada ciclo
UTC (15 s, 7,5 s o 2 min) se decodifica con los programas de [WSJT-X](https://wsjt.sourceforge.io/wsjtx.html)
(`jt9` y `wsprd`), igual que en OpenWebRX. Los mensajes aparecen en un panel junto a la cascada, y las estaciones
con locator se ubican en el **Mapa** (`/map`), con filtros por modo, banda y período.

![Mensajes de FT8 al lado de la cascada](site/img/es/ft8.webp)

- **Docker:** la imagen ya trae `jt9` y `wsprd`.
- **Windows, macOS, Linux:** instalá WSJT-X; RustySDR lo busca en el PATH y en las carpetas habituales
  (`C:\WSJT\wsjtx\bin`, `/Applications/wsjtx.app`, `/usr/bin`). Si está en otro lado, indicá la carpeta en
  Configuración → General. Ahí también se ve si los encontró.
- El mapa de fondo se elige en una lista: OpenStreetMap, OpenTopoMap, los de Esri (con el satelital), los de CARTO y los de
  Stadia. Cada uno ve el que eligió; el que se ve de entrada se pone en **Configuración → General → Mapa**. Los de CARTO
  y los de Stadia piden una clave, gratuita, que se pone ahí mismo: sin una que sirva, no aparecen en la lista.
- **Cuadros QTH (Maidenhead)** dibuja la grilla de locators, más fina a medida que se acerca el mapa: `GF`, `GF05`, `GF05te`.
- Las estaciones del mapa se guardan 24 h (configurable) en `spots.jsonl`, junto a `config.toml`.
- Se decodifica mientras haya alguien en ese modo, aunque no tenga el audio prendido.

**JT65, JT9, Q65, FST4, FST4W** y **MSK144** andan igual, también con `jt9`. Q65, FST4 y FST4W tienen ciclos de distinta
duración según la banda: se escuchan las más usadas a la vez (Q65: 30A, 60A, 60C y 120E; FST4: 15, 30, 60 y 120 s; FST4W:
120 y 300 s).

**JS8** (conversaciones por teclado, como [JS8Call](https://github.com/js8call/js8call)) se decodifica dentro de RustySDR,
en sus cuatro velocidades a la vez. Los textos largos van en varios ciclos: cada parte se muestra al llegar, con el
indicativo de quien la manda adelante, en gris.

**APRS** (modo «APRS», sobre NFM; perfil «APRS 2 m» en 144,930 MHz) se decodifica dentro de RustySDR, sin
programas externos: demodulador AFSK 1200 baudios, tramas AX.25 y paquetes APRS (posiciones normales,
comprimidas y Mic-E, objetos, ítems, estado, mensajes y clima). Las estaciones aparecen en el mapa en su
posición exacta, con el dibujo de su símbolo (auto, casa, repetidora, estación meteorológica…).

**AIS** (modo «AIS»; perfil «AIS (barcos)» centrado en 162 MHz) también se decodifica en Rust: los dos canales
(161,975 y 162,025 MHz) a la vez, directo del IQ del receptor, sin importar dónde estés sintonizado dentro del
perfil. Se interpretan posiciones de clase A y B, datos del barco (nombre, indicativo, tipo, destino), estaciones
base y boyas. En el mapa cada barco es una flecha que apunta a su rumbo. Cada mensaje se muestra también como
sentencia NMEA `!AIVDM`.

El panel de mensajes de los modos digitales se oculta y se vuelve a abrir con la pestaña de su borde izquierdo
(la decodificación sigue aunque esté cerrado).

## Modos de texto: CW, RTTY, PSK31 y NAVTEX

Se decodifican dentro de RustySDR, sin programas aparte, y el texto aparece en el panel de la derecha. Hay que
sintonizar el **centro** de la señal; conviene acercar el zoom.

| Modo | Uso | Precisión necesaria |
| --- | --- | --- |
| CW Decoder | Telegrafía (Morse), de 8 a 45 palabras por minuto | unos 60 Hz: se ajusta solo al tono más fuerte |
| RTTY 45/170 | Radioaficionados | unos 20 Hz, entre los dos tonos |
| RTTY 50/450 | Servicio meteorológico alemán (por ejemplo 10.100,8 kHz) | unos 20 Hz, entre los dos tonos |
| RTTY 50/85 | Otros servicios | unos 20 Hz, entre los dos tonos |
| PSK31 / PSK63 | Radioaficionados (por ejemplo desde 14.070 kHz) | unos 30 / 60 Hz: se ajusta solo a la señal más fuerte |
| NAVTEX | Avisos a los barcos (518 y 490 kHz, 4.209,5 kHz) y demás SITOR-B | unos 20 Hz, entre los dos tonos |

En NAVTEX, `_` marca un carácter que llegó dañado y no se pudo corregir.

### Toda la banda a la vez: los skimmers

**CW Skimmer** y **RTTY Skimmer** (45 baudios, 170 Hz) leen a la vez todas las estaciones que haya hasta 22 kHz para cada
lado de la frecuencia sintonizada. El panel las muestra ordenadas por frecuencia, con el indicativo de quien transmite,
si se pudo reconocer, y lo último que mandó. Al tocar una se la sintoniza y pasa a CW Decoder o a RTTY 45/170. Hace falta un
perfil de 200 kHz o más. Dos estaciones de CW a menos de unos 100 Hz pueden aparecer como una sola.

## Imágenes: SSTV

**SSTV USB** (por ejemplo 14.230 kHz), **SSTV LSB** (7.171 y 3.845 kHz) y **SSTV FM** (2 m, y la Estación Espacial en
145.800 kHz cuando transmite) reciben imágenes sin programas aparte. No hay que elegir el formato: se reconoce solo
(Martin, Scottie, Robot y PD), se corrigen hasta 150 Hz de error de sintonía y la imagen se endereza. Si se sintoniza
con la transmisión empezada, se recibe desde ahí.

La imagen aparece renglón por renglón en el panel de la derecha, y al terminar se guarda como PNG en la carpeta
`images`, junto a `config.toml` (se conservan las últimas 500, y las ven todos los que entran a la web). Las que llegan
muy cortadas, menos de un quinto, no se guardan.

## Fax meteorológico

**Fax** recibe los mapas del tiempo que varias estaciones transmiten en HF (los favoritos traen sus frecuencias, ya
corridas 1,9 kHz como hace falta en USB). La imagen aparece a medida que llega y se guarda como las de SSTV. Una carta
tarda unos 10 minutos. Si se llega con la transmisión empezada se recibe desde ahí, pero el borde puede quedar corrido:
dónde empieza cada renglón se avisa solo al principio. Lo que dura menos de medio minuto no se guarda.

## Satélites meteorológicos: Meteor

**Meteor LRPT** recibe las fotos que los satélites rusos Meteor-M mandan en 137,9 y 137,1 MHz mientras pasan, sin
programas aparte. El perfil «Satélites Meteor» ya viene con las dos frecuencias. La imagen aparece a medida que llega; al
terminar el pase se guardan cada canal en blanco y negro y una versión en colores, junto con las de SSTV.

Cada satélite pasa varias veces por día, unos 10 minutos por vez: los horarios están en **Más → Satélites** (ver abajo). Hace falta una antena para 137 MHz con vista al cielo (una V con dos varillas de 53 cm
alcanza). El corrimiento de frecuencia por la velocidad del satélite se corrige solo. En los pases de sur a norte la imagen
sale cabeza abajo. También anda en segundo plano, así no hay que estar esperando. No se decodifica el modo de 80.000
símbolos por segundo que estos satélites usan a veces.

### Próximos pases y recepción automática

En **Configuración → Satélites** se prende el cálculo de los pases, que viene apagado y necesita la ubicación del receptor. **Más →
Satélites** muestra cuánto falta para el próximo, por qué parte del cielo cruza y los de los próximos tres días; el mapa muestra dónde
están. Vienen cargados los dos Meteor-M en servicio y la Estación Espacial Internacional, y se pueden agregar otros con su número de
NORAD.

Con **Recibirlos automáticamente**, en cada pase el receptor cambia solo al perfil que hace falta, aunque no haya nadie conectado:

- Las imágenes (LRPT y SSTV) quedan con las demás, los paquetes APRS de la Estación van al mapa y los modos que se escuchan se graban en
  **Grabaciones**. La frecuencia se va corrigiendo por la velocidad del satélite.
- Los pases van antes que las grabaciones y el segundo plano. Si hay gente en otro perfil, el pase se pierde, salvo que se elija
  **Cambiar de perfil aunque haya gente**. Si pasan dos a la vez y no entran en el mismo perfil, se recibe el que pasa más alto.
- Las órbitas se bajan de [Celestrak](https://celestrak.org) dos veces por día y quedan en `orbits.json`. No se manda ningún dato del
  receptor: los pases se calculan en tu equipo.

## Radio digital: DMR, YSF, D-Star, NXDN, P25, TETRA y M17

En **DMR** el panel muestra quién habla en cada canal de tiempo, a qué grupo o radio, el nombre que manda la radio si lo
manda, el código de color y si la llamada va cifrada o es de emergencia. Abajo quedan las llamadas anteriores. Anda con
repetidores y en directo; hay que sintonizar el centro de la señal, con hasta unos 2 kHz de error.

En **YSF** (System Fusion, el C4FM de Yaesu) muestra el indicativo de quien habla, a quién llama y el repetidor, también si
se agarra la transmisión empezada.

En **D-Star** (la voz digital de Icom) muestra lo mismo, y además el mensaje corto que manda la radio. Si se agarra la
transmisión empezada, el indicativo puede tardar en aparecer o faltar, porque no todas las radios lo repiten.

En **NXDN** (Kenwood NEXEDGE e Icom IDAS) muestra quién habla y a qué grupo, el número de red (RAN) y si va cifrada.
**NXDN** es el de canales de 6,25 kHz, y **NXDN 12.5k**, el de 12,5. En las redes con canal de control también se ve a
qué canal pasa cada llamada, si se escucha ese canal.

En **P25** (APCO-25, la de policías, bomberos y servicios en América y Oceanía) muestra quién habla y a qué grupo, el código
de la red (NAC) y si va cifrada o es de emergencia. Si se escucha el canal de control de una red, se ve además a qué
frecuencia pasa cada llamada, con un botón para sintonizarla. Es la fase 1: las llamadas de la fase 2, que reparte el canal en dos
tiempos, se ven en el canal de control pero no se pueden oír. En algunos países escuchar a estos servicios está prohibido.

En **TETRA** (la de policías, transportes y empresas en buena parte del mundo) muestra la red, la zona y las antenas vecinas, quién
habla y a qué grupo en cada uno de los cuatro canales de tiempo, y los mensajes cortos: textos, posiciones y estados. Conviene escuchar el
canal de control: desde ahí se ve a qué frecuencia pasa cada llamada. Las redes que cifran la señal, que son muchas, dejan ver
poco más que la red y que alguien habla. La voz no se puede oír, porque su códec no se puede distribuir. En algunos países escuchar a
estos servicios está prohibido.

En **M17**, la radio digital abierta de los radioaficionados, muestra los indicativos y los mensajes de texto, y la voz se
oye sin instalar nada: su códec (Codec 2) es libre y viene incluido.

La **voz** de los demás va comprimida con AMBE o IMBE, un códec propietario que RustySDR no incluye. Para oírla hace falta
[codecserver](https://github.com/jketterl/codecserver), el mismo programa que usa OpenWebRX, con un chip AMBE (por
ejemplo, un dongle USB) o una biblioteca equivalente. Corre en Linux, en la misma máquina o en otra de la red, con el
servidor TCP prendido (`[server:tcp]` en su configuración). Su dirección va en Configuración → General, o en
`config.toml`:

```toml
[decoders]
codecserver = "192.168.1.20:1073"
```

RustySDR solo se conecta mientras alguien escucha uno de estos modos. En DMR, si hablan dos a la vez se oye al primero, o
al canal que elijas con «Solo este». Las llamadas cifradas quedan en silencio. Sin codecserver el panel funciona igual, y en el audio se oye
el zumbido de la señal.

## Pagers: POCSAG y FLEX

En **POCSAG** el panel muestra los mensajes de pagers: la dirección del pager, el texto o los números, y la velocidad, que
se detecta sola (512, 1200 o 2400). Las letras que no se pudieron leer salen como �. Los avisos sin mensaje se ven con el
botón «Avisos».

En **FLEX** es igual (1600, 3200 o 6400). Además se ve a qué pagers va cada mensaje de grupo, y los mensajes largos que
llegan en partes se muestran enteros cuando llega la última.

Los mensajes van sin cifrar y pueden traer datos personales, por ejemplo de hospitales o emergencias. En muchos países no
se pueden divulgar: tenelo en cuenta si tu RustySDR está abierto a otras personas.

## Aviones: ADS-B, ACARS, VDL2 y HFDL

Todos se decodifican dentro de RustySDR, sin programas aparte.

- **ADS-B** (1090 MHz; perfil «ADS-B (aviones)», de 2,4 MHz) lee la posición, la altura, la velocidad, el rumbo, el vuelo
  y el código de cada avión, y lo muestra en la lista y en el mapa, apuntando hacia donde va. Los aviones salen del mapa a
  los 10 minutos y no se guardan. El perfil tiene que estar centrado en 1090 MHz y tener al menos 2 MHz de ancho.
- **UAT 978** es lo mismo para los aviones chicos de Estados Unidos, en 978 MHz; en el resto del mundo no se usa. Necesita
  un perfil centrado ahí, de 2 MHz o más. Los partes del tiempo que manda tierra no se muestran.
- **ACARS** son mensajes de texto cortos entre los aviones y las aerolíneas, en AM (por ejemplo 131,550 MHz). Las letras
  dañadas se corrigen si son pocas; si no, el mensaje no se muestra.
- **VDL2** es la versión digital, más rápida (136,975 MHz y vecinas). Se ven los mensajes ACARS que lleva adentro y los
  avisos de conexión, que a veces traen la posición del avión. Los demás datos de la red no se interpretan.
- **HFDL** es lo mismo en onda corta, y por eso llega de aviones a miles de kilómetros, sobre todo cruzando océanos. Los
  favoritos traen las frecuencias de cada estación de tierra; cada una transmite un aviso cada 32 segundos, así que en
  menos de un minuto se sabe si llega. Muchos mensajes traen la posición, que se ve en el mapa.

En ACARS, VDL2 y HFDL el botón «Sin texto» muestra también las pruebas de enlace y los avisos de las estaciones.

## Llamadas y alertas: DSC, SELCAL, tonos y EAS

- **DSC HF** (por ejemplo 8.414,5 kHz) y **DSC VHF** (canal 70, 156,525 MHz) son las llamadas digitales de los barcos:
  quién llama a quién, en qué canal van a hablar, y los pedidos de socorro, que salen resaltados y con su posición en el
  mapa.
- **SELCAL AM** y **SELCAL USB** muestran el código de cuatro letras con el que las torres llaman a cada avión en HF. Al
  lado se ve qué avión tiene ese código: matrícula, tipo y aerolínea (varios, si lo comparten). La lista es la que publica
  [HFAero](https://github.com/HFAero/HFAero-SELCAL-Database-Releases): el servidor la baja la primera vez que alguien usa
  SELCAL y la actualiza una vez por semana. En Configuración → General la podés actualizar en el momento y cargar tu propio
  CSV, para sumarlo a esa lista o reemplazarla.
- **DTMF/ZVEI** lee los tonos de teléfono y las llamadas de cinco tonos que usan algunos handys (ZVEI, CCIR, EEA y EIA).
- **EAS** lee las alertas de emergencia de las radios de Estados Unidos y Canadá: el tipo, las zonas y hasta cuándo valen.

## Globos meteorológicos: radiosondas

**Sonde** sigue a los globos que los servicios meteorológicos largan una o dos veces por día, casi siempre a las 0 y a las 12
UTC, y que transmiten entre 400 y 406 MHz. Reconoce solo los modelos más comunes: **RS41** (Vaisala), **DFM06, DFM09 y DFM17**
(Graw), **M10 y M20** (Meteomodem) y **MTS01** (Meteosis). El perfil «Radiosondas (globos)» muestra de 401,8 a 404,2 MHz: hay
que sintonizar la señal en la cascada. Las DFM tardan unos segundos más en
aparecer, porque mandan su número de a pedazos.

El panel y el mapa muestran la posición, la altura y hasta dónde llegó, si sube o baja, la velocidad, el rumbo y, según el
modelo, la temperatura, la humedad y la presión. Los formatos se conocen por el trabajo de
[rs1729](https://github.com/rs1729/RS) y de [DF9DQ](https://github.com/einergehtnochrein/ra-firmware).

## LoRa: APRS, Meshtastic, MeshCore y otras redes

**LoRa** recibe las redes de mensajes y de sensores que usan esa modulación. Sintonizá la frecuencia de la red: la velocidad
(SF7 a SF12), el ancho (62,5 a 500 kHz) y de qué red es se reconocen solos.

| Red | Dónde | Qué se lee |
|---|---|---|
| APRS por LoRa | 433,775 MHz (868 MHz en algunos países) | Todo: posiciones, mensajes, clima y estado |
| Meshtastic | 919,875 MHz en la Argentina, 906,875 en Estados Unidos, 869,525 en Europa | Quién le habla a quién, y los canales con la clave pública de fábrica: mensajes, nombres, posiciones y telemetría |
| MeshCore | 910,525, 923,125 u 869,618 MHz, según el país | Los anuncios de los nodos y el canal público; lo privado queda cifrado |
| MeshCom | 433,175 MHz | Mensajes y posiciones |
| LoRaWAN | 915 a 928 MHz, u 868 MHz | Quién transmite y cuánto; el contenido va cifrado con la clave de cada sensor |
| FANET | 920,8 MHz (868,2 en Europa) | Parapentes, aladeltas y estaciones de viento |

Hay dos perfiles: «LoRa APRS 70 cm» y «LoRa 33 cm (Meshtastic)». Si tu red usa otra frecuencia, cambiásela al perfil. Lo que
trae posición se ve en el mapa. Las estaciones de APRS por LoRa también se pasan a APRS-IS, si está activado. Los nombres de
los nodos llegan cada varias horas: mientras tanto se ve su número.

## Sensores: ISM

**ISM** muestra lo que mandan los termómetros, estaciones meteorológicas, sensores de neumáticos, medidores y otros
aparatos de 433, 868 y 915 MHz, con el programa [rtl_433](https://github.com/merbanan/rtl_433). La imagen de Docker ya lo
trae. En una PC, bajalo de [su página](https://github.com/merbanan/rtl_433/releases), descomprimilo e indicá la carpeta en
Configuración → General (o `rtl_433_path` en `config.toml`); si está en el PATH, lo encuentra solo. Escucha 250 kHz
alrededor de la frecuencia sintonizada, o 1 MHz por encima de 800 MHz.

## Visitantes y chat

**Chat** es para los que están conectados. Los usuarios con sesión iniciada aparecen con ✓, y nadie más puede llevar esa marca. Los
mensajes no se guardan en el disco.

Sobre la cascada, las **líneas celestes** marcan qué frecuencias escuchan los demás en ese receptor, y cuántos son si hay más de uno. Un
clic en una línea lleva a esa frecuencia, en el mismo modo. Se ve solo a quien está oyendo o decodificando, sin decir quién es. Cada uno
las oculta con la casilla **Oyentes**, y se apagan para todos en **Configuración → Visitantes y chat**.

En **Configuración → Visitantes y chat** se ve quién está conectado, desde qué dirección y qué escucha. Desde ahí se puede:

- **desconectar** a alguien o **bloquear** su dirección IP, o una red entera, por un tiempo o para siempre (`bans.json`);
- poner **límites**: visitantes a la vez (20), minutos de inactividad (15), conexiones por dirección y minutos por visita. No alcanzan
  a quien inició sesión. La inactividad es no tocar nada en la página, aunque se esté escuchando: un minuto antes de cerrar, pregunta
  si hay alguien. Desde la misma computadora no se aplica;
- mandar un **aviso** a todos y apagar o borrar el chat.

En **Acceso**, en esa misma pantalla, hay más opciones. Vienen todas apagadas y no alcanzan a quien inició sesión:

- **quién puede cambiar de perfil**: cualquiera, un visitante solo si no hay nadie más en ese receptor, o solo quien inició sesión;
- **cascada para los visitantes**: completa, reducida o mínima, para gastar menos conexión de subida;
- **contraseña para escuchar**: hace privado el receptor, incluidos el mapa y `status.json`. Las aplicaciones de OpenWebRX no tienen dónde
  escribirla, así que no entran;
- **volver al primer perfil** cuando se van todos: medio minuto después, y olvidando la última frecuencia. Apagado, el receptor sigue en el
  perfil y la frecuencia que dejó la última persona, también después de reiniciar;
- **horario de visitas** (en UTC): avisa cinco minutos antes de cerrar, y fuera de hora dice cuándo abre;
- **mensaje de bienvenida**, que cada uno ve una vez.

Si RustySDR está detrás de un proxy inverso (nginx, Caddy, Cloudflare…), activá **Hay un proxy inverso**: si no, todos los visitantes
aparecen con la dirección del proxy. No se puede bloquear la dirección propia, y desde la misma máquina siempre se puede entrar.

## Segundo plano

RustySDR puede seguir decodificando cuando no hay nadie conectado: junta barcos, aviones, FT8, WSPR, APRS y demás, y al entrar
al mapa ya están. Se prende en **Configuración → Receptores → Segundo plano**, eligiendo qué perfiles escuchar y en qué
horario (UTC). Viene apagado, porque deja el receptor encendido todo el tiempo.

- Con **Todos los modos de la banda** se decodifican a la vez todos los que entran en el perfil: en «FT8 20 m», también FT4,
  WSPR y JS8. Cada uno usa cerca de un 2 % de un núcleo, más lo que tarda WSJT-X en cada ciclo.
- Si hay **varios perfiles a la misma hora, se turnan** (10 minutos cada uno, configurable).
- **Las personas tienen prioridad:** cuando alguien se conecta, el receptor vuelve al perfil de siempre. El segundo plano sigue
  30 segundos después de que se va la última. Mirar solo el mapa no lo interrumpe, pero dejar abierta la página del receptor sí.
- El mapa muestra qué se está decodificando. Los perfiles de SSTV y fax guardan sus imágenes.

## Grabaciones en el servidor

RustySDR también puede grabar solo, aunque no haya nadie conectado. Se programa en **Configuración → Grabaciones**: la frecuencia, el
modo y cuándo (todos los días, algunos o una sola vez, con horario en UTC). No hay nada programado de fábrica.

- **Solo cuando hay señal:** hace un archivo por conversación, sin los silencios. Si se apaga, graba el horario entero en archivos de
  hasta una hora.
- Los archivos quedan en la carpeta `recordings`, junto a `config.toml`, en Opus o en WAV. Al llegar al **espacio máximo** (2 GB) se
  borran los más viejos.
- En **Más → Grabaciones** se buscan, escuchan, descargan y borran. Las ve solo quien inició sesión, salvo que se habilite a los
  visitantes.
- La frecuencia tiene que entrar en algún perfil del receptor. Si no entra, la misma pantalla ofrece crear uno.
- **Si hay gente**, se graba igual mientras el perfil que eligieron llegue a esa frecuencia; si no llega, espera a que se vayan. Con
  **Cambiar de perfil aunque haya gente** no espera, y nadie puede cambiarlo hasta que termine. Si no hay nadie, las grabaciones van
  antes que el segundo plano.

## Reportes: PSKReporter, WSPRnet, APRS-IS y MQTT

RustySDR puede avisar a otros sitios qué estaciones recibe. Se prende en **Configuración → Reportes**, y viene todo apagado: lo que
se manda es público y lleva tu indicativo. Reporta lo que escuchan los visitantes y también lo que se decodifica en segundo plano.

- **PSKReporter:** FT8, FT4, JS8, WSPR y los demás modos de WSJT-X, en un envío cada cinco minutos. Cada estación va una vez por
  hora, banda y modo. CW y RTTY no se reportan, porque una letra mal copiada da otro indicativo.
- **WSPRnet:** cada baliza WSPR. Las que no traen locator (indicativos compuestos) no se pueden reportar.
- **APRS-IS:** los paquetes APRS recibidos pasan a internet, como un iGate de solo recepción. Hace falta el código de APRS-IS de tu
  indicativo. Publicar la posición del receptor es aparte.
- **MQTT:** cada mensaje de cualquier modo, en JSON y en el tema `rustysdr/<modo>` (`rustysdr/ft8`, `rustysdr/adsb`…), para Home
  Assistant, Node-RED u otros programas. La conexión no va cifrada: conviene que el servidor esté en tu red.

La misma pantalla muestra cuántos reportes se mandaron y si algo falla.

## API para otros programas

En **Configuración → API** se habilita la API (viene apagada), se marca qué se puede consultar y se crean las claves. Por ahora se pueden
consultar los **barcos** recibidos por AIS:

```bash
curl -H "Authorization: Bearer TU_CLAVE" "http://localhost:8073/api/public/v1/ships?minutes=30"
```

Cada clave tiene su límite de consultas por minuto y por día, y se puede cambiar o borrar en cualquier momento. Se muestra una sola vez, al
crearla: en `api_keys.json` queda solo su hash. Las consultas del día se cuentan en memoria, así que al reiniciar empiezan de cero. En esa
misma pantalla está la explicación para quien la va a usar. La API anda también con contraseña para escuchar: alcanza con la clave.

## Estadísticas

Se prenden en **Configuración → General** y se ven en **Más → Estadísticas**:

- **Recepción:** estaciones por día, a qué hora se recibe cada banda, qué bandas rinden más y la estación más lejana de cada banda y
  modo. Cuenta todo lo que se decodifica, con gente o en segundo plano. Se pueden mostrar también a los visitantes.
- **Visitas:** cuántas hubo, cuánto tiempo, a qué hora, y qué perfiles y modos se escucharon. Las ve solo quien inició sesión. No se
  guardan direcciones ni nombres, solo los totales de cada día.

Los resúmenes quedan en `stats.json`, junto a `config.toml`, durante dos años (se puede cambiar).

## Compresión del audio

En **Configuración → General → Audio** se elige cómo viaja el audio a los navegadores: **ADPCM** (de fábrica, 48 kbit/s por
persona y 192 en FM comercial) u **Opus**, que suena mejor con menos de la mitad de los datos y tiene tres calidades. Opus lo
comprime [ropus](https://crates.io/crates/ropus) y usa entre un 2 y un 5 % de un núcleo por persona. Las aplicaciones de
OpenWebRX siguen recibiendo ADPCM.

## Sintonizar a la par con un equipo de radio

Con [Hamlib](https://hamlib.github.io/) el receptor y un transceptor se pueden seguir: al mover la frecuencia o el modo de uno, se mueve
el otro. Hay que arrancar su programa `rigctld` con el modelo del equipo y el puerto (`rigctld -m 3073 -r COM5`; `rigctld -l` muestra
los modelos) y prenderlo en **Configuración → General → Equipo de radio**. Aparece el botón **TRX** junto a SCAN, solo para quien
inició sesión. Nunca hace transmitir al equipo.

## Agregados propios

Los archivos `.js` y `.css` de la carpeta `plugins`, junto a `config.toml`, se cargan en la página del receptor, en orden alfabético.
Los ven todos los visitantes, así que conviene poner solo código de confianza. Desde un `.js` se puede usar `window.RustySDR`:

```js
RustySDR.tune(9420000, 'am');            // cambia de perfil si hace falta
RustySDR.state();                        // { freq_hz, mode, low_cut, high_cut, smeter_db, audio }
RustySDR.subscribe((s) => { document.title = `${s.freq_hz / 1e6} MHz`; });
```

Los plugins de OpenWebRX+ no sirven tal cual, porque dependen de su página.

## Idiomas

La interfaz está en castellano e inglés. Cada visitante elige el idioma con el selector de la barra superior
(también en el mapa y en la configuración) y queda guardado en su navegador. Quien entra por primera vez ve el
**idioma predeterminado** de Configuración → General (`language = "es"` o `"en"` en `[server]`); si no hay uno,
el de su navegador. Los avisos y errores del servidor llegan en el idioma elegido; los registros (logs) quedan
en castellano.

Para sumar un idioma: copiar `web/src/i18n/en.ts`, traducirlo y agregarlo en `web/src/i18n/index.ts`
(TypeScript avisa si falta algún texto), y agregar la variante en `crates/rsdr-core/src/i18n.rs`.

## Desarrollo

Arquitectura completa: [docs/ARQUITECTURA.md](docs/ARQUITECTURA.md).

### Probarlo

```bash
# 1. Compilar la web (queda embebida en el binario)
cd web
npm install
npm run build
cd ..

# 2. Servidor: abrir http://localhost:8073
cargo run -p rustysdr

# 3. App de escritorio (misma interfaz en una ventana propia)
cd apps/desktop
npx @tauri-apps/cli@2 dev
```

La app de escritorio no necesita navegador ni servidor aparte: trae el suyo adentro. La configuración, el mapa y las demás páginas se abren
en su propia ventana, y los enlaces a otros sitios, en tu navegador. Guarda su configuración aparte de la versión web, en
`%APPDATA%\io.github.rustysdr.desktop` (Windows), `~/Library/Application Support/io.github.rustysdr.desktop` (macOS) o
`~/.config/io.github.rustysdr.desktop` (Linux). Si el puerto está ocupado, usa el siguiente que esté libre. Para armar el instalador de
tu sistema: `npx @tauri-apps/cli@2 build` en `apps/desktop`.

Para trabajar en la interfaz con recarga instantánea: dejar `cargo run -p rustysdr` corriendo y, en otra terminal, `cd web && npm run dev`
(abre http://localhost:5173 y redirige la API al servidor).

### Requisitos para desarrollar

- [Rust](https://rustup.rs) estable (1.88 o más nuevo).
- [Node.js](https://nodejs.org) 22.
- Para la app de escritorio, los requisitos de Tauri de tu sistema: <https://v2.tauri.app/start/prerequisites/>
  (en Windows: Microsoft C++ Build Tools y WebView2, que ya viene con Windows 10/11).

### Estructura

| Carpeta | Contenido |
| --- | --- |
| `crates/rsdr-core` | Configuración (`config.toml`), frecuencias legibles y protocolo v2 |
| `crates/rsdr-dsp` | FFT de la cascada, filtros, demoduladores, AGC y códec ADPCM |
| `crates/rsdr-device` | Drivers: RTL-SDR por USB (Rust puro), rtl_tcp, SoapySDR y simulado |
| `crates/rsdr-server` | Servidor HTTP/WebSocket con la web embebida y compatibilidad con OpenWebRX+ en `/ws/` |
| `apps/rustysdr` | Binario del servidor |
| `apps/desktop` | App de escritorio con Tauri 2 |
| `web/` | Interfaz web en React + TypeScript + Vite (cascada en WebGL2) |
| `docker/` | Dockerfile |
| `site/` | Web del proyecto y capturas |

### Tests

```bash
cargo test
cargo clippy --workspace
cargo run --release -p rsdr-dsp --example bench   # CPU por oyente y por modo
cd web && npm run typecheck
```

### Web del proyecto

Está en `site/`: los textos en `en.mjs` y `es.mjs`, y las capturas en `img/`. `node site/build.mjs` la arma en `site/dist`, y con cada push
a `main` que la toque se publica en GitHub Pages ([web.yml](.github/workflows/web.yml)).

### Publicar una versión

```bash
node version.mjs parche   # arreglos: 0.1.0 → 0.1.1 (también: menor, mayor)
git push
```

El número está solo en `Cargo.toml`; el comando lo sube y hace el commit. Con cada push a `main`, GitHub corre las pruebas y, si el
número es nuevo, arma los instaladores y la imagen de Docker y publica todo junto, con la lista de commits como novedades
([versiones.yml](.github/workflows/versiones.yml)). Si algo falla, no se publica nada: se corrige y se vuelve a subir, sin cambiar el número.

## Licencia

AGPL-3.0-or-later, igual que OpenWebRX+. El diccionario de JS8 es el de JS8Call, © Jordan Sherer KN4CRD, GPL-3.0.
