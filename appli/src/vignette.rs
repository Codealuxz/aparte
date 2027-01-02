//! Les aperçus du coffre-fort : une petite image, quelques lignes ou une onde sonore par fichier.
//! Un fichier piégé ne doit jamais fermer l'appli : c'est une copie d'elle-même, lancée à part, qui le décode.

mod archives;
mod atelier;
mod images;
mod isolement;
mod pdf;
mod servir;
mod son;
#[cfg_attr(target_os = "macos", path = "vignette/mac.rs")]
#[cfg_attr(windows, path = "vignette/windows.rs")]
#[cfg_attr(target_os = "linux", path = "vignette/linux.rs")]
mod systeme;
mod texte;
/// Sur un Mac, seulement pour l'essayer.
#[cfg(all(test, target_os = "macos"))]
#[path = "vignette/linux.rs"]
mod linux;

use serde::{Deserialize, Serialize};

use crate::photo;

pub use atelier::indiquer_executable;
pub(crate) use atelier::{Atelier, LIMITE_MEMOIRE, Matiere, agrandir, fabriquer, pret};

pub const COTE_MAX: u32 = 960;
pub const NIVEAUX: usize = 96;
const DETAIL_MAX: usize = 32;

const ARGUMENT: &str = "--apercu";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Genre {
    Image,
    Video,
    Pdf,
    Son,
    /// Les documents de bureautique aussi.
    Texte,
    Archive,
    Autre,
}

impl Genre {
    /// D'après l'extension, sans tenir compte de la casse.
    pub fn de(nom: &str) -> Self {
        classer(nom).0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Corps {
    /// JPEG, 960 px au plus sur le grand côté.
    Image(Vec<u8>),
    /// Les premières lignes, nettoyées.
    Texte(String),
    /// 96 niveaux. Le plus fort vaut 255, sauf si tout est silencieux.
    Onde(Vec<u8>),
    /// Rien à montrer : l'interface dessinera l'extension.
    Rien,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Vignette {
    pub corps: Corps,
    /// Court et en anglais : « 12 pages », « 1:24 », « 4032 × 3024 », « 18 files ».
    pub detail: Option<String>,
}

/// La façon de faire l'aperçu, plus fine que le genre montré à l'écran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recette {
    Image,
    Svg,
    Pdf,
    Video,
    Son,
    Texte,
    Document,
    Archive,
    /// Que le système sait peut-être montrer, et l'appli non.
    Systeme,
    Aucune,
}

pub(crate) fn extension(nom: &str) -> String {
    nom.rsplit_once('.').map_or(String::new(), |(_, fin)| fin.to_lowercase())
}

pub(crate) fn classer(nom: &str) -> (Genre, Recette) {
    match extension(nom).as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "webp" | "gif" | "heic" | "heif" | "avif" | "tif" | "tiff" | "bmp" | "ico" | "icns" | "psd" | "jp2" | "jxl" | "tga"
        | "exr" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" | "pef" | "srw" | "raw" => (Genre::Image, Recette::Image),
        "svg" => (Genre::Image, Recette::Svg),
        "pdf" => (Genre::Pdf, Recette::Pdf),
        "mp4" | "m4v" | "mov" | "qt" | "mkv" | "webm" | "avi" | "wmv" | "mpg" | "mpeg" | "m2ts" | "mts" | "3gp" | "3g2" | "flv" | "ogv" | "vob" => (Genre::Video, Recette::Video),
        "mp3" | "m4a" | "m4b" | "aac" | "wav" | "wave" | "flac" | "aif" | "aiff" | "aifc" | "ogg" | "oga" | "opus" | "mka" => (Genre::Son, Recette::Son),
        "wma" | "caf" | "amr" | "mid" | "midi" => (Genre::Son, Recette::Aucune),
        "docx" | "docm" | "dotx" | "xlsx" | "xlsm" | "pptx" | "pptm" | "ppsx" | "odt" | "ods" | "odp" | "odg" | "pages" | "numbers" | "key" | "epub" => (Genre::Texte, Recette::Document),
        "doc" | "xls" | "ppt" | "pps" | "rtf" | "pub" | "vsd" | "vsdx" | "one" => (Genre::Texte, Recette::Systeme),
        "zip" | "jar" | "apk" | "ipa" | "xpi" | "cbz" | "war" | "aar" => (Genre::Archive, Recette::Archive),
        "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "dmg" | "iso" | "cab" => (Genre::Archive, Recette::Aucune),
        fin if texte::EXTENSIONS.contains(&fin) || texte::NOMS.iter().any(|n| n.eq_ignore_ascii_case(nom)) => (Genre::Texte, Recette::Texte),
        _ => (Genre::Autre, Recette::Aucune),
    }
}

/// À appeler tout au début de `main` : si le processus a été lancé pour faire un aperçu, il le fait et se termine.
pub fn servir_si_demande() {
    if std::env::args_os().nth(1).is_some_and(|argument| argument == ARGUMENT) {
        servir::servir();
    }
    atelier::retenir_la_commande();
}

impl Vignette {
    pub(crate) const RIEN: Self = Self { corps: Corps::Rien, detail: None };
    /// La plus longue que `decoder` accepte.
    pub(crate) const TAILLE_MAX: usize = 2 + DETAIL_MAX + 4 + photo::TAILLE_MAX;

    pub(crate) fn encoder(&self) -> Vec<u8> {
        let (marque, corps) = match &self.corps {
            Corps::Rien => (0, &[][..]),
            Corps::Image(jpeg) => (1, &jpeg[..]),
            Corps::Texte(texte) => (2, texte.as_bytes()),
            Corps::Onde(niveaux) => (3, &niveaux[..]),
        };
        let detail = self.detail.as_deref().unwrap_or_default().as_bytes();
        debug_assert!(detail.len() <= DETAIL_MAX);
        [&[marque, detail.len() as u8], detail, &(corps.len() as u32).to_le_bytes(), corps].concat()
    }

    /// Ce qui suit la vignette est ignoré : sur la clé, elle est complétée par des zéros.
    pub(crate) fn decoder(octets: &[u8]) -> Option<Self> {
        let (&[marque, longueur], reste) = octets.split_first_chunk()?;
        let (detail, reste) = reste.split_at_checked(longueur.into())?;
        let (longueur, reste) = reste.split_first_chunk()?;
        let corps = reste.get(..u32::from_le_bytes(*longueur) as usize)?;
        let detail = std::str::from_utf8(detail).ok().filter(|d| d.len() <= DETAIL_MAX && !d.chars().any(char::is_control))?;
        let corps = match marque {
            0 if corps.is_empty() => Corps::Rien,
            1 if corps.len() <= photo::TAILLE_MAX => Corps::Image(corps.to_vec()),
            2 => Corps::Texte(Some(texte::nettoyer(std::str::from_utf8(corps).ok()?)).filter(|t| !t.is_empty())?),
            3 if corps.len() == NIVEAUX => Corps::Onde(corps.to_vec()),
            _ => return None,
        };
        Some(Self { corps, detail: Some(detail.to_owned()).filter(|d| !d.is_empty()) })
    }

    /// Ce qui revient du sous-processus vient d'un fichier inconnu : l'image est relue avec les limites de la discussion.
    fn relire(octets: &[u8]) -> Option<Self> {
        Self::decoder(octets).filter(|vignette| match &vignette.corps {
            Corps::Image(jpeg) => photo::relire(jpeg).is_some_and(|image| image.width().max(image.height()) <= COTE_MAX as usize),
            _ => true,
        })
    }

    /// Un refus voyage dans le détail. Trop long, il n'est pas dit.
    fn grande(image: Result<Vec<u8>, String>) -> Self {
        match image {
            Ok(jpeg) => Self { corps: Corps::Image(jpeg), detail: None },
            Err(raison) => Self { corps: Corps::Rien, detail: Some(raison).filter(|raison| raison.len() <= DETAIL_MAX) },
        }
    }
}

/// « 1:24 », « 1:02:09 ».
fn duree(secondes: f64) -> Option<String> {
    const LIMITE: f64 = 1000.0 * 3600.0;
    if !(0.0..LIMITE).contains(&secondes) {
        return None;
    }
    let total = secondes.round().max(1.0) as u64;
    let (heures, minutes, secondes) = (total / 3600, total / 60 % 60, total % 60);
    Some(if heures > 0 { format!("{heures}:{minutes:02}:{secondes:02}") } else { format!("{minutes}:{secondes:02}") })
}

fn nombre_de(combien: usize, quoi: &str) -> String {
    format!("{combien} {quoi}{}", if combien == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genres_d_apres_le_nom() {
        for (nom, genre) in [
            ("photo.JPG", Genre::Image),
            ("logo.svg", Genre::Image),
            ("IMG_1.HeiC", Genre::Image),
            ("film.Mov", Genre::Video),
            ("contrat.pdf", Genre::Pdf),
            ("voix.m4a", Genre::Son),
            ("main.rs", Genre::Texte),
            ("README", Genre::Texte),
            ("rapport.docx", Genre::Texte),
            ("sauvegarde.tar.gz", Genre::Archive),
            ("a.zip", Genre::Archive),
            ("jeu.exe", Genre::Autre),
            ("jpg", Genre::Autre),
            ("", Genre::Autre),
            ("point.", Genre::Autre),
        ] {
            assert_eq!(Genre::de(nom), genre, "{nom}");
        }
    }

    #[test]
    fn aller_retour_et_octets_trafiques() {
        let detail = |d: &str| Some(d.to_owned());
        let vignettes = [
            Vignette::RIEN,
            Vignette { corps: Corps::Rien, detail: detail("1:24") },
            Vignette { corps: Corps::Image(vec![7; 5000]), detail: detail("4032 × 3024") },
            Vignette { corps: Corps::Texte("été\nà l'écluse".into()), detail: None },
            Vignette { corps: Corps::Onde(vec![9; NIVEAUX]), detail: detail("1:02:09") },
        ];
        for vignette in vignettes {
            let octets = vignette.encoder();
            assert_eq!(Vignette::decoder(&octets), Some(vignette.clone()));
            assert_eq!(Vignette::decoder(&[&octets[..], &[0; 99]].concat()), Some(vignette));
            for fin in 0..octets.len() {
                assert_eq!(Vignette::decoder(&octets[..fin]), None);
            }
        }
        assert_eq!(Vignette::decoder(&[4, 0, 0, 0, 0, 0]), None, "marque inconnue");
        assert_eq!(Vignette::decoder(&[0, 1, b'\n', 0, 0, 0, 0]), None, "détail sur deux lignes");
        assert_eq!(Vignette::decoder(&[3, 0, 2, 0, 0, 0, 1, 1]), None, "onde trop courte");
        assert_eq!(Vignette::decoder(&[2, 0, 0xFF, 0xFF, 0xFF, 0xFF]), None, "longueur mensongère");
        assert_eq!(Vignette::relire(&Vignette { corps: Corps::Image(vec![7; 5000]), detail: None }.encoder()), None, "ce n'est pas un JPEG");
    }

    #[test]
    fn durees_et_pluriels() {
        for (secondes, attendu) in [(0.2, "0:01"), (84.4, "1:24"), (3729.0, "1:02:09"), (36_000.0, "10:00:00")] {
            assert_eq!(duree(secondes).as_deref(), Some(attendu));
        }
        assert!([f64::NAN, f64::INFINITY, -1.0, 1e12].into_iter().all(|s| duree(s).is_none()));
        assert_eq!((nombre_de(1, "page"), nombre_de(12, "page")), ("1 page".into(), "12 pages".into()));
    }
}
