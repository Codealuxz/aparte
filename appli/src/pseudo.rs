//! Les pseudos viennent des autres membres : ils ne doivent ni cacher de caractères, ni passer pour quelqu'un d'autre.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use unicode_security::GeneralSecurityProfile;
use unicode_security::confusable_detection::skeleton;

pub const PSEUDO_MAX: usize = 24;
/// Le fil écrit « Me » devant les messages de l'utilisateur, « moi » avant la 1.2, et « @everyone » prévient tout le groupe.
const MOI: [&str; 2] = ["me", "moi"];
pub const TOUS: &str = "everyone";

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

/// Le nom d'un groupe arrive dans une invitation : mêmes règles que pour un pseudo.
pub fn nettoyer_nom(nom: &str) -> Option<String> {
    nettoyer_pseudo(nom)
}

/// Pour le pseudo que l'utilisateur se choisit.
pub fn choisir_pseudo(pseudo: &str) -> Result<String, &'static str> {
    let propre = nettoyer_pseudo(pseudo).ok_or("You need a name with at least one letter or number.")?;
    match &propre {
        p if MOI.iter().any(|moi| meme_nom(p, moi)) => Err("That's how aparte labels your own messages. Pick another name."),
        p if est_reserve(p) && !meme_nom(p, TOUS) => Err("aparte uses “verified” for checked addresses. Pick another name."),
        p if meme_nom(p, TOUS) => Err("“@everyone” already pings the whole group. Pick another name."),
        _ => Ok(propre),
    }
}

/// Les noms que l'appli emploie, et ceux qui imiteraient sa marque de vérification.
pub fn est_reserve(pseudo: &str) -> bool {
    MOI.iter().chain([&TOUS]).any(|nom| meme_nom(pseudo, nom)) || silhouette(pseudo).contains(&silhouette("verifi"))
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
            '5' => 's',
            '8' => 'b',
            'q' | '9' => 'g',
            c => c,
        })
        .collect::<String>()
        .replace("vv", "w")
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
        for (un, autre) in [("Alice", "alice"), ("Alice", "Аlice"), ("Alice", "AIice"), ("Alice", "A1ice"), ("Élise", "Elise"), ("Élise", "E\u{301}lise"), ("Bob", "B o b."), ("Bob", "B0b"), ("moi", "Moi"), ("moi", "mоi"), ("Bob", "8ob"), ("William", "VVilliam"), ("Morgan", "Morqan"), ("Morgan", "M0rgan")] {
            assert!(meme_nom(un, autre), "{un} et {autre}");
        }
        for (un, autre) in [("Alice", "Alicia"), ("Zina", "Élise"), ("Bob 2", "Bob 3"), ("Саша", "Маша")] {
            assert!(!meme_nom(un, autre), "{un} et {autre}");
        }
        assert!(choisir_pseudo("Moira").is_ok() && choisir_pseudo("Mehdi").is_ok());
        for imite in ["Bob (verified)", "Zina VERIFIED", "verifié", "Bob ver1fied"] {
            assert!(choisir_pseudo(imite).is_err() && est_reserve(imite), "{imite}");
        }
        for pris in ["Me", "ME", "moi", "Everyone", "everyοne"] {
            assert!(choisir_pseudo(pris).is_err() && est_reserve(pris), "{pris}");
        }
    }
}
