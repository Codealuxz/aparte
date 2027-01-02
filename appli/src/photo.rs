//! Les images. Avant l'envoi, elles sont recomposées : position GPS, appareil et date disparaissent.
//! À l'arrivée, elles sont relues avec des limites strictes. Rien n'est jamais écrit sur le disque.

use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Seek};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::ColorImage;
use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbImage, RgbaImage};

pub const COTE_MAX: u32 = 1600;
pub const TAILLE_MAX: usize = 700 * 1024;
pub const EXTENSIONS: [&str; 5] = ["jpg", "jpeg", "png", "webp", "gif"];

pub const TAILLE_MAX_SOURCE: u64 = 60 * 1024 * 1024;
const COTE_MAX_SOURCE: u32 = 16_384;
const MEMOIRE_MAX_SOURCE: u64 = 512 * 1024 * 1024;
const QUALITES: [u8; 3] = [84, 68, 48];

pub enum Source {
    Fichier(PathBuf),
    Pixels(Arc<ColorImage>),
}

/// Une image prête à partir, et ses pixels pour l'afficher.
#[derive(Debug)]
pub struct Photo {
    pub jpeg: Vec<u8>,
    pub pixels: ColorImage,
}

pub fn est_une_image(chemin: &Path) -> bool {
    chemin.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

pub fn preparer(source: Source) -> Result<Photo, String> {
    let image = match source {
        Source::Fichier(chemin) => lire(&chemin)?,
        Source::Pixels(pixels) => {
            let [largeur, hauteur] = pixels.resolution().map(|cote| cote as u32);
            let octets = pixels.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
            DynamicImage::ImageRgba8(RgbaImage::from_raw(largeur, hauteur, octets).ok_or("The copied image can't be read.")?)
        }
    };
    comprimer(&image, COTE_MAX)
}

/// Un JPEG que `relire` accepte, au plus de cette taille.
pub(crate) fn comprimer(image: &DynamicImage, mut cote: u32) -> Result<Photo, String> {
    if image.width() == 0 || image.height() == 0 {
        return Err("This image is empty.".into());
    }
    while cote >= 400 {
        let reduite = aplatir(if image.width().max(image.height()) > cote { image.resize(cote, cote, FilterType::CatmullRom) } else { image.clone() });
        for qualite in QUALITES {
            let mut jpeg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg, qualite).encode_image(&reduite).map_err(|_| "Can't prepare this image.")?;
            if jpeg.len() <= TAILLE_MAX {
                return Ok(Photo { jpeg, pixels: en_pixels(&reduite) });
            }
        }
        cote = cote * 2 / 3;
    }
    Err("This image is too heavy.".into())
}

const ILLISIBLE: &str = "Can't read this image. aparte takes JPEG, PNG, WebP and GIF files.";

fn lire(chemin: &Path) -> Result<DynamicImage, String> {
    let fichier = File::open(chemin).map_err(|_| "Can't open this file.")?;
    let infos = fichier.metadata().map_err(|_| "Can't open this file.")?;
    if !infos.is_file() {
        return Err(ILLISIBLE.into());
    }
    if infos.len() > TAILLE_MAX_SOURCE {
        return Err("This file is over 60 MB.".into());
    }
    decoder(BufReader::new(fichier))
}

/// Une image du coffre-fort, à la taille de l'écran. Elle reste en mémoire.
pub fn apercu(octets: &[u8]) -> Result<ColorImage, String> {
    let image = decoder(Cursor::new(octets))?;
    Ok(en_pixels(&aplatir(if image.width().max(image.height()) > COTE_MAX { image.resize(COTE_MAX, COTE_MAX, FilterType::CatmullRom) } else { image })))
}

pub(crate) fn decoder(source: impl BufRead + Seek) -> Result<DynamicImage, String> {
    let lecteur = ImageReader::new(source).with_guessed_format().map_err(|_| ILLISIBLE)?;
    // Le format vient du contenu : un fichier renommé ne choisit pas son décodeur.
    if !matches!(lecteur.format(), Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif)) {
        return Err(ILLISIBLE.into());
    }
    let mut decodeur = lecteur.into_decoder().map_err(|_| ILLISIBLE)?;
    let (largeur, hauteur) = decodeur.dimensions();
    if largeur.max(hauteur) > COTE_MAX_SOURCE || decodeur.total_bytes() > MEMOIRE_MAX_SOURCE {
        return Err("This image is too large.".into());
    }
    // Un téléphone range souvent la photo couchée et note le sens à côté : sans ça, elle partirait de travers.
    let sens = decodeur.orientation().map_err(|_| ILLISIBLE)?;
    let mut image = DynamicImage::from_decoder(decodeur).map_err(|_| ILLISIBLE)?;
    image.apply_orientation(sens);
    Ok(image)
}

/// Le JPEG n'a pas de transparence : elle devient blanche.
fn aplatir(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let source = image.into_rgba8();
    RgbImage::from_fn(source.width(), source.height(), |x, y| {
        let [r, v, b, a] = source.get_pixel(x, y).0.map(u32::from);
        image::Rgb([r, v, b].map(|c| ((c * a + 255 * (255 - a)) / 255) as u8))
    })
}

fn en_pixels(image: &RgbImage) -> ColorImage {
    ColorImage::from_rgb([image.width() as usize, image.height() as usize], image.as_raw())
}

/// Relit une image reçue. Elle vient d'un autre membre : seul ce que `preparer` fabrique est accepté.
pub fn relire(jpeg: &[u8]) -> Option<ColorImage> {
    if jpeg.len() > TAILLE_MAX || !structure_attendue(jpeg) {
        return None;
    }
    let decodeur = JpegDecoder::new(Cursor::new(jpeg)).ok()?;
    let (largeur, hauteur) = decodeur.dimensions();
    if largeur == 0 || hauteur == 0 || largeur.max(hauteur) > COTE_MAX {
        return None;
    }
    Some(en_pixels(&DynamicImage::from_decoder(decodeur).ok()?.into_rgb8()))
}

/// Un JPEG simple, d'une seule passe et sans rien d'autre. Un progressif peut répéter des milliers de passes sur quelques
/// octets et bloquer l'appli, et les formats rares passent par des chemins peu éprouvés du décodeur.
fn structure_attendue(jpeg: &[u8]) -> bool {
    let Some(mut reste) = jpeg.strip_prefix(&[0xFF, 0xD8]) else { return false };
    let mut cadres = 0;
    loop {
        let [0xFF, marque, haut, bas, ..] = *reste else { return false };
        let longueur = usize::from(u16::from_be_bytes([haut, bas]));
        let Some(suite) = reste.get(2 + longueur..).filter(|_| longueur >= 2) else { return false };
        match marque {
            0xC0 => cadres += 1,
            0xC4 | 0xDB | 0xE0 => {}
            0xDA => {
                // Dans les données, un octet FF est toujours suivi de 00 : toute autre marque ouvrirait une nouvelle passe.
                let donnees = suite.strip_suffix(&[0xFF, 0xD9]);
                return cadres == 1 && donnees.is_some_and(|d| d.last() != Some(&0xFF) && d.windows(2).all(|paire| paire[0] != 0xFF || paire[1] == 0));
            }
            _ => return false,
        }
        reste = suite;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo_de(image: DynamicImage, format: ImageFormat) -> Result<Photo, String> {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("image.bin");
        image.save_with_format(&chemin, format).unwrap();
        preparer(Source::Fichier(chemin))
    }

    fn bruit(largeur: u32, hauteur: u32) -> RgbImage {
        let mut graine = 1u32;
        RgbImage::from_fn(largeur, hauteur, |_, _| {
            image::Rgb([0; 3].map(|_: u8| {
                graine = graine.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (graine >> 24) as u8
            }))
        })
    }

    #[test]
    fn chaque_format_passe_et_se_relit() {
        let image = DynamicImage::ImageRgb8(RgbImage::from_pixel(90, 40, image::Rgb([200, 30, 30])));
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP, ImageFormat::Gif] {
            let photo = photo_de(image.clone(), format).unwrap_or_else(|e| panic!("{format:?} : {e}"));
            assert_eq!(photo.pixels.resolution(), [90, 40]);
            assert_eq!(relire(&photo.jpeg).unwrap().resolution(), [90, 40]);
        }
    }

    #[test]
    fn la_position_gps_disparait_et_le_sens_est_corrige() {
        let mut jpeg = Vec::new();
        JpegEncoder::new(&mut jpeg).encode_image(&RgbImage::new(80, 20)).unwrap();
        // Bloc EXIF minimal : sens « tourner à droite » (6), suivi d'un texte qui joue le rôle de la position.
        let mut exif = b"Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0".to_vec();
        exif.extend_from_slice(b"GPS 48.8566 2.3522");
        let mut avec_position = vec![0xFF, 0xD8, 0xFF, 0xE1];
        avec_position.extend_from_slice(&(exif.len() as u16 + 2).to_be_bytes());
        avec_position.extend_from_slice(&exif);
        avec_position.extend_from_slice(&jpeg[2..]);
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("vacances.jpg");
        std::fs::write(&chemin, &avec_position).unwrap();

        let photo = preparer(Source::Fichier(chemin)).unwrap();
        assert_eq!(photo.pixels.resolution(), [20, 80], "la photo devait être redressée");
        for trace in [&b"Exif"[..], b"GPS", b"48.8566"] {
            assert!(!photo.jpeg.windows(trace.len()).any(|f| f == trace), "il reste une trace de la photo d'origine");
        }
    }

    #[test]
    fn grande_image_reduite_et_transparence_blanche() {
        let photo = photo_de(DynamicImage::ImageRgb8(bruit(2600, 1300)), ImageFormat::Png).unwrap();
        assert!(photo.jpeg.len() <= TAILLE_MAX && photo.pixels.width() <= COTE_MAX as usize);
        assert!(relire(&photo.jpeg).is_some());
        let photo = photo_de(DynamicImage::ImageRgba8(RgbaImage::new(30, 30)), ImageFormat::Png).unwrap();
        assert!(photo.pixels.pixels().iter().all(|p| p.r() > 250));
        assert_eq!(preparer(Source::Pixels(Arc::new(ColorImage::from_rgb([1, 3], &[9; 9])))).unwrap().pixels.resolution(), [1, 3]);
        assert!(preparer(Source::Pixels(Arc::new(ColorImage::default()))).is_err());
    }

    #[test]
    fn images_recues_piegees() {
        let encoder = |largeur, hauteur| {
            let mut jpeg = Vec::new();
            JpegEncoder::new(&mut jpeg).encode_image(&RgbImage::new(largeur, hauteur)).unwrap();
            jpeg
        };
        let sain = encoder(64, 64);
        assert!(relire(&sain).is_some());
        assert!(relire(&encoder(COTE_MAX + 1, 8)).is_none(), "trop large");
        assert!(relire(&[]).is_none() && relire(b"bonjour").is_none());
        let place = |marque: u8| sain.windows(2).position(|p| p == [0xFF, marque]).unwrap();
        let mut progressif = sain.clone();
        progressif[place(0xC0) + 1] = 0xC2;
        assert!(relire(&progressif).is_none(), "progressif");
        let mut passes = sain[..sain.len() - 2].to_vec();
        passes.extend_from_slice(&sain[place(0xDA)..]);
        assert!(relire(&passes).is_none(), "plusieurs passes");
        // Une marque rare, avec un faux cadre ordinaire glissé dans un commentaire pour tromper un simple comptage.
        for rare in [0xC1, 0xC3, 0xC5, 0xC9, 0xCF] {
            let mut deguise = sain[..2].to_vec();
            deguise.extend_from_slice(&[0xFF, 0xFE, 0, 4, 0xFF, 0xC0]);
            deguise.extend_from_slice(&sain[2..]);
            let cadre = place(0xC0) + 6;
            deguise[cadre + 1] = rare;
            assert!(relire(&deguise).is_none(), "cadre {rare:X}");
        }
        // Des octets abîmés n'importe où ne doivent jamais faire tomber l'appli.
        for i in 0..sain.len() {
            let mut abime = sain.clone();
            abime[i] ^= 0x5A;
            let _ = relire(&abime);
            let _ = relire(&sain[..i]);
        }
    }
}
