//! Le côté du sous-processus : lire la demande, faire l'aperçu, le rendre, partir.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use super::atelier::{CHEMIN, DELAI, LIMITE_MEMOIRE};
use super::isolement::{ECHEC, armer, partir, trop_gourmand};
use super::{Corps, Matiere, Recette, Vignette, archives, classer, images, pdf, son, systeme, texte};

/// Les documents s'emboîtent parfois très profond, et le fil principal de Windows n'a qu'un mégaoctet de pile.
const PILE: usize = 32 * 1024 * 1024;
const PAS: Duration = Duration::from_millis(25);

pub fn servir() -> ! {
    armer();
    let (dire, ecouter) = channel();
    let travail = std::thread::Builder::new().stack_size(PILE).spawn(move || {
        let Some((nom, matiere)) = recevoir() else { partir(ECHEC) };
        let _ = dire.send(());
        let rendu = std::io::stdout().write_all(&preparer(&nom, &matiere).encoder()).and_then(|()| std::io::stdout().flush());
        partir(if rendu.is_ok() { 0 } else { ECHEC })
    });
    // Tant que la demande arrive, rien ne presse : si l'appli se ferme, elle s'interrompt et `recevoir` échoue.
    if travail.is_err() || ecouter.recv().is_err() {
        partir(ECHEC);
    }
    // L'appli compte aussi, mais elle a pu être fermée entre-temps.
    let limite = Instant::now() + DELAI + Duration::from_secs(1);
    while Instant::now() < limite && !trop_gourmand() {
        std::thread::sleep(PAS);
    }
    partir(ECHEC)
}

/// Un octet pour dire ce qui suit le nom, chemin ou contenu, la longueur du nom, le nom, puis tout le reste.
fn recevoir() -> Option<(String, Matiere)> {
    let mut entree = std::io::stdin().lock();
    let mut debut = [0u8; 3];
    entree.read_exact(&mut debut).ok()?;
    let mut nom = vec![0; u16::from_le_bytes([debut[1], debut[2]]).into()];
    entree.read_exact(&mut nom).ok()?;
    let mut suite = Vec::new();
    entree.take(LIMITE_MEMOIRE + 1).read_to_end(&mut suite).ok()?;
    let matiere = if debut[0] == CHEMIN {
        // SAFETY : ces octets viennent de `as_encoded_bytes`, dans le même programme.
        Matiere::Chemin(PathBuf::from(unsafe { std::ffi::OsString::from_encoded_bytes_unchecked(suite) }))
    } else {
        Matiere::Memoire(suite.into())
    };
    Some((String::from_utf8(nom).ok()?, matiere))
}

fn preparer(nom: &str, matiere: &Matiere) -> Vignette {
    match classer(nom).1 {
        Recette::Image => images::photo(matiere).or_else(|| systeme::image(matiere)),
        Recette::Svg => images::svg(matiere),
        Recette::Pdf => pdf::premiere_page(matiere),
        // Certains .mp4 ne contiennent que du son.
        Recette::Video => systeme::video(matiere).or_else(|| son::onde(nom, matiere)),
        Recette::Son => son::onde(nom, matiere),
        Recette::Texte => texte::debut(matiere),
        Recette::Document => document(nom, matiere),
        Recette::Archive => archives::liste(matiere),
        Recette::Systeme => systeme::image(matiere),
        Recette::Aucune => None,
    }
    .unwrap_or(Vignette::RIEN)
}

/// Un document sans miniature ni texte lisible : le système a parfois de quoi le montrer.
fn document(nom: &str, matiere: &Matiere) -> Option<Vignette> {
    let lu = archives::document(nom, matiere);
    if lu.as_ref().is_some_and(|vignette| vignette.corps != Corps::Rien) {
        return lu;
    }
    let detail = lu.and_then(|vignette| vignette.detail);
    Some(Vignette { detail, ..systeme::image(matiere).unwrap_or(Vignette::RIEN) })
}
