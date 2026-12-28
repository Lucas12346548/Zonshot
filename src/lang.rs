//! Système multilingue (français, anglais, espagnol).
//!
//! Principe : le texte français écrit dans le code est la clé. Au moment de dessiner,
//! si la langue n'est pas le français, on cherche la traduction dans une table ; si elle
//! manque, on garde le français (jamais de texte vide ni de plantage). Les utilisateurs
//! français ne paient aucun coût : pas de recherche, on renvoie le texte tel quel.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Fr,
    En,
    Es,
}

impl Lang {
    pub fn code(self) -> u8 {
        match self {
            Lang::Fr => 1,
            Lang::En => 2,
            Lang::Es => 3,
        }
    }
    pub fn from_code(c: u8) -> Option<Lang> {
        match c {
            1 => Some(Lang::Fr),
            2 => Some(Lang::En),
            3 => Some(Lang::Es),
            _ => None,
        }
    }
    /// Nom de la langue dans sa propre langue, pour le sélecteur.
    pub fn name(self) -> &'static str {
        match self {
            Lang::Fr => "Français",
            Lang::En => "English",
            Lang::Es => "Español",
        }
    }
}

// Langue active (1 fr, 2 en, 3 es). 1 par défaut.
static CUR: AtomicU8 = AtomicU8::new(1);

pub fn current() -> Lang {
    Lang::from_code(CUR.load(Ordering::Relaxed)).unwrap_or(Lang::Fr)
}

pub fn set(l: Lang) {
    CUR.store(l.code(), Ordering::Relaxed);
}

/// Applique le réglage : `pref` 0 = suivre Windows, sinon 1 fr / 2 en / 3 es.
pub fn apply(pref: u8) {
    let l = if pref == 0 { detect() } else { Lang::from_code(pref).unwrap_or(Lang::Fr) };
    set(l);
}

/// Langue du système Windows, repliée sur le français si non prise en charge.
pub fn detect() -> Lang {
    #[cfg(windows)]
    unsafe {
        let id = windows::Win32::Globalization::GetUserDefaultUILanguage();
        // Langue principale = 10 bits de poids faible du LANGID.
        match id & 0x3FF {
            0x09 => Lang::En, // anglais
            0x0A => Lang::Es, // espagnol
            0x0C => Lang::Fr, // français
            _ => Lang::Fr,
        }
    }
    #[cfg(not(windows))]
    {
        Lang::Fr
    }
}

fn map(lang: Lang) -> Option<&'static HashMap<&'static str, &'static str>> {
    static EN: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    static ES: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    match lang {
        Lang::Fr => None,
        Lang::En => Some(EN.get_or_init(|| crate::lang_data::EN.iter().copied().collect())),
        Lang::Es => Some(ES.get_or_init(|| crate::lang_data::ES.iter().copied().collect())),
    }
}

/// Traduit un texte français vers la langue active. Français : renvoyé tel quel.
/// Traduction absente : on garde le français (repli sûr).
pub fn t(s: &str) -> &str {
    match map(current()) {
        None => s,
        Some(m) => m.get(s).copied().unwrap_or(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn traduit() {
        // Français : texte inchangé.
        set(Lang::Fr);
        assert_eq!(t("Paramètres"), "Paramètres");
        // Anglais : traduit si connu, sinon garde le français.
        set(Lang::En);
        assert_eq!(t("Paramètres"), "Settings");
        assert_eq!(t("Galerie"), "Gallery");
        assert_eq!(t("texte jamais traduit zzz"), "texte jamais traduit zzz");
        // Espagnol.
        set(Lang::Es);
        assert_eq!(t("Paramètres"), "Ajustes");
        // Les noms de langue ne sont jamais des clés : ils restent tels quels.
        assert_eq!(t("English"), "English");
        set(Lang::Fr);
    }
}
