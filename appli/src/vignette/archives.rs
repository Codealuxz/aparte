//! Les fichiers qui sont des zip : vraies archives, documents de bureautique et livres.

use std::io::{BufRead, BufReader, Cursor, Read};

use quick_xml::XmlVersion;
use quick_xml::events::Event;
use symphonia::core::io::MediaSource;
use zip::ZipArchive;

use super::images::en_vignette;
use super::texte::{self, CARACTERES_MAX, LIGNES_MAX};
use super::{Matiere, Vignette, extension, nombre_de};
use crate::photo;

type Archive = ZipArchive<BufReader<Box<dyn MediaSource>>>;

/// Quelques kilo-octets peuvent en donner des milliards une fois ouverts.
const IMAGE_MAX: u64 = 20 * 1024 * 1024;
const XML_MAX: u64 = 32 * 1024 * 1024;
const CASES_PAR_LIGNE: usize = 12;

/// Les miniatures que les logiciels rangent eux-mêmes dans leurs documents.
const MINIATURES: [&str; 9] = [
    "docProps/thumbnail.jpeg",
    "docProps/thumbnail.jpg",
    "docProps/thumbnail.png",
    "Thumbnails/thumbnail.png",
    "preview.jpg",
    "QuickLook/Thumbnail.jpg",
    "QuickLook/Preview.jpg",
    "preview-web.jpg",
    "preview-micro.jpg",
];

fn ouvrir(matiere: &Matiere) -> Option<Archive> {
    ZipArchive::new(matiere.ouvrir()?).ok()
}

pub fn liste(matiere: &Matiere) -> Option<Vignette> {
    let archive = ouvrir(matiere)?;
    // Le Mac double chaque fichier d'un jumeau caché dans `__MACOSX`.
    let noms = || archive.file_names().filter_map(Result::ok).filter(|nom| !nom.ends_with('/') && !nom.starts_with("__MACOSX/"));
    let apercu = noms().take(LIGNES_MAX).collect::<Vec<_>>().join("\n");
    let detail = Some(nombre_de(noms().count(), "file"));
    Some(Vignette { detail, ..texte::en_vignette(&apercu).unwrap_or(Vignette::RIEN) })
}

pub fn document(nom: &str, matiere: &Matiere) -> Option<Vignette> {
    let mut archive = ouvrir(matiere)?;
    let extension = extension(nom);
    let pages = |archive: &Archive, debut: &str| archive.file_names().flatten().filter(|n| numero(n, debut).is_some()).count();
    let detail = match extension.as_str() {
        "pptx" | "pptm" | "ppsx" => Some(nombre_de(pages(&archive, DIAPO), "slide")),
        "xlsx" | "xlsm" => Some(nombre_de(pages(&archive, FEUILLE), "sheet")),
        _ => None,
    };
    let couverture = if extension == "epub" { couverture(&archive) } else { None };
    let image = MINIATURES.iter().map(|m| (*m).to_owned()).chain(couverture).find_map(|chemin| {
        let octets = lire(&mut archive, &chemin, IMAGE_MAX)?;
        en_vignette(photo::decoder(Cursor::new(octets)).ok()?, None)
    });
    let vignette = image.or_else(|| texte::en_vignette(&texte_de(&mut archive, &extension)?));
    Some(Vignette { detail, ..vignette.unwrap_or(Vignette::RIEN) })
}

fn lire(archive: &mut Archive, chemin: &str, limite: u64) -> Option<Vec<u8>> {
    let mut octets = Vec::new();
    archive.by_name(chemin).ok()?.take(limite + 1).read_to_end(&mut octets).ok()?;
    (octets.len() as u64 <= limite).then_some(octets)
}

fn couverture(archive: &Archive) -> Option<String> {
    let image = |nom: &str| matches!(extension(nom).as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif");
    archive.file_names().flatten().find(|nom| image(nom) && nom.to_lowercase().contains("cover")).map(|nom| nom.into_owned())
}

const DIAPO: &str = "ppt/slides/slide";
const FEUILLE: &str = "xl/worksheets/sheet";

/// « ppt/slides/slide12.xml » donne 12.
fn numero(chemin: &str, debut: &str) -> Option<u32> {
    chemin.strip_prefix(debut)?.strip_suffix(".xml")?.parse().ok()
}

fn xml<'a>(archive: &'a mut Archive, chemin: &str) -> Option<impl BufRead + use<'a>> {
    Some(BufReader::new(archive.by_name(chemin).ok()?.take(XML_MAX)))
}

fn texte_de(archive: &mut Archive, extension: &str) -> Option<String> {
    match extension {
        "docx" | "docm" | "dotx" => Some(paragraphes(xml(archive, "word/document.xml")?, "t")),
        "odt" | "ods" | "odp" | "odg" => Some(paragraphes(xml(archive, "content.xml")?, "")),
        "pptx" | "pptm" | "ppsx" => {
            let mut diapos: Vec<u32> = archive.file_names().flatten().filter_map(|n| numero(&n, DIAPO)).collect();
            diapos.sort_unstable();
            let mut texte = String::new();
            for diapo in diapos.into_iter().take(LIGNES_MAX) {
                texte += &xml(archive, &format!("{DIAPO}{diapo}.xml")).map(|source| paragraphes(source, "t")).unwrap_or_default();
                if assez(&texte) {
                    break;
                }
            }
            Some(texte)
        }
        "xlsx" | "xlsm" => {
            let partages = xml(archive, "xl/sharedStrings.xml").map(chaines_partagees).unwrap_or_default();
            let premiere = archive.file_names().flatten().filter_map(|n| numero(&n, FEUILLE)).min()?;
            Some(tableau(xml(archive, &format!("{FEUILLE}{premiere}.xml"))?, &partages))
        }
        _ => None,
    }
}

fn assez(texte: &str) -> bool {
    texte.len() > CARACTERES_MAX * 4 || texte.lines().count() > LIGNES_MAX
}

/// Assez a été lu.
struct Arret;

enum Signe<'a> {
    Ouvre(&'a str),
    Ferme(&'a str),
    Texte(&'a str),
}

/// Parcourt un XML jusqu'à sa fin, une erreur, ou `Arret`. `voir` reçoit aussi de quoi lire les attributs de la balise.
fn parcourir(source: impl BufRead, mut voir: impl FnMut(Signe, &dyn Fn(&str) -> Option<String>) -> Result<(), Arret>) {
    let mut lecteur = quick_xml::Reader::from_reader(source);
    let mut tampon = Vec::new();
    loop {
        tampon.clear();
        // Un document coupé ou mal formé garde ce qui a déjà été lu.
        let Ok(evenement) = lecteur.read_event_into(&mut tampon) else { return };
        let sans = |_: &str| None;
        let suite = match &evenement {
            Event::Start(balise) | Event::Empty(balise) => {
                let attribut = |nom: &str| balise.attributes().flatten().find(|a| a.key.local_name().as_ref() == nom).and_then(|a| Some(a.normalized_value(XmlVersion::Implicit1_0).ok()?.into_owned()));
                let nom = balise.local_name();
                voir(Signe::Ouvre(nom.as_ref()), &attribut).and_then(|()| if matches!(evenement, Event::Empty(_)) { voir(Signe::Ferme(nom.as_ref()), &sans) } else { Ok(()) })
            }
            Event::End(balise) => voir(Signe::Ferme(balise.local_name().as_ref()), &sans),
            Event::Text(texte) => voir(Signe::Texte(&texte.xml10_content()), &sans),
            Event::CData(texte) => voir(Signe::Texte(&texte.xml10_content()), &sans),
            Event::GeneralRef(entite) => {
                let lettre = entite.resolve_char_ref().ok().flatten().map(String::from);
                let texte = lettre.or_else(|| quick_xml::escape::resolve_predefined_entity(entite).map(str::to_owned));
                voir(Signe::Texte(&texte.unwrap_or_default()), &sans)
            }
            Event::Eof => return,
            _ => Ok(()),
        };
        if suite.is_err() {
            return;
        }
    }
}

/// Un paragraphe par ligne. `porteur` est la seule balise dont le texte compte ; vide, ce sont celles des paragraphes.
fn paragraphes(source: impl BufRead, porteur: &str) -> String {
    let (mut texte, mut profondeur) = (String::new(), 0usize);
    let porte = |nom: &str| if porteur.is_empty() { matches!(nom, "p" | "h") } else { nom == porteur };
    parcourir(source, |signe, _| {
        match signe {
            Signe::Ouvre("tab") => texte.push('\t'),
            Signe::Ouvre("br" | "line-break") => texte.push('\n'),
            Signe::Ouvre("s") if porteur.is_empty() => texte.push(' '),
            Signe::Ouvre(nom) if porte(nom) => profondeur += 1,
            Signe::Ferme(nom) => {
                if porte(nom) {
                    profondeur = profondeur.saturating_sub(1);
                }
                if matches!(nom, "p" | "h") {
                    texte.push('\n');
                }
            }
            Signe::Texte(morceau) if profondeur > 0 => texte.push_str(morceau),
            _ => {}
        }
        if assez(&texte) { Err(Arret) } else { Ok(()) }
    });
    texte
}

/// Un tableur range chaque texte une seule fois, à part, et les cases donnent son numéro.
fn chaines_partagees(source: impl BufRead) -> Vec<String> {
    const CHAINES_MAX: usize = 20_000;
    let (mut chaines, mut chaine, mut dans_le_texte) = (Vec::new(), String::new(), false);
    parcourir(source, |signe, _| {
        match signe {
            Signe::Ouvre("t") => dans_le_texte = true,
            Signe::Ferme("t") => dans_le_texte = false,
            Signe::Ferme("si") => chaines.push(std::mem::take(&mut chaine)),
            Signe::Texte(morceau) if dans_le_texte && chaine.len() < CARACTERES_MAX => chaine.push_str(morceau),
            _ => {}
        }
        if chaines.len() >= CHAINES_MAX { Err(Arret) } else { Ok(()) }
    });
    chaines
}

fn tableau(source: impl BufRead, partages: &[String]) -> String {
    let (mut texte, mut case, mut dans_la_valeur, mut partagee, mut cases) = (String::new(), String::new(), false, false, 0);
    parcourir(source, |signe, attribut| {
        match signe {
            Signe::Ouvre("row") => cases = 0,
            Signe::Ouvre("c") => partagee = attribut("t").as_deref() == Some("s"),
            Signe::Ouvre("v" | "t") => dans_la_valeur = true,
            Signe::Ferme("v" | "t") => dans_la_valeur = false,
            Signe::Texte(morceau) if dans_la_valeur && case.len() < CARACTERES_MAX => case.push_str(morceau),
            Signe::Ferme("c") => {
                let valeur = std::mem::take(&mut case);
                let valeur = if partagee { valeur.parse().ok().and_then(|n: usize| partages.get(n)).cloned().unwrap_or_default() } else { valeur };
                if cases < CASES_PAR_LIGNE && !valeur.is_empty() {
                    texte.push_str(if cases > 0 { "   " } else { "" });
                    texte.push_str(&valeur.replace('\n', " "));
                    cases += 1;
                }
            }
            Signe::Ferme("row") if cases > 0 => texte.push('\n'),
            _ => {}
        }
        if assez(&texte) { Err(Arret) } else { Ok(()) }
    });
    texte
}
