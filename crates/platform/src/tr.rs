//! Os textos em duas línguas. O desenho fala pela macro [`tr!`] —
//! `tr!("english text", "texto em português")` — que escolhe o lado da
//! língua em uso. Português é a de fábrica; inglês se escolhe em
//! configurações → sistema (`lang = "en"` no `polystnx.cfg`).
//!
//! `POLYSTNX_LANG=en|pt` vale mais que a configuração: é o atalho dos testes
//! e das fotos.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    En,
    #[default]
    Pt,
}

impl Lang {
    /// A palavra gravada no `polystnx.cfg`.
    pub fn as_str(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Pt => "pt",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "en_us" => Some(Lang::En),
            "pt" | "pt-br" | "pt_br" => Some(Lang::Pt),
            _ => None,
        }
    }

    pub fn other(self) -> Self {
        match self {
            Lang::En => Lang::Pt,
            Lang::Pt => Lang::En,
        }
    }
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// A língua em uso.
pub fn lang() -> Lang {
    static ENV: OnceLock<Option<Lang>> = OnceLock::new();
    let env = || Lang::parse(&std::env::var("POLYSTNX_LANG").ok()?);
    match ENV.get_or_init(env) {
        Some(l) => *l,
        None if ENGLISH.load(Ordering::Relaxed) => Lang::En,
        None => Lang::Pt,
    }
}

/// Troca a língua; vale do próximo quadro em diante, sem reabrir o app.
pub fn set_lang(lang: Lang) {
    ENGLISH.store(lang == Lang::En, Ordering::Relaxed);
}

/// O texto na língua em uso: inglês primeiro, português depois.
#[macro_export]
macro_rules! tr {
    ( $en:expr, $pt:expr $(,)? ) => {
        match $crate::tr::lang() {
            $crate::tr::Lang::En => $en,
            $crate::tr::Lang::Pt => $pt,
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_both_languages() {
        assert_eq!(Lang::parse("PT-BR"), Some(Lang::Pt));
        assert_eq!(Lang::parse(" en_US "), Some(Lang::En));
        assert_eq!(Lang::parse("fr"), None);
        for l in [Lang::En, Lang::Pt] {
            assert_eq!(Lang::parse(l.as_str()), Some(l));
            assert_eq!(l.other().other(), l);
        }
    }
}
