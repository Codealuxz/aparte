//! Les images que l'appli sait lire seule, sur tous les systèmes.

use std::sync::Arc;

use image::{DynamicImage, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{ImageHrefResolver, Options, Tree, fontdb};

use super::{COTE_MAX, Corps, Matiere, Vignette};
use crate::photo::{self, comprimer};

const SVG_MAX: u64 = 16 * 1024 * 1024;
/// Un SVG sans police ne montrerait aucun texte, et fouiller celles de l'ordinateur prendrait trop longtemps.
const POLICE: &[u8] = include_bytes!("../../ressources/polices/LuxzMono-Regular.otf");

pub fn photo(matiere: &Matiere) -> Option<Vignette> {
    if matiere.taille()? > photo::TAILLE_MAX_SOURCE {
        return None;
    }
    let image = photo::decoder(matiere.ouvrir()?).ok()?;
    let detail = dimensions(image.width(), image.height());
    en_vignette(reduire_vite(image), Some(detail))
}

pub fn en_vignette(image: DynamicImage, detail: Option<String>) -> Option<Vignette> {
    Some(Vignette { corps: Corps::Image(comprimer(&image, COTE_MAX).ok()?.jpeg), detail })
}

pub fn dimensions(largeur: u32, hauteur: u32) -> String {
    format!("{largeur} × {hauteur}")
}

/// Réduire une photo de téléphone avec soin prendrait plus de temps que de la lire : un premier passage grossier suffit.
fn reduire_vite(image: DynamicImage) -> DynamicImage {
    let grossier = COTE_MAX * 2;
    if image.width().max(image.height()) > grossier * 2 { image.thumbnail(grossier, grossier) } else { image }
}

pub fn svg(matiere: &Matiere) -> Option<Vignette> {
    let texte = matiere.lire(SVG_MAX)?;
    let mut polices = fontdb::Database::new();
    polices.load_font_data(POLICE.to_vec());
    let famille = polices.faces().next()?.families.first()?.0.clone();
    polices.set_serif_family(famille);
    let options = Options {
        // Par défaut, un SVG pourrait faire lire n'importe quel fichier de l'ordinateur.
        image_href_resolver: ImageHrefResolver { resolve_string: Box::new(|_, _| None), ..Default::default() },
        fontdb: Arc::new(polices),
        ..Default::default()
    };
    let arbre = Tree::from_str(std::str::from_utf8(&texte).ok()?, &options).ok()?;
    let taille = arbre.size();
    let echelle = COTE_MAX as f32 / taille.width().max(taille.height());
    let cote = |longueur: f32| (longueur * echelle).round().clamp(1.0, COTE_MAX as f32) as u32;
    let mut dessin = Pixmap::new(cote(taille.width()), cote(taille.height()))?;
    resvg::render(&arbre, Transform::from_scale(echelle, echelle), &mut dessin.as_mut());
    let pixels = dessin.pixels().iter().map(|p| p.demultiply()).flat_map(|p| [p.red(), p.green(), p.blue(), p.alpha()]).collect();
    en_vignette(DynamicImage::ImageRgba8(RgbaImage::from_raw(dessin.width(), dessin.height(), pixels)?), None)
}

/// Le début d'une vidéo est souvent noir : trois instants sont essayés, et le premier qui a du contraste gagne.
#[cfg(not(windows))]
pub fn parlante(duree: f64, mut extraire: impl FnMut(f64) -> Option<DynamicImage>) -> Option<DynamicImage> {
    const ASSEZ: f64 = 18.0;
    let mut meilleure: Option<(f64, DynamicImage)> = None;
    let instants = if duree > 0.0 { &[0.10, 0.33, 0.50, 0.0][..] } else { &[0.0] };
    for part in instants {
        let Some(image) = extraire(duree * part) else { continue };
        let force = contraste(&image);
        if force >= ASSEZ {
            return Some(image);
        }
        if meilleure.as_ref().is_none_or(|(autre, _)| force > *autre) {
            meilleure = Some((force, image));
        }
    }
    meilleure.map(|(_, image)| image)
}

/// L'écart type de la luminosité, de 0 pour un aplat à 127 pour un damier noir et blanc.
#[cfg(not(windows))]
fn contraste(image: &DynamicImage) -> f64 {
    let gris = image.thumbnail(64, 64).into_luma8();
    let nombre = gris.len().max(1) as f64;
    let moyenne = gris.iter().map(|p| f64::from(*p)).sum::<f64>() / nombre;
    (gris.iter().map(|p| (f64::from(*p) - moyenne).powi(2)).sum::<f64>() / nombre).sqrt()
}
