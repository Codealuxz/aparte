//! Les « @pseudo » : qui un message prévient, et qui proposer pendant la frappe. Rien de plus ne part sur le réseau :
//! chacun cherche son propre pseudo dans le texte reçu.

use std::ops::Range;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::pseudo::{PSEUDO_MAX, TOUS};

/// Au-delà, ce n'est plus un message mais de quoi figer l'appli.
const MENTIONS_MAX: usize = 50;

#[derive(Debug, PartialEq)]
pub struct Mention {
    pub place: Range<usize>,
    /// Le rang dans la liste des noms, ou rien pour « @everyone ».
    pub rang: Option<usize>,
}

/// Cherche les mentions de ces noms. « @élise » et « @elise » visent la même personne.
pub fn trouver(texte: &str, noms: &[&str]) -> Vec<Mention> {
    let mut connus: Vec<(Option<usize>, String, usize)> = noms.iter().enumerate().map(|(rang, nom)| (Some(rang), plier(nom), nom.chars().count())).collect();
    connus.push((None, plier(TOUS), TOUS.chars().count()));
    // Le plus long d'abord : « @Jean Luc » ne vise pas « Jean ».
    connus.sort_by_key(|(_, _, longueur)| std::cmp::Reverse(*longueur));
    let mut mentions: Vec<Mention> = Vec::new();
    for (debut, _) in texte.match_indices('@').take(MENTIONS_MAX) {
        if !detachee(&texte[..debut]) || mentions.last().is_some_and(|m| debut < m.place.end) {
            continue;
        }
        let suite = &texte[debut + 1..];
        let trouve = connus.iter().find_map(|(rang, nom, longueur)| {
            let fin = suite.char_indices().map(|(place, _)| place).chain([suite.len()]).nth(*longueur)?;
            let seul = !suite[fin..].chars().next().is_some_and(char::is_alphanumeric);
            (seul && plier(&suite[..fin]) == *nom).then_some((*rang, fin))
        });
        if let Some((rang, fin)) = trouve {
            mentions.push(Mention { place: debut..debut + 1 + fin, rang });
        }
    }
    mentions
}

/// Le « @… » en train d'être tapé juste avant le curseur, compté en caractères.
pub fn en_cours(saisie: &str, curseur: usize) -> Option<Range<usize>> {
    let fin = saisie.char_indices().map(|(place, _)| place).chain([saisie.len()]).nth(curseur)?;
    let debut = saisie[..fin].rfind('@')?;
    let fragment = &saisie[debut + 1..fin];
    (detachee(&saisie[..debut]) && !fragment.contains('\n') && fragment.chars().count() <= PSEUDO_MAX).then_some(debut..fin)
}

/// Les noms qui commencent par ce fragment. Rien si le seul possible est déjà écrit en entier.
pub fn proposer<'a>(fragment: &str, noms: &[&'a str]) -> Vec<&'a str> {
    let fragment = plier(fragment);
    let mut proposes: Vec<&str> = Vec::new();
    for nom in noms.iter().copied().chain((!noms.is_empty()).then_some(TOUS)) {
        if plier(nom).starts_with(&fragment) && !proposes.contains(&nom) {
            proposes.push(nom);
        }
    }
    if proposes.len() == 1 && plier(proposes[0]) == fragment { Vec::new() } else { proposes }
}

/// Une adresse e-mail n'est pas une mention.
fn detachee(avant: &str) -> bool {
    !avant.chars().next_back().is_some_and(char::is_alphanumeric)
}

fn plier(texte: &str) -> String {
    texte.nfd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vus(texte: &str, noms: &[&str]) -> Vec<(String, Option<usize>)> {
        trouver(texte, noms).into_iter().map(|m| (texte[m.place].to_owned(), m.rang)).collect()
    }

    #[test]
    fn mentions_reconnues() {
        let noms = ["Élise", "Jean", "Jean Luc", "日本語"];
        for (texte, attendu) in [
            ("@Élise t'es là ?", vec![("@Élise", Some(0))]),
            ("dis @elise, et @JEAN LUC.", vec![("@elise", Some(0)), ("@JEAN LUC", Some(2))]),
            ("@jean lucas", vec![("@jean", Some(1))]),
            ("@everyone (@Jean)", vec![("@everyone", None), ("@Jean", Some(1))]),
            ("@日本語!", vec![("@日本語", Some(3))]),
            ("@@Jean", vec![("@Jean", Some(1))]),
        ] {
            assert_eq!(vus(texte, &noms), attendu.into_iter().map(|(t, r)| (t.to_owned(), r)).collect::<Vec<_>>(), "{texte}");
        }
        assert!(vus(&format!("{}@Jean", "@ ".repeat(MENTIONS_MAX)), &noms).is_empty(), "sans limite");
        for rien in ["", "@", "@ Élise", "moi@elise.fr", "@Élisette", "@inconnu", "@everyones", "Élise"] {
            assert!(vus(rien, &noms).is_empty(), "{rien}");
        }
    }

    #[test]
    fn propositions_pendant_la_frappe() {
        assert_eq!(en_cours("salut @él", 9), Some(6..10));
        assert_eq!(en_cours("salut @él", 7), Some(6..7));
        assert_eq!(en_cours("@a b", 4), Some(0..4));
        for (saisie, curseur) in [("salut", 5), ("a@b", 3), ("@a\nb", 4), ("@", 0), ("@", 9), ("", 0)] {
            assert_eq!(en_cours(saisie, curseur), None, "{saisie:?} {curseur}");
        }
        assert_eq!(en_cours(&format!("@{}", "x".repeat(30)), 31), None);

        let noms = ["Élise", "Elio", "Zina", "Zina"];
        assert_eq!(proposer("", &noms), ["Élise", "Elio", "Zina", "everyone"]);
        assert_eq!(proposer("EL", &noms), ["Élise", "Elio"]);
        assert_eq!(proposer("zin", &noms), ["Zina"]);
        for aucun in ["zina", "élise ", "x"] {
            assert!(proposer(aucun, &noms).is_empty(), "{aucun}");
        }
        assert!(proposer("", &[]).is_empty(), "personne à prévenir");
    }
}
