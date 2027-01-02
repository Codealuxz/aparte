//! La première page d'un PDF.

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use image::{DynamicImage, RgbaImage};

use super::{COTE_MAX, Matiere, Vignette, images, nombre_de};

const TAILLE_MAX: u64 = 300 * 1024 * 1024;

pub fn premiere_page(matiere: &Matiere) -> Option<Vignette> {
    // Un PDF protégé par un mot de passe s'arrête ici.
    let pdf = Pdf::new(matiere.lire(TAILLE_MAX)?).ok()?;
    let page = pdf.pages().first()?;
    let (largeur, hauteur) = page.render_dimensions();
    let echelle = COTE_MAX as f32 / largeur.max(hauteur);
    // Une page démesurément étroite n'aurait aucun pixel de large.
    if !echelle.is_finite() || largeur.min(hauteur) * echelle < 1.0 {
        return None;
    }
    let reglages = PixmapSettings { x_scale: echelle, y_scale: echelle, bg_color: WHITE };
    let dessin = render(page, &RenderCache::new(), &InterpreterSettings::default(), &RenderSettings::default(), &reglages);
    let (largeur, hauteur) = (dessin.width().into(), dessin.height().into());
    let image = RgbaImage::from_raw(largeur, hauteur, dessin.data_as_u8_slice().to_vec())?;
    images::en_vignette(DynamicImage::ImageRgba8(image), Some(nombre_de(pdf.pages().len(), "page")))
}
