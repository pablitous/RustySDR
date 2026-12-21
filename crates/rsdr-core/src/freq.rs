//! Frecuencias legibles: `"98.0 MHz"`, `"2.4MHz"`, `"7100 kHz"` o un número en Hz.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::fmt;
use std::str::FromStr;

/// Una frecuencia o tasa de muestreo en hercios.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Hz(pub u64);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("frecuencia inválida: {0:?} (ejemplos válidos: \"98.0 MHz\", \"2400 kHz\", 145000000)")]
pub struct ParseHzError(String);

impl FromStr for Hz {
    type Err = ParseHzError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseHzError(s.to_string());
        let t = s.trim();
        let split = t.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(t.len());
        let (num, unit) = t.split_at(split);
        let num: f64 = num.trim().replace('_', "").parse().map_err(|_| err())?;
        let mult = match unit.trim().to_ascii_lowercase().as_str() {
            "" | "hz" => 1.0,
            "k" | "khz" => 1e3,
            "m" | "mhz" => 1e6,
            "g" | "ghz" => 1e9,
            _ => return Err(err()),
        };
        let v = (num * mult).round();
        if !v.is_finite() || v < 0.0 {
            return Err(err());
        }
        Ok(Hz(v as u64))
    }
}

impl fmt::Display for Hz {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = self.0 as f64;
        if self.0 >= 1_000_000_000 {
            write!(f, "{} GHz", trim(v / 1e9))
        } else if self.0 >= 1_000_000 {
            write!(f, "{} MHz", trim(v / 1e6))
        } else if self.0 >= 1_000 {
            write!(f, "{} kHz", trim(v / 1e3))
        } else {
            write!(f, "{} Hz", self.0)
        }
    }
}

fn trim(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Serialize for Hz {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Hz {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl de::Visitor<'_> for V {
            type Value = Hz;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("una frecuencia como \"98.0 MHz\" o un número en Hz")
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Hz, E> {
                Ok(Hz(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Hz, E> {
                u64::try_from(v).map(Hz).map_err(E::custom)
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Hz, E> {
                if v >= 0.0 {
                    Ok(Hz(v.round() as u64))
                } else {
                    Err(E::custom("frecuencia negativa"))
                }
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Hz, E> {
                v.parse().map_err(E::custom)
            }
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_units() {
        assert_eq!("98.0 MHz".parse(), Ok(Hz(98_000_000)));
        assert_eq!("2.4MHz".parse(), Ok(Hz(2_400_000)));
        assert_eq!("7100 kHz".parse(), Ok(Hz(7_100_000)));
        assert_eq!("1.2 GHz".parse(), Ok(Hz(1_200_000_000)));
        assert_eq!("145_000_000".parse(), Ok(Hz(145_000_000)));
        assert!("12 parsecs".parse::<Hz>().is_err());
        assert!("-5 MHz".parse::<Hz>().is_err());
    }

    #[test]
    fn displays_compact() {
        assert_eq!(Hz(98_000_000).to_string(), "98 MHz");
        assert_eq!(Hz(2_400_000).to_string(), "2.4 MHz");
        assert_eq!(Hz(144_800_000).to_string(), "144.8 MHz");
        assert_eq!(Hz(500).to_string(), "500 Hz");
    }
}
