//! Idiomas de los mensajes que el servidor muestra al usuario (errores, avisos).
//!
//! La interfaz web tiene sus propios textos; el servidor solo traduce lo que manda armado: cada
//! texto se escribe en todos los idiomas con [`text!`](crate::text) y se elige al enviarlo, según
//! el idioma del cliente (`lang` en `hello` o `set_lang`, o `Accept-Language` en la API).
//! Los registros (logs) quedan en castellano.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Es,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Es, Lang::En];

    pub fn code(self) -> &'static str {
        match self {
            Lang::Es => "es",
            Lang::En => "en",
        }
    }

    /// `es`, `es-AR`, `EN_us`… → el idioma, si es uno de los nuestros.
    pub fn parse(tag: &str) -> Option<Lang> {
        let base = tag.trim().split(['-', '_']).next()?.to_ascii_lowercase();
        Lang::ALL.into_iter().find(|l| l.code() == base)
    }

    /// El primero que tengamos de un `Accept-Language` (`es-AR,es;q=0.9,en;q=0.8`), respetando
    /// las preferencias `q`. Si no hay ninguno, inglés.
    pub fn from_accept_language(header: &str) -> Lang {
        let mut best: Option<(f32, Lang)> = None;
        for part in header.split(',') {
            let mut it = part.split(';');
            let Some(lang) = it.next().and_then(Lang::parse) else {
                continue;
            };
            let q = it
                .find_map(|p| p.trim().strip_prefix("q="))
                .and_then(|q| q.parse::<f32>().ok())
                .unwrap_or(1.0);
            if best.is_none_or(|(bq, _)| q > bq) {
                best = Some((q, lang));
            }
        }
        best.map_or(Lang::En, |(_, l)| l)
    }
}

/// Un texto en todos los idiomas.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Text {
    pub es: String,
    pub en: String,
}

impl Text {
    pub fn get(&self, lang: Lang) -> &str {
        match lang {
            Lang::Es => &self.es,
            Lang::En => &self.en,
        }
    }

    /// El mismo texto en todos los idiomas (nombres propios, mensajes de otras bibliotecas).
    pub fn same(s: impl Into<String>) -> Text {
        let s = s.into();
        Text {
            es: s.clone(),
            en: s,
        }
    }
}

/// En los registros y la línea de comandos se usa el castellano.
impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.es)
    }
}

/// `text!("Hola {nombre}", "Hello {nombre}")`: arma un [`Text`] con `format!` en cada idioma.
#[macro_export]
macro_rules! text {
    ($es:literal, $en:literal $(,)?) => {
        $crate::i18n::Text {
            es: format!($es),
            en: format!($en),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tags_and_accept_language() {
        assert_eq!(Lang::parse("es-AR"), Some(Lang::Es));
        assert_eq!(Lang::parse("EN_us"), Some(Lang::En));
        assert_eq!(Lang::parse("fr"), None);
        assert_eq!(
            Lang::from_accept_language("es-AR,es;q=0.9,en;q=0.8"),
            Lang::Es
        );
        assert_eq!(
            Lang::from_accept_language("fr-FR,en;q=0.5,es;q=0.7"),
            Lang::Es
        );
        assert_eq!(Lang::from_accept_language("de"), Lang::En);
        let n = 3;
        let t = crate::text!("{n} barcos", "{n} ships");
        assert_eq!((t.get(Lang::Es), t.get(Lang::En)), ("3 barcos", "3 ships"));
    }
}
