//! Idiomas da interface. Cada texto fica no lugar onde é usado, com todas as
//! traduções lado a lado: faltar uma é erro de compilação.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "pt-BR")]
    Pt,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Self::En, Self::Pt];

    /// Nome no próprio idioma, para quem não lê o atual.
    pub fn name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Pt => "Português (Brasil)",
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn lang() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == Lang::Pt as u8 { Lang::Pt } else { Lang::En }
}

pub fn set_lang(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// Texto fixo: `tr!("Send", "Enviar")`.
#[macro_export]
macro_rules! tr {
    ($en:expr, $pt:expr $(,)?) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::En => $en,
            $crate::i18n::Lang::Pt => $pt,
        }
    };
}

/// Como `format!`, com um modelo por idioma.
#[macro_export]
macro_rules! trf {
    ($en:literal, $pt:literal $(, $arg:expr)* $(,)?) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::En => format!($en $(, $arg)*),
            $crate::i18n::Lang::Pt => format!($pt $(, $arg)*),
        }
    };
}

/// O atalho como se escreve neste sistema.
#[macro_export]
macro_rules! keys {
    ($key:literal) => {
        if cfg!(target_os = "macos") { concat!("Cmd+", $key) } else { concat!("Ctrl+", $key) }
    };
}
