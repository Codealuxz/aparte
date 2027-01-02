//! Les premières lignes d'un texte ou d'un code source.

use std::borrow::Cow;

use super::{Corps, Matiere, Vignette};
use crate::fichiers::retourne_le_texte;

pub const EXTENSIONS: [&str; 90] = [
    "txt", "text", "md", "markdown", "csv", "tsv", "log", "json", "jsonl", "json5", "ndjson", "xml", "yaml", "yml", "toml", "ini", "cfg", "conf", "properties", "env", "html", "htm",
    "xhtml", "css", "scss", "sass", "less", "js", "mjs", "cjs", "jsx", "ts", "tsx", "vue", "svelte", "astro", "py", "pyw", "rb", "php", "rs", "go", "c", "h", "cc", "cpp", "hpp", "cs",
    "java", "kt", "kts", "swift", "m", "mm", "dart", "lua", "luau", "verse", "r", "jl", "pl", "sh", "bash", "zsh", "fish", "bat", "cmd", "ps1", "sql", "graphql", "proto", "tex", "bib",
    "srt", "vtt", "ass", "ics", "vcf", "eml", "diff", "patch", "gradle", "cmake", "glsl", "hlsl", "wgsl", "plist", "gitignore", "editorconfig", "asm",
];
pub const NOMS: [&str; 6] = ["README", "LICENSE", "CHANGELOG", "Makefile", "Dockerfile", "TODO"];

pub const CARACTERES_MAX: usize = 2000;
pub const LIGNES_MAX: usize = 40;
/// Assez pour 2000 caractères de n'importe quelle langue, même dans un fichier très indenté.
const LECTURE: u64 = 64 * 1024;
const TABULATION: &str = "    ";

/// Les octets 0x80 à 0x9F de Windows-1252. Les cinq qui n'existent pas trahissent un fichier qui n'est pas du texte.
const WINDOWS_1252: [char; 32] = [
    '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
];

pub fn debut(matiere: &Matiere) -> Option<Vignette> {
    let octets = matiere.lire_le_debut(LECTURE)?;
    en_vignette(&lire(&octets)?)
}

pub fn en_vignette(texte: &str) -> Option<Vignette> {
    Some(nettoyer(texte)).filter(|t| !t.is_empty()).map(|t| Vignette { corps: Corps::Texte(t), detail: None })
}

/// `None` si ce n'est pas du texte. La fin peut être coupée au milieu d'un caractère.
fn lire(octets: &[u8]) -> Option<String> {
    let texte = match octets {
        [0xEF, 0xBB, 0xBF, reste @ ..] => Cow::Owned(String::from_utf8_lossy(reste).into_owned()),
        [0xFF, 0xFE, reste @ ..] => Cow::Owned(utf16(reste, u16::from_le_bytes)),
        [0xFE, 0xFF, reste @ ..] => Cow::Owned(utf16(reste, u16::from_be_bytes)),
        _ => match std::str::from_utf8(octets) {
            Ok(texte) => Cow::Borrowed(texte),
            Err(erreur) if erreur.error_len().is_none() && erreur.valid_up_to() > 0 => String::from_utf8_lossy(&octets[..erreur.valid_up_to()]),
            Err(_) => Cow::Owned(windows_1252(octets)?),
        },
    };
    lisible(&texte).then(|| texte.into_owned())
}

fn utf16(octets: &[u8], lire: fn([u8; 2]) -> u16) -> String {
    char::decode_utf16(octets.as_chunks().0.iter().map(|paire| lire(*paire))).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

/// Seulement si c'est plausible : un texte occidental a surtout des lettres sans accent.
fn windows_1252(octets: &[u8]) -> Option<String> {
    let accents = octets.iter().filter(|o| !o.is_ascii()).count();
    if accents * 3 > octets.len() {
        return None;
    }
    let traduire = |octet: &u8| match octet {
        0x80..=0x9F => Some(WINDOWS_1252[usize::from(octet - 0x80)]).filter(|c| *c != '\0'),
        _ => Some(char::from(*octet)),
    };
    octets.iter().map(traduire).collect()
}

/// Un programme renommé en .txt est plein de caractères de contrôle. Un journal coloré en a quelques-uns, et un seul ne prouve rien.
fn lisible(texte: &str) -> bool {
    let etranges = texte.chars().filter(|c| *c == char::REPLACEMENT_CHARACTER || (c.is_control() && !c.is_whitespace())).count();
    !texte.contains('\0') && etranges.saturating_sub(1) * 50 <= texte.chars().count()
}

/// Ce que l'écran peut montrer sans surprise. Nettoyer deux fois ne change rien.
pub fn nettoyer(texte: &str) -> String {
    let mut propre = String::new();
    let mut place = CARACTERES_MAX;
    for ligne in texte.lines().map(nettoyer_ligne).skip_while(String::is_empty).take(LIGNES_MAX) {
        propre.extend(ligne.chars().take(place));
        propre.push('\n');
        place = place.saturating_sub(ligne.chars().count() + 1);
        if place == 0 {
            break;
        }
    }
    propre.truncate(propre.trim_end().len());
    propre
}

fn nettoyer_ligne(ligne: &str) -> String {
    let mut propre = String::new();
    for c in ligne.chars().filter(|c| *c == '\t' || !(c.is_control() || retourne_le_texte(*c) || *c == '\u{FEFF}')).take(CARACTERES_MAX) {
        if c == '\t' { propre.push_str(TABULATION) } else { propre.push(c) }
    }
    propre.truncate(propre.trim_end().len());
    propre
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodages() {
        let phrase = "L'été à l'écluse, ça coûte 12 €.";
        let paires = |ordre: fn(u16) -> [u8; 2]| phrase.encode_utf16().flat_map(ordre).collect::<Vec<u8>>();
        let ancien: Vec<u8> = phrase.chars().map(|c| if c == '€' { 0x80 } else { u32::from(c) as u8 }).collect();
        for octets in [phrase.as_bytes().to_vec(), [b"\xEF\xBB\xBF", phrase.as_bytes()].concat(), [&[0xFF, 0xFE][..], &paires(u16::to_le_bytes)].concat(), [&[0xFE, 0xFF][..], &paires(u16::to_be_bytes)].concat(), ancien] {
            assert_eq!(lire(&octets).as_deref(), Some(phrase));
        }
        let long = "é".repeat(50);
        assert_eq!(lire(&long.as_bytes()[..99]).unwrap(), "é".repeat(49), "coupé au milieu d'une lettre");
    }

    #[test]
    fn un_binaire_n_est_pas_du_texte() {
        let bruit: Vec<u8> = (0..4000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        for octets in [&bruit[..], &[7; 200], b"MZ\x90\0\x03\0\0\0", b"texte\0suite", &[0xE9; 50], &[0xFF, 0xFE, 0, 0, 0, 0]] {
            assert_eq!(lire(octets), None, "{:?}", &octets[..8.min(octets.len())]);
        }
        assert!(lire(b"\x1b[32mok\x1b[0m ligne ordinaire d'un journal, assez longue pour que les couleurs soient rares dans l'ensemble").is_some());
    }

    #[test]
    fn nettoyage() {
        assert_eq!(nettoyer("\u{FEFF}\r\n  \r\nun\r\n\tdeux  \r\n\r\ntrois\n\n\n"), "un\n    deux\n\ntrois");
        assert_eq!(nettoyer("photo\u{202E}gpj.exe\u{7}\u{1b}[0m"), "photogpj.exe[0m");
        assert_eq!(nettoyer(" \n\t\n"), "");
        let long = nettoyer(&"ligne\n".repeat(500));
        assert_eq!(long.lines().count(), LIGNES_MAX);
        for texte in ["🌊".repeat(5000), "\t".repeat(5000) + "x", "a\t".repeat(3000), "ab\n".repeat(900), "mot ".repeat(2000), "\u{7}\n\u{200E}\nsuite".into(), "é\n\n".repeat(700)] {
            let propre = nettoyer(&texte);
            assert!(propre.chars().count() <= CARACTERES_MAX && propre.lines().count() <= LIGNES_MAX);
            assert_eq!(nettoyer(&propre), propre);
        }
    }
}
