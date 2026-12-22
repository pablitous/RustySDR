//! Emisoras de onda corta al aire en este momento, según los horarios de EiBi.
//!
//! La lista de la temporada se baja de <http://www.eibispace.de/> la primera vez que alguien la
//! pide y después una vez por semana; queda en `eibi.csv`, junto a `config.toml`. Los códigos de
//! idioma, país y planta transmisora están en `data/eibi`.

use crate::AppState;
use crate::admin::ApiError;
use crate::decode::wsjt::now_ms;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rsdr_core::text;
use rsdr_dsp::demod::Mode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

const SERVER: &str = "www.eibispace.de:80";
const MAX_SIZE: u64 = 8 * 1024 * 1024;
const DAY: i64 = 86_400_000;
const KEEP: i64 = 7 * DAY;
/// Si no se pudo bajar, cuánto esperar para probar de nuevo.
const RETRY: i64 = 10 * 60_000;

#[derive(Deserialize)]
struct Codes {
    /// Nombre en inglés y, si tiene, su código ISO 639-3.
    languages: HashMap<String, Vec<String>>,
    /// Código ISO 3166 de cada país, o su nombre si no tiene.
    countries: HashMap<String, String>,
    /// Plantas por país: nombre, latitud y longitud.
    sites: HashMap<String, HashMap<String, (String, f64, f64)>>,
}

static CODES: LazyLock<Codes> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/eibi/codes.json")).expect("codes.json es válido")
});

/// Bandas de radiodifusión (kHz): lo que está acá va en AM.
const BROADCAST: [(f64, f64); 16] = [
    (148.5, 283.5),
    (520.0, 1_620.0),
    (2_300.0, 2_495.0),
    (3_200.0, 3_400.0),
    (3_900.0, 4_000.0),
    (4_750.0, 5_060.0),
    (5_730.0, 6_325.0),
    (7_200.0, 7_600.0),
    (9_250.0, 9_995.0),
    (11_500.0, 12_160.0),
    (13_570.0, 13_870.0),
    (15_005.0, 15_830.0),
    (17_480.0, 17_900.0),
    (18_900.0, 19_020.0),
    (21_450.0, 21_850.0),
    (25_670.0, 26_100.0),
];

/// Bandas de barcos y aviones (kHz): lo que está acá y no es una emisora de radiodifusión va en USB.
const SERVICE: [(f64, f64); 17] = [
    (1_620.0, 3_155.0),
    (3_400.0, 3_500.0),
    (4_000.0, 4_750.0),
    (5_450.0, 5_730.0),
    (6_200.0, 6_765.0),
    (8_100.0, 9_040.0),
    (9_996.0, 10_100.0),
    (11_175.0, 11_400.0),
    (12_230.0, 13_360.0),
    (15_010.0, 15_100.0),
    (16_360.0, 17_410.0),
    (17_900.0, 18_030.0),
    (18_780.0, 18_900.0),
    (19_680.0, 19_800.0),
    (21_924.0, 22_855.0),
    (23_200.0, 23_350.0),
    (25_070.0, 25_210.0),
];

/// Una fecha, como la necesitan los horarios.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Date {
    year: i64,
    month: u32,
    day: u32,
    /// 1 = lunes … 7 = domingo.
    weekday: u32,
}

impl Date {
    fn from_ms(ms: i64) -> Self {
        let days = ms.div_euclid(DAY);
        let (year, month, day) = crate::http::civil(days);
        Self {
            year,
            month,
            day,
            weekday: (days + 3).rem_euclid(7) as u32 + 1,
        }
    }

    /// Es uno de los últimos siete días del mes.
    fn last_week(self, ms: i64) -> bool {
        Self::from_ms(ms + 7 * DAY).month != self.month
    }
}

/// Temporada de radiodifusión: `a26` va del último domingo de marzo al último de octubre, y `b26`
/// desde ahí hasta marzo del año siguiente.
fn season(ms: i64) -> String {
    let d = Date::from_ms(ms);
    let changed = {
        // El último domingo del mes ya pasó, o es hoy.
        let sunday = d.day as i64 - (d.weekday % 7) as i64;
        sunday + 7 > 31
    };
    let (letter, year) = match d.month {
        1 | 2 => ('b', d.year - 1),
        3 if !changed => ('b', d.year - 1),
        10 if changed => ('b', d.year),
        11 | 12 => ('b', d.year),
        _ => ('a', d.year),
    };
    format!("{letter}{:02}", year.rem_euclid(100))
}

const WEEK: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn weekday(s: &str) -> Option<u32> {
    WEEK.iter().position(|d| *d == s).map(|i| i as u32 + 1)
}

/// Si transmite en una fecha. `None`: no se sabe (irregular, de prueba…).
fn airs(days: &str, ms: i64) -> Option<bool> {
    let d = Date::from_ms(ms);
    if days.is_empty() || days == "LSB" || days == "USB" {
        return Some(true);
    }
    // Una fecha: `24Dec`.
    let digits = days.bytes().take_while(u8::is_ascii_digit).count();
    let (number, rest) = days.split_at(digits);
    if let Some(m) = MONTHS.iter().position(|m| *m == rest) {
        return Some(m as u32 + 1 == d.month && number.parse() == Ok(d.day));
    }
    // El primer sábado del mes: `1.Sa`. El último domingo: `Last7`.
    if let Some(day) = rest.strip_prefix('.').and_then(weekday) {
        let week: u32 = number.parse().ok()?;
        return Some(d.weekday == day && d.day.div_ceil(7) == week);
    }
    if let Some(day) = days.strip_prefix("Last") {
        let day = weekday(day).or_else(|| day.parse().ok())?;
        return Some(d.weekday == day && d.last_week(ms));
    }
    if !number.is_empty() && rest.is_empty() {
        return Some(number.contains(char::from_digit(d.weekday, 10)?));
    }
    // `Mo-Fr`, `Tu,Th`, `SaSu`.
    let mut on = false;
    for part in days.split(',') {
        if let Some((a, b)) = part.split_once('-') {
            let (a, b) = (weekday(a)?, weekday(b)?);
            on |= if a <= b {
                (a..=b).contains(&d.weekday)
            } else {
                d.weekday >= a || d.weekday <= b
            };
        } else {
            if !part.is_ascii() || part.len() % 2 != 0 {
                return None;
            }
            for i in (0..part.len()).step_by(2) {
                on |= weekday(&part[i..i + 2])? == d.weekday;
            }
        }
    }
    Some(on)
}

#[derive(Debug)]
struct Row {
    khz: f64,
    /// Minutos del día, UTC.
    start: i64,
    end: i64,
    days: String,
    country: String,
    station: String,
    language: String,
    target: String,
    site: String,
    /// Fechas (mes, día) entre las que transmite, si no es toda la temporada.
    dates: Option<((u32, u32), (u32, u32))>,
}

impl Row {
    fn parse(line: &str, season: &str) -> Option<Self> {
        let f: Vec<&str> = line.trim_end().split(';').collect();
        let [
            khz,
            time,
            days,
            country,
            station,
            language,
            target,
            site,
            kind,
            from,
            to,
            ..,
        ] = f[..]
        else {
            return None;
        };
        // 8 = inactiva; 4 y 5 = solo en invierno o en verano (del hemisferio norte).
        let other_season = if season.starts_with('a') { "4" } else { "5" };
        if kind == "8" || kind == other_season || matches!(days, "alt" | "harm" | "imod") {
            return None;
        }
        let minute = |s: &str| -> Option<i64> {
            let n: i64 = s.parse().ok()?;
            (n <= 2400).then_some(n / 100 * 60 + n % 100)
        };
        let (start, end) = time.split_once('-')?;
        // `0401` = 4 de enero; entre corchetes va cuándo se oyó por última vez.
        let date = |s: &str| -> Option<(u32, u32)> {
            let s = s.split('[').next()?;
            Some((s.get(2..4)?.parse().ok()?, s.get(..2)?.parse().ok()?))
        };
        Some(Self {
            khz: khz.parse().ok()?,
            start: minute(start)?,
            end: minute(end)?,
            days: days.into(),
            country: country.into(),
            station: station.into(),
            language: language.into(),
            target: target.into(),
            site: site.into(),
            dates: date(from).zip(date(to)),
        })
    }

    /// Hasta qué minuto del día está al aire ahora, y si es seguro. `None` = no está.
    fn on_air(&self, now: i64) -> Option<(i64, bool)> {
        let minute = now.rem_euclid(DAY) / 60_000;
        let crosses = self.end <= self.start;
        // Lo que empezó antes de medianoche cuenta como del día anterior.
        let day = if crosses && minute < self.end {
            now - DAY
        } else if minute >= self.start && (crosses || minute < self.end) {
            now
        } else {
            return None;
        };
        if let Some((from, to)) = self.dates {
            let d = Date::from_ms(day);
            let today = (d.month, d.day);
            let inside = if from <= to {
                from <= today && today <= to
            } else {
                today >= from || today <= to
            };
            if !inside {
                return None;
            }
        }
        match airs(&self.days, day) {
            Some(false) => None,
            Some(true) => Some((self.end % 1440, true)),
            None => Some((self.end % 1440, false)),
        }
    }

    /// Dónde está la planta: el país y, si se sabe cuál es, sus datos.
    fn site(&self) -> (&str, Option<&'static (String, f64, f64)>) {
        // `/PHL-t` = desde otro país.
        let (country, code) = match self.site.strip_prefix('/') {
            Some(s) => s.split_once('-').unwrap_or((s, "")),
            None => (self.country.as_str(), self.site.as_str()),
        };
        let sites = CODES.sites.get(country);
        let site = sites.and_then(|s| {
            // Sin código es la planta principal, o la única.
            s.get(code)
                .or_else(|| (code.is_empty() && s.len() == 1).then(|| s.values().next())?)
        });
        (country, site)
    }
}

/// Una emisora al aire.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OnAir {
    /// Frecuencia y modo para sintonizarla.
    freq_hz: u64,
    mode: &'static str,
    station: String,
    /// Horario UTC, «HHMM».
    from: String,
    to: String,
    /// Código ISO 639-3 (si tiene) y nombre en inglés de cada idioma.
    languages: Vec<(Option<&'static str>, &'static str)>,
    /// Hacia dónde: una zona (`SAm`, `Eu`…) o un país (código ISO, o nombre si no tiene).
    #[serde(skip_serializing_if = "Option::is_none")]
    area: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    towards: Option<String>,
    /// Código ISO del país de la planta, o su nombre si no tiene.
    country: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lon: Option<f64>,
    /// No transmite siempre que dice el horario.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    irregular: bool,
}

pub struct Schedule {
    season: String,
    /// Cuándo se bajó (ms desde 1970).
    fetched: i64,
    rows: Vec<Row>,
    /// Emisoras que transmiten sobre todo en bandas de radiodifusión: van en AM también afuera.
    broadcasters: std::collections::HashSet<String>,
}

fn within(bands: &[(f64, f64)], khz: f64) -> bool {
    bands.iter().any(|(a, b)| (*a..=*b).contains(&khz))
}

impl Schedule {
    fn parse(csv: &[u8], season: &str, fetched: i64) -> Option<Self> {
        // El archivo viene en Latin-1.
        let text: String = csv.iter().map(|&b| b as char).collect();
        if !text.starts_with("kHz") {
            return None;
        }
        let rows: Vec<Row> = text
            .lines()
            .skip(1)
            .filter_map(|l| Row::parse(l, season))
            .collect();
        if rows.is_empty() {
            return None;
        }
        let mut share: HashMap<&str, (usize, usize)> = HashMap::new();
        for r in &rows {
            let s = share.entry(&r.station).or_default();
            s.0 += usize::from(within(&BROADCAST, r.khz));
            s.1 += 1;
        }
        let broadcasters = share
            .iter()
            .filter(|(_, (inside, all))| inside * 3 > *all)
            .map(|(name, _)| name.to_string())
            .collect();
        Some(Self {
            season: season.into(),
            fetched,
            rows,
            broadcasters,
        })
    }

    /// Frecuencia y modo para oírla. El modo no figura en la lista, salvo en las utilitarias.
    fn tuning(&self, r: &Row) -> (u64, &'static str) {
        let hz = (r.khz * 1000.0).round() as u64;
        let mode = match r.language.as_str() {
            "-HF" => "hfdl",
            "-CW" => Mode::Cw.name(),
            "-TS" if r.khz < 148.5 => Mode::Cw.name(),
            "-TS" | "-MX" | "-EC" => Mode::Am.name(),
            // El fax se lista por el centro de la señal, 1900 Hz arriba de donde se sintoniza.
            _ if r.station.contains("Fax") => return (hz.saturating_sub(1_900), "fax"),
            "-TY" => Mode::Usb.name(),
            _ if r.days == "LSB" => Mode::Lsb.name(),
            _ if r.days == "USB" => Mode::Usb.name(),
            _ if r.station.contains("Numbers") => Mode::Usb.name(),
            _ if within(&SERVICE, r.khz)
                && !within(&BROADCAST, r.khz)
                && !self.broadcasters.contains(&r.station) =>
            {
                Mode::Usb.name()
            }
            _ => Mode::Am.name(),
        };
        (hz, mode)
    }

    fn on_air(&self, now: i64) -> Vec<OnAir> {
        let country = |c: &str| CODES.countries.get(c).cloned().unwrap_or_else(|| c.into());
        let clock = |m: i64| format!("{:02}{:02}", m / 60, m % 60);
        self.rows
            .iter()
            .filter_map(|r| {
                let (to, sure) = r.on_air(now)?;
                let (freq_hz, mode) = self.tuning(r);
                let (host, site) = r.site();
                Some(OnAir {
                    freq_hz,
                    mode,
                    station: r.station.clone(),
                    from: clock(r.start),
                    to: clock(to),
                    languages: r
                        .language
                        .split(',')
                        .filter_map(|l| CODES.languages.get(l))
                        .map(|l| (l.get(1).map(String::as_str), l[0].as_str()))
                        .collect(),
                    area: (!r.target.is_empty() && !CODES.countries.contains_key(&r.target))
                        .then(|| r.target.clone()),
                    towards: CODES.countries.get(&r.target).cloned(),
                    country: country(host),
                    site: site.map(|s| s.0.as_str()),
                    lat: site.map(|s| s.1),
                    lon: site.map(|s| s.2),
                    irregular: !sure,
                })
            })
            .collect()
    }
}

/// La lista en uso; se carga recién cuando alguien la pide.
pub struct Broadcasts {
    path: PathBuf,
    server: String,
    state: tokio::sync::Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    schedule: Option<Arc<Schedule>>,
    failed: i64,
}

impl Broadcasts {
    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path.with_file_name("eibi.csv")
    }

    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            server: SERVER.into(),
            state: Default::default(),
        }
    }

    async fn schedule(&self, now: i64) -> Result<Arc<Schedule>, String> {
        let mut st = self.state.lock().await;
        let season = season(now);
        if st.schedule.is_none() {
            st.schedule = self.load().await.map(Arc::new);
        }
        let fresh = |s: &Schedule| s.season == season && now - s.fetched < KEEP;
        if let Some(s) = st.schedule.as_ref().filter(|s| fresh(s)) {
            return Ok(s.clone());
        }
        let mut problem = "—".to_string();
        if now - st.failed >= RETRY {
            match self.download(&season, now).await {
                Ok(s) => st.schedule = Some(Arc::new(s)),
                Err(e) => {
                    tracing::warn!("no se pudieron bajar los horarios de EiBi: {e}");
                    st.failed = now;
                    problem = e;
                }
            }
        }
        // Una lista vieja sirve más que ninguna.
        st.schedule.clone().ok_or(problem)
    }

    async fn download(&self, season: &str, now: i64) -> Result<Schedule, String> {
        let path = format!("/dx/sked-{season}.csv");
        let time = std::time::Duration::from_secs(60);
        let (code, body) =
            tokio::time::timeout(time, crate::http::get(&self.server, &path, MAX_SIZE))
                .await
                .map_err(|_| "timeout".to_string())?
                .map_err(|e| e.to_string())?;
        if code != 200 {
            return Err(format!("{} {code}", self.server));
        }
        let schedule = Schedule::parse(&body, season, now)
            .ok_or_else(|| format!("{path}: formato desconocido"))?;
        tracing::info!(
            "horarios de EiBi ({season}): {} transmisiones",
            schedule.rows.len()
        );
        // La primera línea dice de qué temporada es y cuándo se bajó.
        let mut file = format!("# {season} {now}\n").into_bytes();
        file.extend(&body);
        if let Err(e) = tokio::fs::write(&self.path, file).await {
            tracing::warn!("no se pudo guardar {}: {e}", self.path.display());
        }
        Ok(schedule)
    }

    async fn load(&self) -> Option<Schedule> {
        let data = tokio::fs::read(&self.path).await.ok()?;
        let end = data.iter().position(|&b| b == b'\n')?;
        let head = std::str::from_utf8(&data[..end]).ok()?;
        let (season, fetched) = head.strip_prefix("# ")?.split_once(' ')?;
        Schedule::parse(&data[end + 1..], season, fetched.trim().parse().ok()?)
    }
}

/// `GET /api/v2/broadcasts`: lo que está al aire ahora.
pub async fn now(
    State(app): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let now = now_ms();
    let s = app.broadcasts.schedule(now).await.map_err(|e| {
        ApiError(
            StatusCode::BAD_GATEWAY,
            text!(
                "no se pudieron bajar los horarios de EiBi ({e})",
                "could not download the EiBi schedules ({e})"
            ),
        )
    })?;
    let body = compact(&s.on_air(now), &s.season).to_string();
    let zip = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("gzip"));
    let json = (header::CONTENT_TYPE, "application/json");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    if zip
        && gz.write_all(body.as_bytes()).is_ok()
        && let Ok(packed) = gz.finish()
    {
        return Ok(([json, (header::CONTENT_ENCODING, "gzip")], packed).into_response());
    }
    Ok(([json], body).into_response())
}

/// Las plantas se repiten mucho: van aparte, y cada emisora dice el número de la suya.
fn compact(list: &[OnAir], season: &str) -> Value {
    let mut sites: Vec<Value> = Vec::new();
    let mut index: BTreeMap<(String, Option<&str>), usize> = BTreeMap::new();
    let stations: Vec<Value> = list
        .iter()
        .map(|s| {
            let at = *index.entry((s.country.clone(), s.site)).or_insert_with(|| {
                sites.push(
                    json!({ "country": s.country, "name": s.site, "lat": s.lat, "lon": s.lon }),
                );
                sites.len() - 1
            });
            json!({
                "freq_hz": s.freq_hz, "mode": s.mode, "station": s.station, "from": s.from,
                "to": s.to, "languages": s.languages, "area": s.area,
                "towards": s.towards, "site": at,
                "irregular": s.irregular,
            })
        })
        .collect();
    json!({ "season": season, "sites": sites, "stations": stations })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lunes 21 de diciembre de 2026, 00:00 UTC.
    const MONDAY: i64 = 1_797_811_200_000;
    const HOUR: i64 = 3_600_000;

    #[test]
    fn dates_and_seasons() {
        let d = Date::from_ms(MONDAY);
        assert_eq!((d.year, d.month, d.day, d.weekday), (2026, 12, 21, 1));
        let at = |days: i64| season(MONDAY + days * DAY);
        assert_eq!(at(0), "b26");
        assert_eq!(at(20), "b26"); // enero
        // El último domingo de marzo de 2027 es el 28.
        assert_eq!((at(96).as_str(), at(97).as_str()), ("b26", "a27"));
        // Y el de octubre de 2026, el 25.
        assert_eq!((at(-58).as_str(), at(-57).as_str()), ("a26", "b26"));
    }

    #[test]
    fn days_of_operation() {
        let week = |days: &str| -> String {
            (0..7)
                .map(|i| match airs(days, MONDAY + i * DAY) {
                    Some(true) => 'x',
                    Some(false) => '.',
                    None => '?',
                })
                .collect()
        };
        for (days, expected) in [
            ("", "xxxxxxx"),
            ("Mo-Fr", "xxxxx.."),
            ("We-Mo", "x.xxxxx"),
            ("Tu,Th", ".x.x..."),
            ("SaSu", ".....xx"),
            ("156", "x...xx."),
            ("24Dec", "...x..."),
            ("4.Sa", ".....x."),
            ("1.Sa", "......."),
            ("Last7", "......x"),
            ("USB", "xxxxxxx"),
            ("irr", "???????"),
            ("Ram", "???????"),
        ] {
            assert_eq!(week(days), expected, "{days}");
        }
    }

    const CSV: &str = "kHz:75;Time(UTC):93;Days:59;ITU:49;Station:201;Lng:49;Target:62;Remarks:135;P:35;Start:60;Stop:60;\n\
        15345;2300-0100;Mo;ARG;Radio Nacional;S;SAm;g;1;;[0125]\n\
        9490;1800-2100;24Dec;D;NDR Gru\u{df};D;SAs;n;6;2811;2412\n\
        8927;0000-2400;;USA;San Francisco HFDL(ID1);-HF;WNA;dx;1;;\n\
        12920;0000-2400;;TWN;Sound of Hope;M;FE;;1;;\n\
        9500;0000-2400;;TWN;Sound of Hope;M;FE;;1;;\n\
        9280;0000-2400;;TWN;Sound of Hope;M;FE;;1;;\n\
        6655;0000-2400;;USA;San Francisco Radio NP;E;NOc;/HWA-m;1;;\n\
        9220;0000-2400;;B;Radio Fronteira;P;B;;1;;\n\
        4235;0000-2400;;USA;NMF Fax Boston MA;-TY;ENA;b;1;;\n\
        5000;0000-2400;;USA;Verano;E;NAm;;5;;\n\
        5010;0000-2400;;USA;Apagada;E;NAm;;8;;\n\
        6100;0000-2400;irr;TRD;Prueba;E;Car;;1;;\n";

    fn schedule() -> Schedule {
        let latin: Vec<u8> = CSV.chars().map(|c| c as u8).collect();
        Schedule::parse(&latin, "b26", 0).unwrap()
    }

    #[test]
    fn knows_what_is_on_the_air() {
        let s = schedule();
        let at = |ms: i64| -> Vec<OnAir> { s.on_air(ms) };
        let find = |ms: i64, name: &str| at(ms).into_iter().find(|o| o.station.starts_with(name));
        // Cruza la medianoche: la del lunes sigue el martes a la 0:30, pero no la del domingo.
        assert!(find(MONDAY + 23 * HOUR, "Radio Nac").is_some());
        assert!(find(MONDAY + DAY + HOUR / 2, "Radio Nac").is_some());
        assert!(find(MONDAY + HOUR / 2, "Radio Nac").is_none());
        assert!(find(MONDAY + 22 * HOUR, "Radio Nac").is_none());

        let r = find(MONDAY + 23 * HOUR, "Radio Nac").unwrap();
        assert_eq!((r.freq_hz, r.mode), (15_345_000, "am"));
        assert_eq!((r.from.as_str(), r.to.as_str()), ("2300", "0100"));
        assert_eq!(r.languages[0].0, Some("spa"));
        assert_eq!(
            (r.country.as_str(), r.site),
            ("AR", Some("General Pacheco"))
        );

        assert!(find(MONDAY + 3 * DAY + 19 * HOUR, "NDR Gru\u{df}").is_some());
        assert!(find(MONDAY + 19 * HOUR, "NDR").is_none());
        for gone in ["Verano", "Apagada"] {
            assert!(find(MONDAY, gone).is_none());
        }
        let p = find(MONDAY, "Prueba").unwrap();
        assert!(p.irregular && p.lat.is_some(), "la única planta del país");
    }

    #[test]
    fn guesses_the_mode() {
        let s = schedule();
        let list = s.on_air(MONDAY);
        let tuning = |name: &str| {
            let o = list.iter().find(|o| o.station.contains(name)).unwrap();
            (o.freq_hz, o.mode)
        };
        assert_eq!(tuning("HFDL"), (8_927_000, "hfdl"));
        // Fuera de banda, pero es una emisora de radiodifusión.
        assert_eq!(tuning("Hope"), (12_920_000, "am"));
        assert_eq!(tuning("Fronteira"), (9_220_000, "am"));
        assert_eq!(tuning("Radio NP"), (6_655_000, "usb"));
        assert_eq!(tuning("Fax"), (4_233_100, "fax"));
        for o in &list {
            assert!(
                o.mode.parse::<crate::decode::ListenMode>().is_ok(),
                "{}",
                o.mode
            );
        }
        let site = list.iter().find(|o| o.station.ends_with("NP")).unwrap();
        assert_eq!(site.country, "Hawaii");
    }

    #[tokio::test]
    async fn downloads_once_and_keeps_it() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("eibi.csv");
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap().to_string();
        let site = tokio::spawn(async move {
            let (mut s, _) = server.accept().await.unwrap();
            let mut buf = [0; 500];
            let n = s.read(&mut buf).await.unwrap();
            let body: Vec<u8> = CSV.chars().map(|c| c as u8).collect();
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            s.write_all(head.as_bytes()).await.unwrap();
            s.write_all(&body).await.unwrap();
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        let new = |server: &str| Broadcasts {
            server: server.into(),
            ..Broadcasts::new(path.clone())
        };
        let b = new(&address);
        let first = b.schedule(MONDAY).await.unwrap();
        assert!(site.await.unwrap().starts_with("GET /dx/sked-b26.csv HTTP"));
        // Ya no hay servidor: sale de la memoria, o del archivo al reiniciar.
        assert!(Arc::ptr_eq(
            &first,
            &b.schedule(MONDAY + DAY).await.unwrap()
        ));
        let again = new("127.0.0.1:1");
        assert_eq!(again.schedule(MONDAY + DAY).await.unwrap().rows.len(), 10);
        // Pasada la semana no se puede actualizar, y se sigue usando la que hay.
        assert!(again.schedule(MONDAY + 30 * DAY).await.is_ok());
        std::fs::remove_file(&path).unwrap();
        assert!(new("127.0.0.1:1").schedule(MONDAY).await.is_err());
    }

    #[test]
    #[ignore = "necesita la lista de EiBi"]
    fn real_schedule() {
        let csv = std::fs::read(std::env::var("EIBI").unwrap()).unwrap();
        let s = Schedule::parse(&csv, "b26", 0).unwrap();
        for hour in [0, 6, 12, 18] {
            let list = s.on_air(MONDAY + hour * HOUR);
            let placed = list.iter().filter(|o| o.lat.is_some()).count();
            let size = compact(&list, "b26").to_string().len();
            println!(
                "{hour:02} UTC: {} al aire, {placed} con lugar, {size} bytes",
                list.len()
            );
        }
        let odd: Vec<_> = s
            .rows
            .iter()
            .filter(|r| airs(&r.days, MONDAY).is_none() && r.days != "irr")
            .map(|r| r.days.as_str())
            .collect();
        println!("{} filas; días sin entender: {odd:?}", s.rows.len());
    }
}
