# RustySDR

**English** · [Español](README.es.md)

A web SDR receiver written in Rust, inspired by [OpenWebRX+](https://github.com/0xAF/openwebrxplus). Plug in an inexpensive USB radio
dongle and open it in any browser: to listen from somewhere else, from your phone, or to share it. The same application runs as a
**web server in Docker** and as a **desktop app** on Windows, macOS and Linux.

**[Download](https://github.com/pablitous/RustySDR/releases/latest)** · [Website](https://pablitous.github.io/RustySDR/)

![The FM band in RustySDR: spectrum, waterfall and controls](site/img/en/fm.webp)

## What it does

**Listen.** Live waterfall, AM, SAM, NFM, WFM, USB, LSB and CW, each listener on their own frequency. A filter you can drag, noise
reduction, automatic squelch, RDS on FM and the names of the shortwave stations on the air. You can [go back](#going-back-in-time) a few
minutes, [record and scan](#recording-and-scanning).

![Short wave, with the stations scheduled to be on the air](site/img/en/shortwave.webp)

**Decode 50 digital modes**, with the messages next to the waterfall:

| | |
| --- | --- |
| Amateur radio | FT8, FT4, WSPR, JT65, JT9, Q65, FST4, FST4W, MSK144, JS8, APRS |
| Morse and text | CW, RTTY, PSK31, PSK63, NAVTEX, and CW and RTTY skimmers |
| Aircraft | ADS-B, UAT 978, ACARS, VDL2, HFDL, SELCAL |
| Ships | AIS, DSC on HF and VHF |
| Digital voice | DMR, YSF, D-Star, NXDN, P25, TETRA, M17 ([which ones you can hear](#digital-radio-dmr-ysf-d-star-nxdn-p25-tetra-and-m17)) |
| Images | SSTV, weather fax, Meteor-M satellites |
| Sensors and networks | LoRa (APRS, Meshtastic, MeshCore, LoRaWAN), ISM sensors, radiosondes |
| Pagers and alerts | POCSAG, FLEX, EAS, DTMF and five-tone calls |

![Ships received by AIS](site/img/en/ais.webp)

**See it on the map.** Stations, ships, aircraft, balloons and satellites. The receiver can go on decoding by itself when nobody is
connected, and keep [statistics](#statistics) of what it receives.

![Map of the stations received in 24 hours](site/img/en/map.webp)

![Reception statistics](site/img/en/statistics.webp)

**Follow satellites.** It shows the [next passes](#next-passes-and-automatic-reception) and can receive them by itself.

![Next satellite passes](site/img/en/satellites.webp)

**Share the receiver.** A link with what you see and hear, chat, visitor limits, password and blocks. It also works
[on the phone](#on-the-phone).

<p>
<img src="site/img/en/phone.webp" width="260" alt="The receiver on a phone">
<img src="site/img/en/phone-map.webp" width="260" alt="The map on a phone">
</p>

**Set everything up from the web**, without editing files. [All the screens](https://pablitous.github.io/RustySDR/#settings) are on the
website.

![Settings: visitors and chat](site/img/en/settings-visitors.webp)

## Guide

- **Getting started:** [Download](#download) · [Docker](#docker) · [RTL-SDR](#using-your-rtl-sdr) · [Other SDRs](#using-other-sdrs-soapysdr) · [Settings](#settings-from-the-web)
- **Listening:** [Filter, bands and bookmarks](#filter-bands-and-bookmarks) · [Phone](#on-the-phone) · [Noise](#noise-reduction) · [RDS](#broadcast-fm-rds) · [Going back](#going-back-in-time) · [Record and scan](#recording-and-scanning) · [Colours](#colour-themes)
- **Decoding:** [FT8, APRS, AIS and the map](#ft8-wspr-js8-aprs-ais-and-the-map) · [Text](#text-modes-cw-rtty-psk31-and-navtex) · [SSTV](#images-sstv) · [Fax](#weather-fax) · [Meteor](#weather-satellites-meteor) · [Digital radio](#digital-radio-dmr-ysf-d-star-nxdn-p25-tetra-and-m17) · [Pagers](#pagers-pocsag-and-flex) · [Aircraft](#aircraft-ads-b-acars-vdl2-and-hfdl) · [Calls and alerts](#calls-and-alerts-dsc-selcal-tones-and-eas) · [Radiosondes](#weather-balloons-radiosondes) · [LoRa](#lora-aprs-meshtastic-meshcore-and-other-networks) · [Sensors](#sensors-ism)
- **Server:** [Visitors and chat](#visitors-and-chat) · [Background](#background-decoding) · [Recordings](#recordings-on-the-server) · [Reports](#reports-pskreporter-wsprnet-aprs-is-and-mqtt) · [API](#api-for-other-programs) · [Statistics](#statistics) · [Audio](#audio-compression) · [Radio](#tuning-together-with-a-radio) · [Add-ons](#your-own-add-ons) · [Languages](#languages)
- [**Development**](#development)

## Download

The installers for Windows, macOS and Linux are in [Releases](https://github.com/pablitous/RustySDR/releases/latest), and the Docker image
is `ghcr.io/pablitous/rustysdr` (see [Docker](#docker)).

The installers are not signed yet. On Windows, if the blue warning shows up: **More info → Run anyway**. On macOS, the first time you
have to allow it in **System Settings → Privacy & Security → Open Anyway**.

### Supported systems

| | From |
| --- | --- |
| Windows | 10, 64-bit |
| macOS | 12.3 (Monterey), Intel or Apple Silicon |
| Linux | Ubuntu 22.04, Debian 12 or similar, on a 64-bit PC |
| Docker | PC (amd64) or 64-bit ARM (arm64) |
| Browser, for the web version | Safari 15.4, Chrome or Edge 111, Firefox 114 |

The app uses the web engine of the system: on an older Linux it may open black, and macOS warns that it is not compatible.

## Docker

```bash
docker compose up -d
# open http://localhost:8073
```

It uses the latest published version, for PC or 64-bit ARM (Raspberry Pi). To update:
`docker compose pull && docker compose up -d`. To build the image from the code in the folder: `docker compose up -d --build`.

The configuration lives in `./data/config.toml` (see [config.example.toml](config.example.toml)). Any value can be overridden with
environment variables: `RSDR_SERVER__PORT=8080`, `RSDR_SERVER__NAME="My receiver"`.

## Using your RTL-SDR

RustySDR talks to the RTL-SDR directly over USB (it needs neither librtlsdr nor SoapySDR) and recognises the RTL-SDR Blog V4, including
its HF upconverter. With `device = "auto"` it uses the first one it finds.

- **Windows:** install the WinUSB driver with [Zadig](https://zadig.akeo.ie): Options → List All Devices, choose "Bulk-In, Interface
  (Interface 0)", WinUSB driver, "Replace Driver". You do it only once.
- **Linux:** give your user USB permissions (a udev rule or the `plugdev` group, see `compose.yaml`). If the kernel's TV driver took the
  RTL-SDR, RustySDR takes it back when opening it.
- **macOS:** it works without installing anything.

If the RTL-SDR is on another machine, share it with `rtl_tcp` and use `device = "rtl_tcp:IP:1234"`.

## Using other SDRs (SoapySDR)

With [SoapySDR](https://github.com/pothosware/SoapySDR) 0.8 you can use SDRplay, Airspy, HackRF, LimeSDR, PlutoSDR, BladeRF, USRP and any
other device that has a module. RustySDR looks for the library when it needs it: it is not required to build, nor for the RTL-SDR.

1. Install SoapySDR and the module for your device, and check that `SoapySDRUtil --find` sees it.
   - **Linux (Debian/Ubuntu):** `apt install libsoapysdr0.8 soapysdr-tools soapysdr0.8-module-airspy` (or yours).
   - **Windows:** the [PothosSDR](https://downloads.myriadrf.org/builds/PothosSDR/) installer.
   - **macOS:** `brew install soapysdr` and the module for the device. For SDRplay, see [below](#sdrplay-on-a-mac).
   - **Docker:** the image already includes Airspy, BladeRF, HackRF, LimeSDR, Red Pitaya and SoapyRemote.
   - **SDRplay:** it also needs its API, which is closed and downloaded from its site, and the SoapySDRPlay3 module.
2. In Settings → Receivers and profiles, choose **SoapySDR** and then the device. Its antennas, gain stages and bandwidths show up.

If the device does not have the bandwidth of a profile, RustySDR uses the next larger one and converts it. If the library is in another
folder, point to it with the `RSDR_SOAPY_LIB` variable.

This driver has been tested against a simulated library, not yet with real devices.

### SDRplay on a Mac

The RSPs (RSP1, RSP1A, RSP2, RSPduo, RSPdx…) do not work just by plugging them in: they need SoapySDR, the SoapySDRPlay3 module and the
SDRplay API. You need RustySDR 0.1.2 or newer.

**Intel Mac:**

1. Install [MacPorts](https://www.macports.org/install.php) for your version of macOS.
2. In the Terminal: `sudo port install SoapySDRPlay3`. It also installs SoapySDR and the SDRplay API.
3. Restart the Mac with the device plugged in and run `SoapySDRUtil --find`. It has to show up with `driver = sdrplay`; if it does not,
   the problem is in the installation and not in RustySDR.
4. In RustySDR: Settings → Receivers and profiles → **SoapySDR**, and choose the device. It is not chosen by itself: `device = "auto"`
   only looks for an RTL-SDR.

**Apple Silicon Mac:** the API package that MacPorts brings is only for Intel. You have to install the
[SDRplay API](https://www.sdrplay.com/api/) and SoapySDR (`brew install soapysdr`), and build the
[SoapySDRPlay3](https://github.com/pothosware/SoapySDRPlay3) module. Then, steps 3 and 4.

If RustySDR cannot find it, the reason shows up when you choose SoapySDR: whether it is not installed or it could not be loaded, with the
details.

## Settings from the web

The **Settings** button, at the top right (or `http://localhost:8073/settings`). There you choose the hardware (RTL-SDR over USB, rtl_tcp,
SoapySDR or simulated), the gain (automatic/AGC or fixed), the ppm correction, the bias-T, and the profiles of each receiver (2 m, 40 m,
FM…): centre frequency, bandwidth, start mode, start frequency and tuning step. **Save and apply** rewrites `config.toml` and restarts the
receivers without stopping the server; only the address, the port and the OpenWebRX compatibility need a restart.

### Whose it is and where it is

In **Settings → General** you fill in the call sign or licence, the name or nickname and the location. The point is marked on the map or
found by address; the **city, state and country** and the **height above sea level** are filled in by themselves, and you can correct
them. With that, visitors see the details in the top bar, along with the grid square (`GF05te`): on smaller screens, at the foot, and on
the phone, inside the menu. They also go to the map and to public listings. Everything is optional, and the point can be a nearby one.

Addresses and cities come from [OpenStreetMap](https://www.openstreetmap.org/copyright) (Nominatim) and the height, from
[Open-Meteo](https://open-meteo.com/) (Copernicus DEM), which is free for non-commercial use. The queries are made by the browser of the
person configuring it, and only when searching or marking a point. With `server.geocoder` you choose another Nominatim-compatible server,
or none (`""`).

When you update RustySDR, new default profiles are added by themselves at the end of the list. The ones you already have are not touched,
and the ones you deleted do not come back. A receiver that only has profiles of your own stays as it is.

The settings are protected with a user and password (`users.json`, next to `config.toml`; same format as OpenWebRX+, so you can copy the
one from an existing installation). The first user is created:

- by opening the settings screen **from the same computer** (`http://127.0.0.1:8073/settings`), or
- from the console: `rustysdr user add admin` (in Docker: `docker compose exec rustysdr rustysdr user add admin`).

Other commands: `rustysdr user list`, `rustysdr user passwd <name>`, `rustysdr user remove <name>`.

## Filter, bands and bookmarks

The **yellow curve** over the scale is the filter, with its two edges in Hz. In USB, LSB, CW, AM, SAM and NFM you can move it without
changing the tuned frequency, to dodge a neighbouring signal:

- by dragging the curve (from the middle it moves as a whole; from an edge, only that side changes), or
- with the **wheel over the spectrum** or the scale. Over the waterfall, the wheel still changes the frequency.
- The **middle click** goes back to the normal filter of the mode. **Ctrl+wheel** zooms.

The **Spectrum** checkbox shows or hides it (without it, the waterfall uses the whole height and the filter is moved from the curve). The
**Bands** and **Bookmarks** checkboxes show or hide the band plan and the well-known frequencies (yellow: bookmarks; green: digital
modes); clicking one tunes to it. They are the ones that OpenWebRX+ includes
([source](crates/rsdr-server/data/openwebrxplus/README.md)), according to the ITU region of the configured location.

### Shortwave stations

The **Stations** checkbox marks in light blue the ones on the air at that moment, and over the waterfall it says which ones transmit on the
tuned frequency: name, language, from where, towards where and until what time. On the **Map** you can see the transmitter sites, with a
search by name, language, country or frequency; tapping a frequency tunes the receiver to it. The scanner also goes through them, if they
are shown.

The schedules are those of [EiBi](http://www.eibispace.de/), free to use. The server downloads them the first time somebody ticks the
checkbox and then once a week (`eibi.csv`, next to `config.toml`). A station being listed does not mean that you will receive it. The mode
is not in the list: it is AM for broadcasting and USB in the ship and aircraft bands.

### Sharing what you are seeing

The share button, next to the frequency, makes a link. It can carry **everything as you see it** (profile, frequency, mode, filter, step,
squelch, noise reduction, volume, zoom, contrast, colours, language, what is shown and whether you are listening) or **only the tuning**.
What the link brings applies to that visit: it does not change what each person has saved. If the profile has to change and there are other
people connected, it asks first.

You can also type the address by hand, and changing it does not interrupt the audio. Everything is optional, and what is missing is left as
it is:

| Address | What it does |
|---|---|
| `/#freq=7.1` | Goes to 7.1 MHz and keeps the mode. If the profile does not reach, it switches to one that does |
| `/#freq=7.1&mode=lsb` | Also changes the mode |
| `/#profile=VHF+marina&freq=156.8` | Chooses the profile by its name |

The older addresses, such as `/?freq=9420000&mode=am` (in Hz), still work.

### Choosing the profile

The profile list has a search box that filters as you type: by name, mode or frequency. With a frequency it shows the profiles that cover
it, and each digit narrows the range: `14` means those at 14 MHz and also those from 140 to 149; `14.2`, only those that reach 14.2. It also
understands ranges (`7-10`) and kHz (`7074`). With the arrows and Enter you can choose without the mouse.

### Your own bookmarks

The ribbon button, next to the frequency, saves what you are listening to with a name and a note. Yours show up in pink over the spectrum
and in the button's list; if one is outside the visible band, choosing it switches to a profile that includes it. You have to sign in: they
are kept on the server (`bookmarks.json`), so you also have them on your phone. Only their owner sees them, except those marked with "Let
every visitor see it".

## On the phone

The same page adapts to the screen:

- **Tapping** the waterfall tunes; **◀ ▶** move the frequency one step at a time (holding them repeats).
- **Pinching** with two fingers zooms, and when zoomed in, dragging moves the view.
- The filter is moved by dragging the yellow curve.
- The sliders button, at the bottom right, opens filter, step, squelch, noise reduction and volume. The **SQ** (squelch) and **NR** (noise
  reduction) buttons go through three states: off, manual and automatic. Moving the slider sets it to manual.
- The menu (the three lines) has the profile, the map, the settings, the language and which parts are shown.
- **Data saver** (in the menu) is on by default: the waterfall arrives with just enough detail for the screen and pauses while the page is
  hidden, and the audio goes on. It also saves bandwidth on your server.

## Noise reduction

The **NR** button lowers the background noise in SSB, AM, narrow FM and CW. By hand, the slider chooses how much (15 dB is a good starting
point); in automatic it adjusts itself to the signal: it cleans weak ones more and hardly touches strong ones. For voice it mixes a filter
that follows the noise at each frequency with a neural network ([RNNoise](https://github.com/xiph/rnnoise), in its
[Rust version](https://github.com/jneem/nnnoiseless)); for CW it uses only the filter. It runs on the server, adds a 32 ms delay and each
listener turns it on for themselves. The decoders always get the original audio. It is not for music: long tones fade away.

## Broadcast FM: RDS

When you listen to an FM station in **WFM**, the name of the station, the type of programme and the text it sends, usually the song, show up
over the spectrum. There is nothing to choose: if the station transmits RDS and it arrives well, it appears in a few seconds (the text may
take a little longer). The programme types are those of the European standard; the United States and Canada use another list.

## Going back in time

In **Settings → General** you can set memory aside to keep the last few minutes of the whole band (it is off by default). With that, the
circular arrow button, next to the modes, goes back 15 seconds each time you press it, and the bar that appears lets you go to any stored
moment. As the whole band is stored, you can hear what happened **on another frequency or in another mode**, digital ones included. **Back
to live** ends it.

- Each person uses it separately: the others stay live.
- At a width of 2 MHz it uses about 250 MB per minute. It never takes more than half of the computer's memory.
- It stores while the receiver is on, and it is emptied when the profile changes or a minute after the last person leaves.
- What is decoded while going back shows up in the list, but does not go to the map or to the reports.

## Recording and scanning

**REC** records what you are listening to and, when you stop, downloads a file with the UTC time, the frequency and the mode in its name.
The recording is built in your browser: it takes no space on the server, and the volume does not affect it. The format is chosen in
**Settings → General → Recordings (REC)**: WAV, MP3, FLAC (same as WAV, but smaller) or Opus (the smallest). If the browser cannot record in
the chosen one, it saves as WAV and tells you.

**IQ** records the signal before demodulation, to decode it again or analyse it with SDR#, SDR++, HDSDR, GNU Radio and others. It is off by
default: you turn it on in **Settings → General → Raw IQ**, with the maximum width (from 12 to 768 kHz) and whether visitors can use it. The
button shows up next to REC; you can tune to something else while it records. It downloads a two-channel WAV (I and Q) with the frequency in
its name and inside it. At 48 kHz it is 12 MB per minute.

**SCAN** looks for signals in the visible band and stays on the first one it finds; 3 seconds after it ends, it goes on. It can go through
all the bookmarks, only yours, or every channel according to the tuning step. **Skip** ignores a signal for two minutes. As it looks at the
waterfall, it checks all the frequencies at once, without tuning to them one by one.

## Colour themes

The **Colours** button changes the colours of the page (Night, Black, Gray, Light, Green, Amber and Night red) and those of the waterfall
(ten palettes, among them Turbo, Viridis and Inferno). Each person chooses their own and they are kept in their browser; they also apply to
the map and the settings.

## Status

The **Status** button shows or hides, at the bottom left, the statistics of the connection and the server: buffered audio, samples played,
audio and total traffic of this browser, CPU of the computer (with temperature on Linux) and listeners connected.

## FT8, WSPR, JS8, APRS, AIS and the map

Choose **FT8**, **FT4** or **WSPR** in the digital modes (or a profile such as "FT8 20 m"): the USB audio of each UTC cycle (15 s, 7.5 s or
2 min) is decoded with the programs of [WSJT-X](https://wsjt.sourceforge.io/wsjtx.html) (`jt9` and `wsprd`), as in OpenWebRX. The messages
show up in a panel next to the waterfall, and the stations with a locator are placed on the **Map** (`/map`), with filters by mode, band and
period.

![FT8 messages next to the waterfall](site/img/en/ft8.webp)

- **Docker:** the image already includes `jt9` and `wsprd`.
- **Windows, macOS, Linux:** install WSJT-X; RustySDR looks for it in the PATH and in the usual folders (`C:\WSJT\wsjtx\bin`,
  `/Applications/wsjtx.app`, `/usr/bin`). If it is somewhere else, set the folder in Settings → General. You can also see there whether it
  found them.
- The background map is chosen from a list: OpenStreetMap, OpenTopoMap, those of Esri (including satellite), those of CARTO and those of
  Stadia. Each person sees the one they chose; the initial one is set in **Settings → General → Map**. CARTO and Stadia ask for a key, free
  of charge, that you enter there: without a working one, their maps are not listed.
- **QTH squares (Maidenhead)** draws the locator grid, finer as you zoom in: `GF`, `GF05`, `GF05te`.
- The stations on the map are kept for 24 h (configurable) in `spots.jsonl`, next to `config.toml`.
- It decodes while there is somebody in that mode, even with the audio off.

**JT65, JT9, Q65, FST4, FST4W** and **MSK144** work the same way, also with `jt9`. Q65, FST4 and FST4W have cycles of different lengths
depending on the band: the most used ones are listened to at once (Q65: 30A, 60A, 60C and 120E; FST4: 15, 30, 60 and 120 s; FST4W: 120 and
300 s).

**JS8** (keyboard conversations, like [JS8Call](https://github.com/js8call/js8call)) is decoded inside RustySDR, at its four speeds at once.
Long texts take several cycles: each part is shown as it arrives, with the callsign of the sender in front, in grey.

**APRS** ("APRS" mode, over NFM; "APRS 2 m" profile on 144.930 MHz) is decoded inside RustySDR, without external programs: 1200 baud AFSK
demodulator, AX.25 frames and APRS packets (normal, compressed and Mic-E positions, objects, items, status, messages and weather). The
stations show up on the map at their exact position, with the drawing of their symbol (car, house, repeater, weather station…).

**AIS** ("AIS" mode; "AIS (barcos)" profile centred on 162 MHz) is also decoded in Rust: both channels (161.975 and 162.025 MHz) at once,
straight from the IQ of the receiver, wherever you are tuned within the profile. It understands class A and B positions, ship data (name,
callsign, type, destination), base stations and buoys. On the map each ship is an arrow pointing to its heading. Each message is also shown
as an `!AIVDM` NMEA sentence.

The message panel of the digital modes is hidden and reopened with the tab on its left edge (decoding goes on even when closed).

## Text modes: CW, RTTY, PSK31 and NAVTEX

They are decoded inside RustySDR, without other programs, and the text shows up in the panel on the right. You have to tune to the
**centre** of the signal; zooming in helps.

| Mode | Use | Accuracy needed |
| --- | --- | --- |
| CW Decoder | Telegraphy (Morse), from 8 to 45 words per minute | about 60 Hz: it adjusts itself to the strongest tone |
| RTTY 45/170 | Amateur radio | about 20 Hz, between the two tones |
| RTTY 50/450 | German weather service (for example 10,100.8 kHz) | about 20 Hz, between the two tones |
| RTTY 50/85 | Other services | about 20 Hz, between the two tones |
| PSK31 / PSK63 | Amateur radio (for example from 14,070 kHz) | about 30 / 60 Hz: it adjusts itself to the strongest signal |
| NAVTEX | Notices to ships (518 and 490 kHz, 4,209.5 kHz) and other SITOR-B | about 20 Hz, between the two tones |

In NAVTEX, `_` marks a character that arrived damaged and could not be corrected.

### The whole band at once: the skimmers

**CW Skimmer** and **RTTY Skimmer** (45 baud, 170 Hz) read at once every station up to 22 kHz to each side of the tuned frequency. The panel
shows them sorted by frequency, with the callsign of the sender, if it could be recognised, and the last thing it sent. Tapping one tunes to
it and switches to CW Decoder or RTTY 45/170. It needs a profile of 200 kHz or more. Two CW stations less than about 100 Hz apart may show
up as one.

## Images: SSTV

**SSTV USB** (for example 14,230 kHz), **SSTV LSB** (7,171 and 3,845 kHz) and **SSTV FM** (2 m, and the Space Station on 145,800 kHz when it
transmits) receive images without other programs. There is no need to choose the format: it is recognised by itself (Martin, Scottie, Robot
and PD), tuning errors of up to 150 Hz are corrected and the image is straightened. If you tune in after the transmission has started, it is
received from there on.

The image appears line by line in the panel on the right, and when it ends it is saved as PNG in the `images` folder, next to `config.toml`
(the last 500 are kept, and everybody who opens the page can see them). Those that arrive badly cut, less than a fifth, are not saved.

## Weather fax

**Fax** receives the weather charts that several stations transmit on HF (the bookmarks include their frequencies, already shifted by
1.9 kHz as USB needs). The image appears as it arrives and is saved like the SSTV ones. A chart takes about 10 minutes. If you arrive after
the transmission has started it is received from there on, but the edge may be shifted: where each line begins is only announced at the
start. Anything shorter than half a minute is not saved.

## Weather satellites: Meteor

**Meteor LRPT** receives the pictures that the Russian Meteor-M satellites send on 137.9 and 137.1 MHz as they pass, without other programs.
The "Satélites Meteor" profile already comes with both frequencies. The image appears as it arrives; when the pass ends, each channel is
saved in black and white along with a colour version, next to the SSTV ones.

Each satellite passes several times a day, about 10 minutes each time: the schedule is in **More → Satellites** (see below). You need an
antenna for 137 MHz with a view of the sky (a V made of two 53 cm rods is enough). The frequency shift caused by the speed of the satellite
is corrected automatically. On south-to-north passes the image comes out upside down. It also works in the background, so you do not have to
wait for it. The 80,000 symbols per second mode that these satellites sometimes use is not decoded.

### Next passes and automatic reception

**Settings → Satellites** turns on the calculation of the passes, which is off by default and needs the location of the receiver. **More →
Satellites** shows how long until the next one, which part of the sky it crosses and those of the next three days; the map shows where they
are. The two Meteor-M in service and the International Space Station come loaded, and you can add others with their NORAD number.

With **Receive them automatically**, on each pass the receiver switches by itself to the profile it needs, even with nobody connected:

- The images (LRPT and SSTV) go with the others, the APRS packets of the Station go to the map and the modes that are listened to are
  recorded in **Recordings**. The frequency is corrected along the way for the speed of the satellite.
- Passes go before recordings and background work. If there are people on another profile, the pass is missed, unless you choose to change
  the profile even if there are people. If two pass at once and do not fit in the same profile, the one that passes higher is received.
- The orbits are downloaded from [Celestrak](https://celestrak.org) twice a day and kept in `orbits.json`. No data about the receiver is
  sent: the passes are calculated on your computer.

## Digital radio: DMR, YSF, D-Star, NXDN, P25, TETRA and M17

In **DMR** the panel shows who is talking on each time slot, to which group or radio, the name the radio sends if it does, the colour code
and whether the call is encrypted or an emergency. Previous calls stay below. It works with repeaters and in direct mode; you have to tune
to the centre of the signal, within about 2 kHz.

In **YSF** (System Fusion, Yaesu's C4FM) it shows the callsign of who is talking, who they are calling and the repeater, even if you catch
the transmission after it started.

In **D-Star** (Icom's digital voice) it shows the same, plus the short message that the radio sends. If you catch the transmission after it
started, the callsign may take a while to appear or be missing, because not all radios repeat it.

In **NXDN** (Kenwood NEXEDGE and Icom IDAS) it shows who is talking and to which group, the network number (RAN) and whether it is
encrypted. **NXDN** is the one with 6.25 kHz channels, and **NXDN 12.5k**, the one with 12.5. On networks with a control channel you can also
see which channel each call goes to, if you listen to that channel.

In **P25** (APCO-25, used by police, fire departments and services in the Americas and Oceania) it shows who is talking and to which group,
the network code (NAC) and whether it is encrypted or an emergency. If you listen to the control channel of a network, you also see which
frequency each call goes to, with a button to tune to it. It is phase 1: phase 2 calls, which split the channel in two time slots, are seen
on the control channel but cannot be heard. In some countries listening to these services is forbidden.

In **TETRA** (used by police, transport and companies in much of the world) it shows the network, the area and the neighbouring sites, who is
talking and to which group on each of the four time slots, and the short messages: texts, positions and statuses. It is best to listen to
the control channel: from there you see which frequency each call goes to. Networks that encrypt the signal, and there are many, show little
more than the network and the fact that somebody is talking. The voice cannot be heard, because its codec cannot be distributed. In some
countries listening to these services is forbidden.

In **M17**, the open digital radio of radio amateurs, it shows the callsigns and the text messages, and the voice is heard without installing
anything: its codec (Codec 2) is free and comes included.

The **voice** of the others is compressed with AMBE or IMBE, a proprietary codec that RustySDR does not include. To hear it you need
[codecserver](https://github.com/jketterl/codecserver), the same program that OpenWebRX uses, with an AMBE chip (for example, a USB dongle)
or an equivalent library. It runs on Linux, on the same machine or another one on the network, with its TCP server turned on (`[server:tcp]`
in its configuration). Its address goes in Settings → General, or in `config.toml`:

```toml
[decoders]
codecserver = "192.168.1.20:1073"
```

RustySDR only connects while somebody is listening to one of these modes. In DMR, if two people talk at once you hear the first one, or the
time slot you choose. Encrypted calls stay silent. Without codecserver the panel works just the same, and the audio is the buzz of the
signal.

## Pagers: POCSAG and FLEX

In **POCSAG** the panel shows the pager messages: the address of the pager, the text or the numbers, and the speed, which is detected
automatically (512, 1200 or 2400). Letters that could not be read come out as �. A button shows the alerts without a message.

**FLEX** is the same (1600, 3200 or 6400). You also see which pagers each group message goes to, and long messages that arrive in parts are
shown whole when the last one arrives.

The messages are not encrypted and may carry personal data, for example from hospitals or emergency services. In many countries they must
not be disclosed: keep it in mind if your RustySDR is open to other people.

## Aircraft: ADS-B, ACARS, VDL2 and HFDL

All of them are decoded inside RustySDR, without other programs.

- **ADS-B** (1090 MHz; "ADS-B (aviones)" profile, 2.4 MHz wide) reads the position, altitude, speed, heading, flight and code of each
  aircraft, and shows it in the list and on the map, pointing where it is going. Aircraft leave the map after 10 minutes and are not stored.
  The profile has to be centred on 1090 MHz and be at least 2 MHz wide.
- **UAT 978** is the same for small aircraft in the United States, on 978 MHz; it is not used in the rest of the world. It needs a profile
  centred there, 2 MHz wide or more. The weather reports sent from the ground are not shown.
- **ACARS** are short text messages between aircraft and airlines, in AM (for example 131.550 MHz). Damaged letters are corrected if there
  are few; if not, the message is not shown.
- **VDL2** is the digital, faster version (136.975 MHz and nearby). You see the ACARS messages it carries and the connection notices, which
  sometimes bring the position of the aircraft. The other data of the network is not interpreted.
- **HFDL** is the same on short wave, which is why it arrives from aircraft thousands of kilometres away, mostly crossing oceans. The
  bookmarks include the frequencies of each ground station; each one sends a notice every 32 seconds, so in less than a minute you know
  whether it arrives. Many messages bring the position, which is shown on the map.

In ACARS, VDL2 and HFDL a button also shows the messages without text: link tests and notices from the stations.

## Calls and alerts: DSC, SELCAL, tones and EAS

- **DSC HF** (for example 8,414.5 kHz) and **DSC VHF** (channel 70, 156.525 MHz) are the digital calls of ships: who calls whom, on which
  channel they are going to talk, and distress calls, which are highlighted and have their position on the map.
- **SELCAL AM** and **SELCAL USB** show the four-letter code that control towers use to call each aircraft on HF. Next to it you see which aircraft has that
  code: registration, type and airline (several, if they share it). The list is the one published by
  [HFAero](https://github.com/HFAero/HFAero-SELCAL-Database-Releases): the server downloads it the first time somebody uses SELCAL and
  updates it once a week. In Settings → General you can update it right away and load your own CSV, either added to that list or replacing it.
- **DTMF/ZVEI** reads telephone tones and the five-tone calls that some handheld radios use (ZVEI, CCIR, EEA and EIA).
- **EAS** reads the emergency alerts of radio stations in the United States and Canada: the type, the areas and until when they are valid.

## Weather balloons: radiosondes

**Sonde** follows the balloons that weather services launch once or twice a day, almost always at 0 and 12 UTC, and that transmit between 400
and 406 MHz. It recognises the most common models by itself: **RS41** (Vaisala), **DFM06, DFM09 and DFM17** (Graw), **M10 and M20**
(Meteomodem) and **MTS01** (Meteosis). The "Radiosondas (globos)" profile shows from 401.8 to 404.2 MHz: you have to tune to the signal on
the waterfall. The DFMs take a few seconds longer to appear, because they send their number in pieces.

The panel and the map show the position, the altitude and how high it got, whether it goes up or down, the speed, the heading and, depending
on the model, the temperature, humidity and pressure. The formats are known thanks to the work of [rs1729](https://github.com/rs1729/RS) and
[DF9DQ](https://github.com/einergehtnochrein/ra-firmware).

## LoRa: APRS, Meshtastic, MeshCore and other networks

**LoRa** receives the message and sensor networks that use that modulation. Tune to the frequency of the network: the speed (SF7 to SF12),
the width (62.5 to 500 kHz) and which network it is are recognised automatically.

| Network | Where | What is read |
|---|---|---|
| APRS over LoRa | 433.775 MHz (868 MHz in some countries) | Everything: positions, messages, weather and status |
| Meshtastic | 919.875 MHz in Argentina, 906.875 in the United States, 869.525 in Europe | Who talks to whom, and the channels with the factory public key: messages, names, positions and telemetry |
| MeshCore | 910.525, 923.125 or 869.618 MHz, depending on the country | The node announcements and the public channel; private messages stay encrypted |
| MeshCom | 433.175 MHz | Messages and positions |
| LoRaWAN | 915 to 928 MHz, or 868 MHz | Who transmits and how much; the content is encrypted with the key of each sensor |
| FANET | 920.8 MHz (868.2 in Europe) | Paragliders, hang gliders and wind stations |

There are two profiles: "LoRa APRS 70 cm" and "LoRa 33 cm (Meshtastic)". If your network uses another frequency, change it in the profile.
Anything with a position is shown on the map. The LoRa APRS stations are also passed on to APRS-IS, if it is turned on. The names of the
nodes arrive every few hours: until then you see their number.

## Sensors: ISM

**ISM** shows what thermometers, weather stations, tyre sensors, meters and other devices send on 433, 868 and 915 MHz, with the
[rtl_433](https://github.com/merbanan/rtl_433) program. The Docker image already includes it. On a PC, download it from
[its page](https://github.com/merbanan/rtl_433/releases), extract it and set the folder in Settings → General (or `rtl_433_path` in
`config.toml`); if it is in the PATH, it is found automatically. It listens to 250 kHz around the tuned frequency, or 1 MHz above 800 MHz.

## Visitors and chat

**Chat** is for the people connected. Signed-in users show up with ✓, and nobody else can have that mark. The messages are not stored on
disk.

On the waterfall, the **light blue lines** mark the frequencies the others are listening to on that receiver, and how many they are if there is
more than one. Click a line to go to that frequency, in the same mode. Only people who are listening or decoding show up, without saying who
they are. Each person can hide them with the **Listeners** checkbox, and you can turn them off for everybody in **Settings → Visitors and
chat**.

**Settings → Visitors and chat** shows who is connected, from which address and what they are listening to. From there you can:

- **disconnect** somebody or **block** their IP address, or a whole network, for a while or forever (`bans.json`);
- set **limits**: visitors at once (20), minutes of inactivity (15), connections per address and minutes per visit. They do not apply to
  signed-in users. Inactivity means not touching anything on the page, even while listening: a minute before closing, it asks if there is
  anybody there. It does not apply from the same computer;
- send a **notice** to everybody and turn off or clear the chat.

**Access**, on that same screen, has more options. All of them are off by default and do not affect signed-in users:

- **who can change the profile**: anyone, a visitor only if there is nobody else on that receiver, or only signed-in users;
- **waterfall for visitors**: full, reduced or minimal, to use less upload bandwidth;
- **password to listen**: makes the receiver private, including the map and `status.json`. The OpenWebRX apps have nowhere to type it, so
  they cannot come in;
- **go back to the first profile** when everyone leaves: half a minute later, and forgetting the last frequency. When off, the receiver stays
  on the profile and frequency left by the last person, also after a restart;
- **visiting hours** (in UTC): it warns five minutes before closing, and outside those hours it says when it opens;
- **welcome message**, which each person sees once.

If RustySDR is behind a reverse proxy (nginx, Caddy, Cloudflare…), turn on **There is a reverse proxy**: otherwise, all the visitors show up
with the address of the proxy. You cannot block your own address, and you can always come in from the same machine.

## Background decoding

RustySDR can go on decoding when nobody is connected: it collects ships, aircraft, FT8, WSPR, APRS and the rest, and when you open the map
they are already there. You turn it on in **Settings → Receivers and profiles → Background**, choosing which profiles to listen to and at
what time (UTC). It is off by default, because it keeps the receiver on all the time.

- With **All the modes in the band** it decodes at once all those that fit in the profile: in "FT8 20 m", also FT4, WSPR and JS8. Each one
  uses about 2 % of a core, plus what WSJT-X takes on each cycle.
- If there are **several profiles at the same time, they take turns** (10 minutes each, configurable).
- **People have priority:** when somebody connects, the receiver goes back to the usual profile. The background work resumes 30 seconds after
  the last one leaves. Just looking at the map does not interrupt it, but leaving the receiver page open does.
- The map shows what is being decoded. The SSTV and fax profiles save their images.

## Recordings on the server

RustySDR can also record by itself, even with nobody connected. You schedule it in **Settings → Recordings**: the frequency, the mode and
when (every day, some days or only once, with UTC times). Nothing is scheduled by default.

- **Only when there is a signal:** makes one file per conversation, without the silences. When off, it records the whole time in files of up
  to one hour.
- The files go to the `recordings` folder, next to `config.toml`, in Opus or WAV. When they reach the **maximum space** (2 GB) the oldest
  ones are deleted.
- **More → Recordings** is where you search, listen to, download and delete them. Only signed-in users see them, unless you allow visitors.
- The frequency has to fit in some profile of the receiver. If it does not, the same screen offers to create one.
- **If there are people**, it records anyway as long as the profile they chose reaches that frequency; if it does not, it waits for them to
  leave. With **Change the profile even if there are people** it does not wait, and nobody can change it until it ends. If there is nobody,
  recordings go before background work.

## Reports: PSKReporter, WSPRnet, APRS-IS and MQTT

RustySDR can tell other sites which stations it receives. You turn it on in **Settings → Reports**, and everything is off by default: what is
sent is public and carries your callsign. It reports what visitors listen to and also what is decoded in the background.

- **PSKReporter:** FT8, FT4, JS8, WSPR and the other WSJT-X modes, sent every five minutes. Each station goes once per hour, band and mode.
  CW and RTTY are not reported, because one wrong letter makes a different callsign.
- **WSPRnet:** each WSPR beacon. Those that do not carry a locator (compound callsigns) cannot be reported.
- **APRS-IS:** the APRS packets received go to the internet, as a receive-only iGate. You need the APRS-IS passcode of your callsign.
  Publishing the position of the receiver is separate.
- **MQTT:** each message of any mode, as JSON and on the topic `rustysdr/<mode>` (`rustysdr/ft8`, `rustysdr/adsb`…), for Home Assistant,
  Node-RED or other programs. The connection is not encrypted: it is best to have the server on your own network.

The same screen shows how many reports were sent and whether something fails.

## API for other programs

**Settings → API** is where you turn on the API (it is off by default), choose what can be queried and create the keys. For now, you can query
the **ships** received by AIS:

```bash
curl -H "Authorization: Bearer YOUR_KEY" "http://localhost:8073/api/public/v1/ships?minutes=30"
```

Each key has its own limit of requests per minute and per day, and you can change or delete it at any time. It is shown only once, when you
create it: `api_keys.json` keeps just its hash. The requests of the day are counted in memory, so they start from zero after a restart. That
same screen has the explanation for whoever is going to use it. The API also works with a password to listen: the key is enough.

## Statistics

You turn them on in **Settings → General** and see them in **More → Statistics**:

- **Reception:** stations per day, at what time each band is received, which bands do best and the farthest station of each band and mode. It
  counts everything decoded, with people or in the background. They can also be shown to visitors.
- **Visits:** how many there were, how long, at what time, and which profiles and modes were listened to. Only signed-in users see them.
  Neither addresses nor names are stored, only the totals of each day.

The summaries are kept in `stats.json`, next to `config.toml`, for two years (it can be changed).

## Audio compression

**Settings → General → Audio** is where you choose how the audio travels to the browsers: **ADPCM** (the default, 48 kbit/s per person and
192 on broadcast FM) or **Opus**, which sounds better with less than half the data and has three qualities. Opus is compressed by
[ropus](https://crates.io/crates/ropus) and uses between 2 and 5 % of a core per person. The OpenWebRX apps still get ADPCM.

## Tuning together with a radio

With [Hamlib](https://hamlib.github.io/) the receiver and a transceiver can follow each other: when you move the frequency or mode of one,
the other moves too. Start its `rigctld` program with the model of the radio and the port (`rigctld -m 3073 -r COM5`; `rigctld -l` lists the
models) and turn it on in **Settings → General → Radio**. The **TRX** button shows up next to SCAN, only for signed-in users. It never makes
the radio transmit.

## Your own add-ons

The `.js` and `.css` files in the `plugins` folder, next to `config.toml`, are loaded on the receiver page, in alphabetical order. All
visitors get them, so put only code you trust there. From a `.js` you can use `window.RustySDR`:

```js
RustySDR.tune(9420000, 'am');            // changes the profile if needed
RustySDR.state();                        // { freq_hz, mode, low_cut, high_cut, smeter_db, audio }
RustySDR.subscribe((s) => { document.title = `${s.freq_hz / 1e6} MHz`; });
```

OpenWebRX+ plugins do not work as they are, because they depend on its page.

## Languages

The interface is in English and Spanish. Each visitor chooses the language with the selector in the top bar (also on the map and in the
settings) and it is kept in their browser. First-time visitors see the **default language** of Settings → General (`language = "es"` or
`"en"` in `[server]`); if there is none, that of their browser. The notices and errors of the server arrive in the chosen language; the logs
stay in Spanish. The names of the default profiles are also in Spanish: you can change them in the settings.

To add a language: copy `web/src/i18n/en.ts`, translate it and add it to `web/src/i18n/index.ts` (TypeScript warns if a text is missing), and
add the variant in `crates/rsdr-core/src/i18n.rs`.

## Development

Full architecture: [docs/ARQUITECTURA.md](docs/ARQUITECTURA.md) (in Spanish).

### Trying it

```bash
# 1. Build the web page (it gets embedded in the binary)
cd web
npm install
npm run build
cd ..

# 2. Server: open http://localhost:8073
cargo run -p rustysdr

# 3. Desktop app (same interface in its own window)
cd apps/desktop
npx @tauri-apps/cli@2 dev
```

The desktop app needs neither a browser nor a separate server: it brings its own inside. The settings, the map and the other pages open in
their own window, and links to other sites, in your browser. It keeps its configuration apart from the web version, in
`%APPDATA%\io.github.rustysdr.desktop` (Windows), `~/Library/Application Support/io.github.rustysdr.desktop` (macOS) or
`~/.config/io.github.rustysdr.desktop` (Linux). If the port is taken, it uses the next free one. To build the installer for your system:
`npx @tauri-apps/cli@2 build` in `apps/desktop`.

To work on the interface with instant reload: leave `cargo run -p rustysdr` running and, in another terminal, `cd web && npm run dev` (it
opens http://localhost:5173 and forwards the API to the server).

### Requirements

- [Rust](https://rustup.rs) stable (1.88 or newer).
- [Node.js](https://nodejs.org) 22.
- For the desktop app, the Tauri requirements for your system: <https://v2.tauri.app/start/prerequisites/> (on Windows: Microsoft C++ Build
  Tools and WebView2, which already comes with Windows 10/11).

### Structure

| Folder | Contents |
| --- | --- |
| `crates/rsdr-core` | Configuration (`config.toml`), readable frequencies and protocol v2 |
| `crates/rsdr-dsp` | Waterfall FFT, filters, demodulators, AGC and ADPCM codec |
| `crates/rsdr-device` | Drivers: RTL-SDR over USB (pure Rust), rtl_tcp, SoapySDR and simulated |
| `crates/rsdr-server` | HTTP/WebSocket server with the web page embedded and OpenWebRX+ compatibility at `/ws/` |
| `apps/rustysdr` | Server binary |
| `apps/desktop` | Desktop app with Tauri 2 |
| `web/` | Web interface in React + TypeScript + Vite (WebGL2 waterfall) |
| `docker/` | Dockerfile |
| `site/` | Project website and screenshots |

### Tests

```bash
cargo test
cargo clippy --workspace
cargo run --release -p rsdr-dsp --example bench   # CPU per listener and per mode
cd web && npm run typecheck
```

### Project website

It lives in `site/`: the texts in `en.mjs` and `es.mjs`, and the screenshots in `img/`. `node site/build.mjs` builds it in `site/dist`, and
each push to `main` that touches it publishes it on GitHub Pages ([web.yml](.github/workflows/web.yml)).

### Releasing a version

```bash
node version.mjs parche   # fixes: 0.1.0 → 0.1.1 (also: menor = minor, mayor = major)
git push
```

The number is only in `Cargo.toml`; the command raises it and makes the commit. With each push to `main`, GitHub runs the tests and, if the
number is new, builds the installers and the Docker image and publishes everything together, with the list of commits as the release notes
([versiones.yml](.github/workflows/versiones.yml)). If something fails, nothing is published: fix it and push again, without changing the
number.

## Licence

AGPL-3.0-or-later, like OpenWebRX+. The JS8 dictionary is that of JS8Call, © Jordan Sherer KN4CRD, GPL-3.0.
