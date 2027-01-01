//! Les pseudos viennent des autres membres : ils ne doivent ni cacher de caractères, ni passer pour quelqu'un d'autre.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use unicode_security::GeneralSecurityProfile;
use unicode_security::confusable_detection::skeleton;

pub const PSEUDO_MAX: usize = 24;
/// Le fil écrit « moi » devant les messages de l'utilisateur.
const RESERVE: &str = "moi";

/// Ne garde que ce qui se voit : lettres et chiffres de toutes les langues, ponctuation simple, emojis. Les coches et les
/// symboles de leur famille sont retirés : « Bob ✔ » passerait pour une adresse vérifiée.
pub fn nettoyer_pseudo(pseudo: &str) -> Option<String> {
    let visible = |c: &char| match c {
        '\u{200B}'..='\u{200F}' | '\u{1F5F8}' | '\u{1F5F9}' => false,
        ' '..='~' | '’' | '\u{1F300}'..='\u{1FAFF}' => true,
        c => c.identifier_allowed(),
    };
    let propre: String = pseudo.nfkc().filter(visible).take(PSEUDO_MAX).collect();
    let propre = propre.split_whitespace().collect::<Vec<_>>().join(" ");
    propre.chars().any(char::is_alphanumeric).then_some(propre)
}

/// Pour le pseudo que l'utilisateur se choisit.
pub fn choisir_pseudo(pseudo: &str) -> Result<String, &'static str> {
    let propre = nettoyer_pseudo(pseudo).ok_or("Il faut un pseudo, avec au moins une lettre ou un chiffre.")?;
    if est_reserve(&propre) { Err("«\u{a0}moi\u{a0}» désigne déjà tes propres messages. Prends un autre pseudo.") } else { Ok(propre) }
}

pub fn est_reserve(pseudo: &str) -> bool {
    meme_nom(pseudo, RESERVE)
}

/// Vrai si deux pseudos se confondent à l'œil : casse, accents, espaces, ou lettres jumelles d'un autre alphabet.
pub fn meme_nom(un: &str, autre: &str) -> bool {
    silhouette(un) == silhouette(autre)
}

fn silhouette(pseudo: &str) -> String {
    // Deux passes : un « I » majuscule imite un « l », et cela ne se voit qu'avant de passer en minuscules.
    let minuscules = skeleton(pseudo).collect::<String>().to_lowercase();
    skeleton(&minuscules)
        .nfd()
        .filter(|c| !is_combining_mark(*c) && c.is_alphanumeric())
        .map(|c| match c {
            'i' | '1' => 'l',
            '0' => 'o',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caracteres_caches_et_pseudos_vides() {
        for cache in ['\u{AD}', '\u{34F}', '\u{61C}', '\u{115F}', '\u{180E}', '\u{200D}', '\u{202E}', '\u{2066}', '\u{3164}', '\u{FE0F}', '\u{FEFF}', '\u{E0041}', '\u{2800}', '\u{7}'] {
            assert_eq!(nettoyer_pseudo(&format!("Eli{cache}se")).as_deref(), Some("Elise"), "U+{:04X}", cache as u32);
        }
        for vide in ["", "   ", "\u{2800}\u{2800}", "\u{3164}", "...", " \u{202E} "] {
            assert_eq!(nettoyer_pseudo(vide), None, "{vide:?}");
        }
        for coche in ['✓', '✔', '✅', '☑', '🗸', '🗹'] {
            assert_eq!(nettoyer_pseudo(&format!("Bob {coche}")).as_deref(), Some("Bob"), "{coche}");
        }
        for garde in ["Élise", "Jean-Luc d'Arc", "Chloé_42", "Саша", "日本語", "محمد", "Norman 🔥"] {
            assert_eq!(nettoyer_pseudo(garde).as_deref(), Some(garde));
        }
        assert_eq!(nettoyer_pseudo("  Norman\u{200B}\n ").as_deref(), Some("Norman"));
        assert_eq!(nettoyer_pseudo(&"é".repeat(80)).unwrap().chars().count(), PSEUDO_MAX);
    }

    #[test]
    fn jumeaux_reconnus() {
        for (un, autre) in [("Alice", "alice"), ("Alice", "Аlice"), ("Alice", "AIice"), ("Alice", "A1ice"), ("Élise", "Elise"), ("Élise", "E\u{301}lise"), ("Bob", "B o b."), ("Bob", "B0b"), ("moi", "Moi"), ("moi", "mоi")] {
            assert!(meme_nom(un, autre), "{un} et {autre}");
        }
        for (un, autre) in [("Alice", "Alicia"), ("Zina", "Élise"), ("Bob 2", "Bob 3"), ("Саша", "Маша")] {
            assert!(!meme_nom(un, autre), "{un} et {autre}");
        }
        assert!(choisir_pseudo("MOI").is_err() && choisir_pseudo("Moira").is_ok());
    }
}
