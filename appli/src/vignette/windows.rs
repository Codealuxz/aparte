//! Ce que l'Explorateur sait montrer : vidéos, HEIC, RAW, documents Office. L'aperçu est demandé sans passer dans le
//! cache de miniatures, et Media Foundation n'est jamais nommé ici : les éditions N de Windows ne l'ont pas, et l'appli
//! entière refuserait de démarrer.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use image::{DynamicImage, RgbaImage};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, GetDIBits, GetObjectW, HBITMAP};
use windows::Win32::Storage::EnhancedStorage::PKEY_Media_Duration;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Shell::{IShellItem2, IThumbnailCache, LocalThumbnailCache, SHCreateItemFromParsingName, WTS_EXTRACTDONOTCACHE, WTSAT_ARGB};
use windows::core::PCWSTR;

use super::images::en_vignette;
use super::{COTE_MAX, Matiere, Vignette, duree};

/// Media Foundation compte par tranches de 100 nanosecondes.
const PAR_SECONDE: f64 = 10_000_000.0;

pub fn image(matiere: &Matiere) -> Option<Vignette> {
    en_vignette(miniature(&element(matiere)?)?, None)
}

pub fn video(matiere: &Matiere) -> Option<Vignette> {
    let element = element(matiere)?;
    // SAFETY : l'élément est valide, et la clé est une constante.
    let longueur = unsafe { element.GetUInt64(&PKEY_Media_Duration) };
    en_vignette(miniature(&element)?, longueur.ok().and_then(|l| duree(l as f64 / PAR_SECONDE)))
}

fn element(matiere: &Matiere) -> Option<IShellItem2> {
    let Matiere::Chemin(chemin) = matiere else { return None };
    let chemin = chemin_ordinaire(chemin);
    // SAFETY : le chemin se termine par un zéro et vit pendant tout l'appel. COM reste ouvert jusqu'à la fin du processus.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        SHCreateItemFromParsingName(PCWSTR(chemin.as_ptr()), None).ok()
    }
}

/// L'Explorateur ne comprend pas la forme « \\?\C:\… » que Rust donne aux chemins vérifiés.
fn chemin_ordinaire(chemin: &Path) -> Vec<u16> {
    let long: Vec<u16> = r"\\?\".encode_utf16().collect();
    let lettres: Vec<u16> = chemin.as_os_str().encode_wide().collect();
    let sur_un_disque = lettres.get(long.len() + 1) == Some(&u16::from(b':'));
    lettres.strip_prefix(&long[..]).filter(|_| sur_un_disque).unwrap_or(&lettres).iter().copied().chain([0]).collect()
}

fn miniature(element: &IShellItem2) -> Option<DynamicImage> {
    let mut partagee = None;
    // SAFETY : les objets COM restent vivants pendant tout le bloc, et le bitmap appartient à `partagee`.
    unsafe {
        let cache: IThumbnailCache = CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER).ok()?;
        cache.GetThumbnail(element, COTE_MAX, WTS_EXTRACTDONOTCACHE, Some(&mut partagee), None, None).ok()?;
        let partagee = partagee?;
        lire_les_pixels(partagee.GetSharedBitmap().ok()?, partagee.GetFormat() == Ok(WTSAT_ARGB))
    }
}

unsafe fn lire_les_pixels(dessin: HBITMAP, transparent: bool) -> Option<DynamicImage> {
    let mut infos = BITMAP::default();
    // SAFETY : la taille donnée est celle de la structure.
    if unsafe { GetObjectW(dessin.into(), size_of::<BITMAP>() as i32, Some((&raw mut infos).cast::<c_void>())) } == 0 {
        return None;
    }
    let (largeur, hauteur) = (u32::try_from(infos.bmWidth).ok()?, infos.bmHeight.unsigned_abs());
    if largeur == 0 || hauteur == 0 || largeur.max(hauteur) > COTE_MAX * 4 {
        return None;
    }
    let mut pixels = vec![0u8; largeur as usize * hauteur as usize * 4];
    let mut format = BITMAPINFO {
        // Une hauteur négative demande la première ligne en haut.
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: infos.bmWidth,
            biHeight: -(hauteur as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY : le tampon a la place de `hauteur` lignes de `largeur` pixels de quatre octets.
    let lignes = unsafe {
        let contexte = CreateCompatibleDC(None);
        let lignes = GetDIBits(contexte, dessin, 0, hauteur, Some(pixels.as_mut_ptr().cast::<c_void>()), &mut format, DIB_RGB_COLORS);
        let _ = DeleteDC(contexte);
        lignes
    };
    if lignes != hauteur as i32 {
        return None;
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        *pixel = en_rvba(*pixel, transparent);
    }
    Some(DynamicImage::ImageRgba8(RgbaImage::from_raw(largeur, hauteur, pixels)?))
}

/// Windows range bleu, vert, rouge. Les couleurs sont déjà multipliées par la transparence : il ne manque que le fond blanc.
fn en_rvba([b, v, r, a]: [u8; 4], transparent: bool) -> [u8; 4] {
    let fond = if transparent { 255 - a } else { 0 };
    [r.saturating_add(fond), v.saturating_add(fond), b.saturating_add(fond), 255]
}
