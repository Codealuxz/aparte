//! ImageIO et AVFoundation : HEIC, TIFF, RAW, PSD et toutes les vidéos que le Mac sait lire. Rien ne passe par QuickLook,
//! qui garde les miniatures dans un cache.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::null_mut;

use image::{DynamicImage, RgbaImage};
use objc2::AnyThread;
use objc2_av_foundation::{AVAssetImageGenerator, AVAssetReferenceRestrictions, AVURLAsset, AVURLAssetReferenceRestrictionsKey};
use objc2_core_foundation::{CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB};
use objc2_core_media::CMTime;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use objc2_image_io::{
    CGImageSource, kCGImagePropertyOrientation, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth, kCGImageSourceCreateThumbnailFromImageAlways,
    kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceShouldCache, kCGImageSourceThumbnailMaxPixelSize,
};

use super::images::{dimensions, en_vignette, parlante};
use super::{COTE_MAX, Matiere, Vignette, duree};

type Reglages = CFRetained<CFDictionary<CFString, CFType>>;

pub fn image(matiere: &Matiere) -> Option<Vignette> {
    // SAFETY : les dictionnaires ont les types attendus par ImageIO, et chaque objet vit jusqu'à la fin de la fonction.
    unsafe {
        let sans_cache: Reglages = CFDictionary::from_slices(&[kCGImageSourceShouldCache], &[CFBoolean::new(false).as_ref()]);
        let source = match matiere {
            Matiere::Chemin(chemin) => CGImageSource::with_url(&*CFURL::from_file_path(chemin)?, Some(sans_cache.as_opaque()))?,
            Matiere::Memoire(octets) => CGImageSource::with_data(&CFData::from_bytes(octets), Some(sans_cache.as_opaque()))?,
        };
        let cote = CFNumber::new_i32(COTE_MAX as i32);
        let reglages: Reglages = CFDictionary::from_slices(
            &[kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceShouldCache, kCGImageSourceThumbnailMaxPixelSize],
            &[CFBoolean::new(true).as_ref(), CFBoolean::new(true).as_ref(), CFBoolean::new(false).as_ref(), (*cote).as_ref()],
        );
        let miniature = source.thumbnail_at_index(0, Some(reglages.as_opaque()))?;
        en_vignette(redessiner(&miniature)?, taille_d_origine(&source))
    }
}

unsafe fn taille_d_origine(source: &CGImageSource) -> Option<String> {
    // SAFETY : ImageIO promet un dictionnaire dont les clés sont des chaînes.
    let proprietes = unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(source.properties_at_index(0, None)?) };
    let lire = |cle: &CFString| proprietes.get(cle)?.downcast_ref::<CFNumber>()?.as_i64();
    // SAFETY : ces clés sont des constantes du système.
    let (largeur, hauteur, sens) = unsafe { (lire(kCGImagePropertyPixelWidth)?, lire(kCGImagePropertyPixelHeight)?, lire(kCGImagePropertyOrientation)) };
    let (largeur, hauteur) = (u32::try_from(largeur).ok()?, u32::try_from(hauteur).ok()?);
    // À partir de 5, la photo est rangée couchée.
    Some(if sens.unwrap_or(1) >= 5 { dimensions(hauteur, largeur) } else { dimensions(largeur, hauteur) })
}

/// Sur un fond blanc et dans des couleurs ordinaires, quel que soit le format d'origine.
fn redessiner(source: &CGImage) -> Option<DynamicImage> {
    let (largeur, hauteur) = (CGImage::width(Some(source)), CGImage::height(Some(source)));
    if largeur == 0 || hauteur == 0 || largeur.max(hauteur) > COTE_MAX as usize * 2 {
        return None;
    }
    let mut pixels = vec![255u8; largeur * hauteur * 4];
    let cadre = CGRect::new(CGPoint::ZERO, CGSize::new(largeur as f64, hauteur as f64));
    // SAFETY : le tampon a la taille annoncée et survit au contexte, détruit à la fin du bloc.
    unsafe {
        let couleurs = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
        let contexte = CGBitmapContextCreate(pixels.as_mut_ptr().cast::<c_void>(), largeur, hauteur, 8, largeur * 4, Some(&couleurs), CGImageAlphaInfo::PremultipliedLast.0)?;
        CGContext::draw_image(Some(&contexte), cadre, Some(source));
    }
    Some(DynamicImage::ImageRgba8(RgbaImage::from_raw(largeur as u32, hauteur as u32, pixels)?))
}

pub fn video(matiere: &Matiere) -> Option<Vignette> {
    let Matiere::Chemin(chemin) = matiere else { return None };
    // SAFETY : les réglages ont les types attendus par AVFoundation, et tout est utilisé depuis ce seul fil.
    unsafe {
        let film = ouvrir(chemin)?;
        let secondes = film.duration().seconds();
        let generateur = AVAssetImageGenerator::initWithAsset(AVAssetImageGenerator::alloc(), &film);
        // Un téléphone tenu droit filme couché, et note le sens à côté.
        generateur.setAppliesPreferredTrackTransform(true);
        generateur.setMaximumSize(CGSize::new(COTE_MAX.into(), COTE_MAX.into()));
        #[allow(deprecated)]
        let extraire = |instant| redessiner(&*generateur.copyCGImageAtTime_actualTime_error(CMTime::with_seconds(instant, 600), null_mut()).ok()?);
        en_vignette(parlante(if secondes.is_finite() { secondes } else { 0.0 }, extraire)?, duree(secondes))
    }
}

/// Une vidéo peut désigner des morceaux rangés ailleurs, même sur le réseau : ici, seul le fichier lui-même est lu.
unsafe fn ouvrir(chemin: &Path) -> Option<objc2::rc::Retained<AVURLAsset>> {
    let adresse = NSURL::fileURLWithPath(&NSString::from_str(chemin.to_str()?));
    let interdits = NSNumber::new_usize(AVAssetReferenceRestrictions::ForbidAll.0);
    // SAFETY : la clé est une constante du système, et sa valeur est bien un nombre.
    unsafe {
        let reglages = NSDictionary::from_slices(&[AVURLAssetReferenceRestrictionsKey], &[&*interdits as &objc2::runtime::AnyObject]);
        Some(AVURLAsset::URLAssetWithURL_options(&adresse, Some(&reglages)))
    }
}
