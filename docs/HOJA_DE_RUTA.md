# Hoja de ruta: comparación con OpenWebRX+

Comparación hecha en diciembre de 2026 entre el código de RustySDR, el
[README](https://github.com/luarvique/openwebrx) y el [manual](https://fms.komkon.org/OWRX/) de OpenWebRX+, y la
[lista de hardware](https://github.com/jketterl/openwebrx/wiki/Supported-Hardware) del OpenWebRX original (de 2022).
Una parte del manual se leyó resumida: conviene confirmar los detalles antes de empezar cada punto.

## Orden de trabajo

1. [x] **Decodificación en segundo plano, con horarios por banda.** El servidor junta barcos, aviones, FT8, WSPR, etc.
   aunque no haya nadie conectado.
2. [x] **Reportes a PSKReporter, WSPRnet, APRS-IS y MQTT**, apagados por defecto. Probados contra servidores de prueba en
   la misma máquina, armados según la documentación: falta usarlos con un indicativo real.
3. [x] **Grabación de audio y escáner de bookmarks.**
4. [x] **Driver SoapySDR** (ver abajo). Falta probarlo con un equipo real.
5. [x] **HFDL y DSC**, que sirven con un RTL-SDR Blog V4.

## Modos que faltan

- [x] HFDL (aviones en onda corta)
- [x] DSC (llamadas y socorro de barcos, en HF y VHF)
- [x] NXDN y M17. M17 está probado solo con señales generadas acá: sus tablas son iguales a las de la biblioteca
  oficial, pero falta oír una transmisión real.
- [x] P25 fase 1: llamadas y canal de control. Probado con grabaciones reales de tres redes (canales de control de Australia
  y de Estados Unidos, y una llamada cifrada entera, con sus 270 tramas de voz iguales a las de referencia). La voz sale por
  codecserver: falta oírla con uno real.
- [ ] P25 fase 2 (dos tiempos): falta. La voz usa otra modulación y otro códec (AMBE+2).
- [x] TETRA, sin voz: red, zona, celdas vecinas, llamadas y mensajes cortos. Probado con grabaciones reales de dos redes;
  los mensajes cortos y las llamadas que pasan a otra frecuencia, solo con señales generadas. La voz usa un códec que solo se consigue
  como código de la norma, sin permiso claro para distribuirlo.
- [ ] Transcribir voz a texto: OpenWebRX+ usa Whisper. Haría falta un servidor de Whisper aparte, configurable.
- [x] Bajar el IQ crudo de lo que se escucha, configurable y apagado por defecto.
- [ ] Imágenes del satélite Elektro-L (LRIT en banda L, 1691 MHz): hace falta una antena parabólica y un amplificador.
- FreeDV y RADE: no se hacen por ahora. Los modos de FreeDV que se pueden portar (700D y 1600) se están retirando del programa oficial,
  y el que los reemplaza (RADE) es una red neuronal que necesita sus propios archivos y bibliotecas.
- DRM, DAB y HD Radio: no se hacen por ahora. El audio viene en HE-AAC, xHE-AAC y HDC, y no hay decodificadores en
  Rust: habría que sumar una biblioteca en C. En la Argentina, además, no hay emisoras de DAB ni de HD Radio.
- [x] Radiosondas (RS41, DFM, M10, M20 y MTS01), probadas con grabaciones reales de cada una, menos las DFM06 y DFM17. La M10 de
  la grabación no tenía GPS: falta ver una con posición.
- [x] LoRa: APRS, Meshtastic, MeshCore, MeshCom, LoRaWAN y FANET. La señal está probada con grabaciones reales (MeshCore en
  923 MHz y LoRa a SF7 en 868 MHz) y con señales generadas para el resto de las velocidades. El contenido de Meshtastic,
  MeshCom y FANET se probó con tramas armadas según su documentación: falta verlo con tramas del aire.
- [x] SELCALL (cinco tonos), DTMF y SELCAL de aviones
- [x] Qué avión tiene cada código SELCAL, con lista propia en CSV
- [x] EAS
- [x] Aviones en 978 MHz (UAT), que se usan en Estados Unidos. Los mensajes están comparados con los de dump978, pero
  falta probarlo con una grabación de la señal.
- [x] Satélites meteorológicos Meteor-M (LRPT), probado con la grabación de un pase real de 2019. Los NOAA que mandaban
  APT ya no transmiten.
- [x] Decodificar todos los CW o RTTY de la banda a la vez (skimmer), 22 kHz para cada lado

## Funciones que faltan

- [x] Chat
- [x] Temas de color, para la página y para la cascada
- [x] Emisoras de onda corta según horario (EiBi), en el mapa y en la regla
- Repetidoras (RepeaterBook): no se hace por ahora. Desde marzo de 2026 su API es solo para programas aprobados, con una
  clave por programa: habría que pedirla.
- Otros receptores web en el mapa: no se hace. La lista de WebSDR prohíbe reusarla sin permiso, la de KiwiSDR está puesta
  detrás de un botón para que no la lean programas, y receiverbook.de no ofrece una para descargar.
- [x] Administración: ver y bloquear IP, límites por visitante
- [x] Plugins (`.js` y `.css` propios) y sintonía a la par con un equipo de radio, con Hamlib. Falta probarla con un
  `rigctld` real.

## Lo que sigue

- [x] Audio con Opus, configurable
- [x] Grabaciones en el servidor, con horario o cuando alguien habla
- [x] Pases de satélites, con recepción automática. Los horarios coinciden con los de Skyfield; falta probar la recepción
  automática con un pase real.
- [x] Estadísticas de recepción y de visitas
- [x] Volver atrás en el tiempo, en cualquier frecuencia de la banda

## Otros SDR

Los RTL-SDR andan por USB o por red con `rtl_tcp`. Un solo driver para **SoapySDR** cubre SDRplay, Airspy, HackRF,
LimeSDR, PlutoSDR, BladeRF y USRP, entre otros. Hermes Lite 2, Red Pitaya, Perseus y FiFi SDR necesitan uno propio.

- [x] El driver (`crates/rsdr-device/src/soapy.rs`) carga la biblioteca al usarla, con elección de antena, ganancia por
  etapa, opciones propias y anchos de banda de cada equipo.
- [ ] Probarlo con la biblioteca real y un equipo:
  `RSDR_SOAPY_ARGS="driver=..." cargo test -p rsdr-device receives_from_a_device -- --ignored --nocapture`.
- SDRplay necesita además su API, que es cerrada. En Windows, SoapySDR se instala aparte.
