//! Les aperçus du coffre-fort, du vrai fichier jusqu'à l'aperçu chiffré. Les fichiers d'essai sont fabriqués ici.
//! Avec APARTE_APERCUS=<dossier>, enregistre aussi les images obtenues.

mod commun;

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aparte::coffre::Coffre;
use aparte::fichiers::{Erreur, Reserve, Suivi};
use aparte::photo;
use aparte::vignette::{COTE_MAX, Corps, Genre, NIVEAUX, Vignette, indiquer_executable};
use commun::{CODE, contenu};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use zip::write::SimpleFileOptions;

const RIEN: Vignette = Vignette { corps: Corps::Rien, detail: None };

struct Banc {
    cle: tempfile::TempDir,
    ordinateur: tempfile::TempDir,
    reserve: Reserve,
}

impl Banc {
    fn nouveau() -> Self {
        indiquer_executable(env!("CARGO_BIN_EXE_aparte"));
        let (cle, ordinateur) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let coffre = Coffre::creer(&cle.path().join("coffre.aparte"), CODE, contenu("Élise")).unwrap();
        Self { reserve: Reserve::ouvrir(&coffre), cle, ordinateur }
    }

    fn ecrire(&self, nom: &str, octets: &[u8]) -> PathBuf {
        let chemin = self.ordinateur.path().join(nom);
        std::fs::write(&chemin, octets).unwrap();
        chemin
    }

    fn deposer(&self, chemin: &Path) -> ([u8; 16], Vignette) {
        let debut = Instant::now();
        let id = self.reserve.deposer(chemin, &Suivi::default()).unwrap().id;
        let vignette = self.reserve.vignette(&id).expect("aucun aperçu rangé");
        let nom = chemin.file_name().unwrap().to_string_lossy();
        eprintln!("{:>6} ms  {nom}", debut.elapsed().as_millis());
        if let (Ok(dossier), Corps::Image(jpeg)) = (std::env::var("APARTE_APERCUS"), &vignette.corps) {
            std::fs::write(Path::new(&dossier).join(format!("{nom}.apercu.jpg")), jpeg).unwrap();
        }
        (id, vignette)
    }

    /// Dépose, puis vérifie que le rattrapage depuis la mémoire donne le même aperçu.
    fn montrer(&self, nom: &str, octets: &[u8]) -> Vignette {
        let (id, vignette) = self.deposer(&self.ecrire(nom, octets));
        assert_eq!(self.reserve.rattraper_vignette(&id, &Suivi::default()).unwrap(), vignette, "{nom}");
        assert_eq!(self.reserve.vignette(&id).unwrap(), vignette, "{nom}");
        vignette
    }

    fn range(&self, id: &[u8; 16]) -> PathBuf {
        let nom: String = id.iter().map(|o| format!("{o:02x}")).collect();
        self.cle.path().join("coffre-fort").join(nom + ".vignette")
    }

    fn vignettes(&self) -> usize {
        std::fs::read_dir(self.cle.path().join("coffre-fort")).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|e| e == "vignette")).count()
    }
}

/// Les pixels d'un aperçu, après avoir vérifié qu'il respecte les limites.
fn pixels(vignette: &Vignette) -> RgbImage {
    let Corps::Image(jpeg) = &vignette.corps else { panic!("pas une image : {:?}", vignette.detail) };
    assert!(photo::relire(jpeg).is_some());
    let image = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg).unwrap().into_rgb8();
    assert!(image.width().max(image.height()) <= COTE_MAX);
    image
}

fn texte(vignette: &Vignette) -> &str {
    let Corps::Texte(texte) = &vignette.corps else { panic!("pas du texte : {vignette:?}") };
    texte
}

fn onde(vignette: &Vignette) -> &[u8] {
    let Corps::Onde(niveaux) = &vignette.corps else { panic!("pas une onde : {vignette:?}") };
    assert_eq!(niveaux.len(), NIVEAUX);
    niveaux
}

fn proche(pixel: &Rgb<u8>, attendu: [u8; 3]) -> bool {
    pixel.0.iter().zip(attendu).all(|(a, b)| a.abs_diff(b) < 40)
}

/// Envoyer ou voir en grand une image passe aussi par le sous-processus : elle vient souvent d'un inconnu.
#[test]
fn une_image_en_grand_est_recomposee_a_part() {
    let banc = Banc::nouveau();
    let image = reperee(2400, 1200);
    for (nom, format) in [("photo d'été.jpg", ImageFormat::Jpeg), ("photo.png", ImageFormat::Png), ("photo.webp", ImageFormat::WebP), ("photo.gif", ImageFormat::Gif)] {
        let octets = encoder(&image, format);
        let chemin = banc.ecrire(nom, &octets);
        let photo = photo::preparer(photo::Source::Fichier(chemin)).unwrap_or_else(|e| panic!("{nom} : {e}"));
        assert_eq!(photo.pixels.resolution(), [1600, 800], "{nom}");
        assert!(proche(&Rgb([photo.pixels[(20, 20)].r(), photo.pixels[(20, 20)].g(), photo.pixels[(20, 20)].b()]), ROUGE), "{nom}");
        assert!(photo::relire(&photo.jpeg).is_some());
        assert_eq!(photo::apercu(&octets, &|| false).unwrap().resolution(), [1600, 800], "{nom}");
    }
    let octets = encoder(&image, ImageFormat::Png);
    assert!(photo::apercu(&octets, &|| true).is_err(), "annuler n'arrête rien");
    // Un PNG qui annonce 20 000 pixels de large : la raison traverse, un message inventé non.
    let mut geante = octets.clone();
    geante[16..20].copy_from_slice(&20_000u32.to_be_bytes());
    let crc = crc32(&geante[12..29]);
    geante[29..33].copy_from_slice(&crc.to_be_bytes());
    assert_eq!(photo::apercu(&geante, &|| false).unwrap_err(), "This image is too large.");
    for mauvais in [&octets[..500], b"bonjour", b""] {
        assert!(photo::apercu(mauvais, &|| false).unwrap_err().starts_with("Can't read this image"));
    }
}

fn crc32(octets: &[u8]) -> u32 {
    !octets.iter().fold(!0u32, |crc, octet| (0..8).fold(crc ^ u32::from(*octet), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }))
}

const ROUGE: [u8; 3] = [220, 30, 30];
const BLEU: [u8; 3] = [30, 60, 200];

/// Bleue, avec un coin rouge en haut à gauche qui trahit le sens.
fn reperee(largeur: u32, hauteur: u32) -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_fn(largeur, hauteur, |x, y| Rgb(if x < largeur / 4 && y < hauteur / 4 { ROUGE } else { BLEU })))
}

fn encoder(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut octets = Cursor::new(Vec::new());
    image.write_to(&mut octets, format).unwrap();
    octets.into_inner()
}

/// Un JPEG dont l'EXIF dit « à tourner d'un quart de tour à droite », comme ceux d'un téléphone tenu droit.
fn couchee(largeur: u32, hauteur: u32) -> Vec<u8> {
    let jpeg = encoder(&reperee(largeur, hauteur), ImageFormat::Jpeg);
    let exif = [&b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0"[..]].concat();
    [&jpeg[..2], &[0xFF, 0xE1], &(exif.len() as u16 + 2).to_be_bytes(), &exif, &jpeg[2..]].concat()
}

fn pdf(pages: usize, chiffre: bool) -> Vec<u8> {
    let mut objets = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_owned()];
    let enfants: String = (0..pages).map(|i| format!("{} 0 R ", i + 5)).collect();
    objets.push(format!("<< /Type /Pages /Kids [{enfants}] /Count {pages} >>"));
    let dessin = "0.86 0.12 0.12 rg 72 640 200 100 re f BT /F1 36 Tf 0 0 0 rg 72 500 Td (Contrat de location) Tj ET";
    objets.push(format!("<< /Length {} >>\nstream\n{dessin}\nendstream", dessin.len()));
    objets.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    for _ in 0..pages {
        objets.push("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 3 0 R /Resources << /Font << /F1 4 0 R >> >> >>".into());
    }
    let (mut sortie, mut places) = (b"%PDF-1.4\n".to_vec(), Vec::new());
    for (i, objet) in objets.iter().enumerate() {
        places.push(sortie.len());
        write!(sortie, "{} 0 obj\n{objet}\nendobj\n", i + 1).unwrap();
    }
    let table = sortie.len();
    write!(sortie, "xref\n0 {}\n0000000000 65535 f \n", objets.len() + 1).unwrap();
    for place in places {
        write!(sortie, "{place:010} 00000 n \n").unwrap();
    }
    // Aucun mot de passe vide ne donne cette empreinte : il en faut un vrai.
    let verrou = if chiffre { format!("/ID [<{0}> <{0}>] /Encrypt << /Filter /Standard /V 1 /R 2 /P -4 /O <{1}> /U <{1}> >>", "ab".repeat(16), "cd".repeat(32)) } else { String::new() };
    write!(sortie, "trailer\n<< /Size {} /Root 1 0 R {verrou} >>\nstartxref\n{table}\n%%EOF\n", objets.len() + 1).unwrap();
    sortie
}

/// Un son grave : fort dans sa première moitié, faible dans la seconde.
fn wav(secondes: u32, rythme: u32) -> Vec<u8> {
    let nombre = secondes * rythme;
    let echantillons = (0..nombre).flat_map(|i| {
        let force = if i < nombre / 2 { 24_000.0 } else { 6_000.0 };
        ((f64::from(i) * 220.0 * std::f64::consts::TAU / f64::from(rythme)).sin() * force) as i16
    }.to_le_bytes());
    let mut sortie = [&b"RIFF"[..], &(36 + nombre * 2).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(), &1u16.to_le_bytes()].concat();
    sortie.extend([&rythme.to_le_bytes()[..], &(rythme * 2).to_le_bytes(), &2u16.to_le_bytes(), &16u16.to_le_bytes(), b"data", &(nombre * 2).to_le_bytes()].concat());
    sortie.extend(echantillons);
    sortie
}

fn fort_puis_faible(niveaux: &[u8]) -> bool {
    let moyenne = |n: &[u8]| n.iter().map(|n| f64::from(*n)).sum::<f64>() / n.len() as f64;
    let (debut, fin) = (moyenne(&niveaux[4..44]), moyenne(&niveaux[52..92]));
    debut > 200.0 && (0.15..0.35).contains(&(fin / debut))
}

fn archive(fichiers: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (nom, octets) in fichiers {
        zip.start_file(*nom, SimpleFileOptions::default()).unwrap();
        zip.write_all(octets).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn atome(nom: &[u8; 4], contenu: &[&[u8]]) -> Vec<u8> {
    let contenu = contenu.concat();
    [&(contenu.len() as u32 + 8).to_be_bytes()[..], nom, &contenu].concat()
}

fn entiers(valeurs: &[u32]) -> Vec<u8> {
    valeurs.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// Un .mov fait d'une suite de JPEG, filmé couché, avec deux images par seconde.
fn film(images: &[Vec<u8>], largeur: u32, hauteur: u32) -> Vec<u8> {
    const UNITE: u32 = 65_536;
    let entete = atome(b"ftyp", &[b"qt  ", &[0; 4], b"qt  "]);
    let nombre = images.len() as u32;
    let (mut places, mut place) = (vec![0, nombre], entete.len() as u32 + 8);
    for image in images {
        places.push(place);
        place += image.len() as u32;
    }
    let tailles: Vec<u32> = [0, 0, nombre].into_iter().chain(images.iter().map(|i| i.len() as u32)).collect();
    let droite = [UNITE, 0, 0, 0, UNITE, 0, 0, 0, 1 << 30];
    let quart_de_tour = [0, UNITE, 0, UNITE.wrapping_neg(), 0, 0, hauteur * UNITE, 0, 1 << 30];
    let mvhd = atome(b"mvhd", &[&entiers(&[0, 0, 0, 2, nombre, UNITE, 0x0100_0000, 0, 0]), &entiers(&droite), &[0; 24], &entiers(&[2])]);
    let tkhd = atome(b"tkhd", &[&entiers(&[7, 0, 0, 1, 0, nombre, 0, 0, 0, 0]), &entiers(&quart_de_tour), &entiers(&[largeur * UNITE, hauteur * UNITE])]);
    let mdhd = atome(b"mdhd", &[&entiers(&[0, 0, 0, 2, nombre, 0])]);
    let hdlr = |genre: &[u8; 4], role: &[u8; 4]| atome(b"hdlr", &[&[0; 4], role, genre, &[0; 13]]);
    let dimensions = [(largeur as u16).to_be_bytes(), (hauteur as u16).to_be_bytes()].concat();
    let jpeg = atome(b"jpeg", &[&[0, 0, 0, 0, 0, 0, 0, 1], &[0; 16], &dimensions, &entiers(&[72 * UNITE, 72 * UNITE, 0]), &[0, 1], &[0; 32], &[0, 24, 0xFF, 0xFF]]);
    let stbl = atome(b"stbl", &[
        &atome(b"stsd", &[&entiers(&[0, 1]), &jpeg]),
        &atome(b"stts", &[&entiers(&[0, 1, nombre, 1])]),
        &atome(b"stsc", &[&entiers(&[0, 1, 1, 1, 1])]),
        &atome(b"stsz", &[&entiers(&tailles)]),
        &atome(b"stco", &[&entiers(&places)]),
    ]);
    let dinf = atome(b"dinf", &[&atome(b"dref", &[&entiers(&[0, 1]), &atome(b"alis", &[&entiers(&[1])])])]);
    let minf = atome(b"minf", &[&atome(b"vmhd", &[&entiers(&[1, 0, 0])]), &hdlr(b"alis", b"dhlr"), &dinf, &stbl]);
    let mdia = atome(b"mdia", &[&mdhd, &hdlr(b"vide", b"mhlr"), &minf]);
    let moov = atome(b"moov", &[&mvhd, &atome(b"trak", &[&tkhd, &mdia])]);
    let donnees: Vec<&[u8]> = images.iter().map(Vec::as_slice).collect();
    [entete, atome(b"mdat", &donnees), moov].concat()
}

fn film_de_dix_secondes() -> Vec<u8> {
    let noire = encoder(&DynamicImage::new_rgb8(640, 360), ImageFormat::Jpeg);
    let claire = encoder(&reperee(640, 360), ImageFormat::Jpeg);
    film(&[vec![noire; 4], vec![claire; 16]].concat(), 640, 360)
}

/// Des octets qui ne ressemblent à rien, toujours les mêmes.
fn hasard(nombre: usize, mut graine: u64) -> Vec<u8> {
    (0..nombre).map(|_| {
        graine ^= graine << 13;
        graine ^= graine >> 7;
        graine ^= graine << 17;
        (graine >> 24) as u8
    }).collect()
}

/// Lance un outil du système. Faux s'il est absent ou s'il ne sait pas faire.
fn outil(programme: &str, arguments: &[&str]) -> bool {
    let fait = Command::new(programme).args(arguments).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if !fait {
        eprintln!("SAUTÉ : {programme} {}", arguments.join(" "));
    }
    fait
}

#[test]
fn genres() {
    for (nom, genre) in [
        ("PHOTO.JPG", Genre::Image), ("a.heic", Genre::Image), ("plan.svg", Genre::Image), ("film.MOV", Genre::Video), ("bail.pdf", Genre::Pdf), ("voix.m4a", Genre::Son),
        ("notes.txt", Genre::Texte), ("main.rs", Genre::Texte), ("lettre.docx", Genre::Texte), ("tout.zip", Genre::Archive), ("tout.tar.gz", Genre::Archive), ("jeu.exe", Genre::Autre), ("sans extension", Genre::Autre), ("", Genre::Autre),
    ] {
        assert_eq!(Genre::de(nom), genre, "{nom}");
    }
}

#[test]
fn images() {
    let banc = Banc::nouveau();
    for (nom, format) in [("a.png", ImageFormat::Png), ("a.jpg", ImageFormat::Jpeg), ("a.webp", ImageFormat::WebP), ("a.gif", ImageFormat::Gif), ("menteur.jpg", ImageFormat::Png)] {
        let vignette = banc.montrer(nom, &encoder(&reperee(2000, 1000), format));
        assert_eq!(vignette.detail.as_deref(), Some("2000 × 1000"), "{nom}");
        let image = pixels(&vignette);
        assert_eq!(image.dimensions(), (960, 480), "{nom}");
        assert!(proche(image.get_pixel(20, 20), ROUGE) && proche(image.get_pixel(900, 20), BLEU), "{nom}");
    }

    let tournee = banc.montrer("téléphone.jpeg", &couchee(4032, 3024));
    assert_eq!(tournee.detail.as_deref(), Some("3024 × 4032"));
    let image = pixels(&tournee);
    assert_eq!(image.dimensions(), (720, 960));
    assert!(proche(image.get_pixel(700, 20), ROUGE) && proche(image.get_pixel(20, 20), BLEU), "la photo n'est pas redressée");

    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 200 100"><rect width="50" height="25" fill="rgb(220,30,30)"/><text x="80" y="60" font-size="30">Abc</text><image xlink:href="SECRET" width="200" height="100"/></svg>"#;
    let secret = banc.ecrire("secret.png", &encoder(&reperee(200, 100), ImageFormat::Png));
    let image = pixels(&banc.montrer("plan.svg", svg.replace("SECRET", secret.to_str().unwrap()).as_bytes()));
    assert_eq!(image.dimensions(), (960, 480));
    assert!(proche(image.get_pixel(20, 20), ROUGE));
    assert!(proche(image.get_pixel(900, 20), [255, 255, 255]), "le SVG a pu lire un autre fichier de l'ordinateur");
    assert!(image.pixels().filter(|p| proche(p, [0, 0, 0])).count() > 500, "le texte du SVG n'est pas dessiné");
}

#[test]
#[cfg(target_os = "macos")]
fn images_que_seul_le_mac_sait_lire() {
    let banc = Banc::nouveau();
    let couchee = banc.ecrire("couchée.jpg", &couchee(2000, 1000));
    let droite = banc.ecrire("droite.jpg", &encoder(&reperee(1000, 2000), ImageFormat::Jpeg));
    // `sips` ne sait pas noter le sens d'un AVIF.
    for (format, nom, source, coin) in [("heic", "a.heic", &couchee, 460), ("tiff", "a.tif", &couchee, 460), ("psd", "a.psd", &couchee, 460), ("bmp", "a.bmp", &couchee, 460), ("avif", "a.avif", &droite, 20)] {
        let chemin = banc.ordinateur.path().join(nom);
        assert!(outil("sips", &["-s", "format", format, source.to_str().unwrap(), "--out", chemin.to_str().unwrap()]), "{nom}");
        let vignette = banc.montrer(nom, &std::fs::read(&chemin).unwrap());
        assert_eq!(vignette.detail.as_deref(), Some("1000 × 2000"), "{nom}");
        let image = pixels(&vignette);
        assert_eq!(image.dimensions(), (480, 960), "{nom}");
        assert!(proche(image.get_pixel(coin, 20), ROUGE) && proche(image.get_pixel(480 - coin, 20), BLEU), "{nom}");
    }
}

#[test]
fn pdf_premiere_page() {
    let banc = Banc::nouveau();
    let vignette = banc.montrer("bail.pdf", &pdf(12, false));
    assert_eq!(vignette.detail.as_deref(), Some("12 pages"));
    let image = pixels(&vignette);
    assert_eq!(image.dimensions(), (678, 960));
    assert!(proche(image.get_pixel(10, 10), [255, 255, 255]), "le fond n'est pas blanc");
    assert!(proche(image.get_pixel(190, 170), ROUGE));
    assert!((300..480).flat_map(|y| (60..600).map(move |x| (x, y))).filter(|(x, y)| proche(image.get_pixel(*x, *y), [0, 0, 0])).count() > 800, "le texte n'est pas dessiné");
    assert_eq!(banc.montrer("seule.pdf", &pdf(1, false)).detail.as_deref(), Some("1 page"));
    assert_eq!(banc.montrer("verrou.pdf", &pdf(3, true)), RIEN);
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn videos() {
    if cfg!(target_os = "linux") && !outil("ffmpeg", &["-version"]) {
        return;
    }
    let banc = Banc::nouveau();
    let octets = film_de_dix_secondes();
    let (id, vignette) = banc.deposer(&banc.ecrire("vacances d'été.mov", &octets));
    assert_eq!(vignette.detail.as_deref(), Some("0:10"));
    let image = pixels(&vignette);
    assert_eq!(image.dimensions(), (360, 640), "la vidéo n'est pas redressée");
    assert!(proche(image.get_pixel(340, 20), ROUGE) && proche(image.get_pixel(20, 20), BLEU), "image noire ou de travers");

    // Depuis la mémoire, une vidéo ne donne rien, et ne remplace pas l'aperçu fait au dépôt.
    assert_eq!(banc.reserve.rattraper_vignette(&id, &Suivi::default()).unwrap(), vignette);
    assert_eq!(banc.reserve.vignette(&id), Some(vignette));
    std::fs::remove_file(banc.range(&id)).unwrap();
    assert_eq!(banc.reserve.rattraper_vignette(&id, &Suivi::default()).unwrap(), RIEN);
    assert_eq!(banc.reserve.vignette(&id), Some(RIEN));
}

#[test]
fn sons() {
    let banc = Banc::nouveau();
    let source = wav(12, 44_100);
    let vignette = banc.montrer("voix.wav", &source);
    assert_eq!(vignette.detail.as_deref(), Some("0:12"));
    assert!(fort_puis_faible(onde(&vignette)), "{vignette:?}");
    assert_eq!(onde(&banc.montrer("silence.wav", &[&source[..44], &vec![0; source.len() - 44]].concat())), [0; NIVEAUX]);

    let entree = banc.ecrire("source.wav", &source);
    let sortie = |nom: &str| banc.ordinateur.path().join(nom).to_str().unwrap().to_owned();
    let entree = entree.to_str().unwrap();
    let mut faits = Vec::new();
    if cfg!(target_os = "macos") {
        for (nom, options) in [("aac.m4a", ["m4af", "aac"]), ("alac.m4a", ["m4af", "alac"]), ("a.flac", ["flac", "flac"]), ("a.aiff", ["AIFF", "BEI16"]), ("a.aac", ["adts", "aac"])] {
            assert!(outil("afconvert", &["-f", options[0], "-d", options[1], entree, &sortie(nom)]), "{nom}");
            faits.push(nom);
        }
    }
    for (nom, codec) in [("a.mp3", "libmp3lame"), ("a.ogg", "libvorbis"), ("a.mka", "flac")] {
        if outil("ffmpeg", &["-nostdin", "-y", "-i", entree, "-c:a", codec, &sortie(nom)]) {
            faits.push(nom);
        }
    }
    for nom in faits {
        let vignette = banc.montrer(nom, &std::fs::read(sortie(nom)).unwrap());
        assert_eq!(vignette.detail.as_deref(), Some("0:12"), "{nom}");
        assert!(fort_puis_faible(onde(&vignette)), "{nom} {vignette:?}");
    }
}

#[test]
fn une_heure_de_son_ne_prend_pas_deux_secondes() {
    let banc = Banc::nouveau();
    let mut chemins = vec![banc.ecrire("conférence.wav", &wav(3_600, 2_000))];
    let source = banc.ecrire("source.wav", &wav(3_600, 8_000));
    let compresse = banc.ordinateur.path().join("conférence.m4a");
    if cfg!(target_os = "macos") {
        assert!(outil("afconvert", &["-f", "m4af", "-d", "aac", source.to_str().unwrap(), compresse.to_str().unwrap()]));
        chemins.push(compresse);
    }
    for chemin in chemins {
        let debut = Instant::now();
        let (_, vignette) = banc.deposer(&chemin);
        assert!(debut.elapsed() < Duration::from_secs(3), "{:?}", debut.elapsed());
        assert_eq!(vignette.detail.as_deref(), Some("1:00:00"));
        assert!(fort_puis_faible(onde(&vignette)), "{vignette:?}");
    }
}

#[test]
fn textes() {
    let banc = Banc::nouveau();
    assert_eq!(texte(&banc.montrer("notes.txt", "L'été à Nîmes\r\n\r\n\u{202E}piégé\u{0007} 😀\n".as_bytes())), "L'été à Nîmes\n\npiégé 😀");
    let utf16: Vec<u8> = "\u{FEFF}Ça marche".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(texte(&banc.montrer("windows.txt", &utf16)), "Ça marche");
    assert_eq!(texte(&banc.montrer("ancien.csv", b"pr\xE9nom;\xE2ge\n\xC9lise;16")), "prénom;âge\nÉlise;16");
    let long = "une ligne bien trop longue\n".repeat(200_000);
    let vignette = banc.montrer("journal.log", long.as_bytes());
    assert!(texte(&vignette).chars().count() <= 2_000 && texte(&vignette).lines().count() <= 40);
    assert_eq!(banc.montrer("programme.txt", &hasard(5_000, 3)), RIEN);
    assert_eq!(banc.montrer("image.txt", &encoder(&reperee(40, 40), ImageFormat::Png)), RIEN);
}

#[test]
fn documents_et_archives() {
    let banc = Banc::nouveau();
    let miniature = encoder(&reperee(400, 300), ImageFormat::Jpeg);
    for (nom, chemin) in [("a.docx", "docProps/thumbnail.jpeg"), ("a.odt", "Thumbnails/thumbnail.png"), ("a.pages", "preview.jpg"), ("a.key", "QuickLook/Thumbnail.jpg"), ("a.epub", "OEBPS/images/Cover.jpg")] {
        let image = pixels(&banc.montrer(nom, &archive(&[("autre.xml", b"<a/>"), (chemin, &miniature)])));
        assert_eq!(image.dimensions(), (400, 300), "{nom}");
    }

    let docx = br#"<?xml version="1.0"?><w:document xmlns:w="w"><w:body><w:p><w:r><w:t>Caf&#xE9; &amp; th&#233;</w:t></w:r></w:p><w:p><w:r><w:instrText>PAGE</w:instrText><w:t xml:space="preserve">Deux </w:t></w:r><w:r><w:t>mots</w:t></w:r></w:p></w:body></w:document>"#;
    assert_eq!(texte(&banc.montrer("lettre.docx", &archive(&[("word/document.xml", docx)]))), "Café & thé\nDeux mots");
    let odt = r#"<o:d xmlns:o="o" xmlns:text="t"><text:h>Titre</text:h><text:p>Un <text:span>été</text:span></text:p></o:d>"#;
    assert_eq!(texte(&banc.montrer("lettre.odt", &archive(&[("content.xml", odt.as_bytes())]))), "Titre\nUn été");

    let diapo = |texte: &str| format!(r#"<p:sld xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>{texte}</a:t></a:r></a:p></p:sld>"#).into_bytes();
    let pptx = archive(&[("ppt/slides/slide10.xml", &diapo("Fin")), ("ppt/slides/slide2.xml", &diapo("Milieu")), ("ppt/slides/slide1.xml", &diapo("Début")), ("ppt/slides/_rels/slide1.xml.rels", b"")]);
    let vignette = banc.montrer("expo.pptx", &pptx);
    assert_eq!((texte(&vignette), vignette.detail.as_deref()), ("Début\nMilieu\nFin", Some("3 slides")));

    let feuille = br#"<worksheet><sheetData><row><c t="s"><v>1</v></c><c><v>42</v></c></row><row><c t="s"><v>0</v></c><c t="s"><v>99</v></c><c t="inlineStr"><is><t>ici</t></is></c></row></sheetData></worksheet>"#;
    let chaines = "<sst><si><t>Été</t></si><si><r><t>Pr</t></r><r><t>ix</t></r></si></sst>";
    let vignette = banc.montrer("comptes.xlsx", &archive(&[("xl/worksheets/sheet1.xml", feuille), ("xl/sharedStrings.xml", chaines.as_bytes())]));
    assert_eq!((texte(&vignette), vignette.detail.as_deref()), ("Prix   42\nÉté   ici", Some("1 sheet")));

    let vignette = banc.montrer("tout.zip", &archive(&[("photos/été.jpg", b"1"), ("photos/", b""), ("__MACOSX/._été.jpg", b"2"), ("lisez-moi.txt", b"3")]));
    assert_eq!((texte(&vignette), vignette.detail.as_deref()), ("photos/été.jpg\nlisez-moi.txt", Some("2 files")));
    for nom in ["a.7z", "a.rar", "a.tar", "jeu.exe", "sans extension"] {
        assert_eq!(banc.montrer(nom, b"peu importe"), RIEN);
    }
}

#[test]
#[cfg(target_os = "macos")]
fn documents_du_mac() {
    let banc = Banc::nouveau();
    let source = banc.ecrire("source.html", "<meta charset=utf-8><h1>Le château</h1><p>Un été à Nîmes</p>".as_bytes());
    for format in ["docx", "odt"] {
        let chemin = banc.ordinateur.path().join(format!("lettre.{format}"));
        assert!(outil("textutil", &["-convert", format, source.to_str().unwrap(), "-output", chemin.to_str().unwrap()]));
        assert_eq!(texte(&banc.montrer(&format!("lettre.{format}"), &std::fs::read(&chemin).unwrap())), "Le château\nUn été à Nîmes", "{format}");
    }
}

#[test]
fn des_bombes_ne_font_rien_sauter() {
    let banc = Banc::nouveau();
    let gros = vec![b' '; 400 * 1024 * 1024];
    let bombe = archive(&[("docProps/thumbnail.jpeg", &gros), ("word/document.xml", &gros)]);
    drop(gros);
    assert!(bombe.len() < 2 * 1024 * 1024);
    let mut immense = reperee(64, 64).into_rgb8();
    immense.put_pixel(0, 0, Rgb([1, 2, 3]));
    let mut png = encoder(&DynamicImage::ImageRgb8(immense), ImageFormat::Png);
    // Les dimensions annoncées, sans refaire la somme de contrôle : un décodeur trop confiant réserverait des gigaoctets.
    png[16..24].copy_from_slice(&entiers(&[60_000, 60_000]));
    let poupees = "<g>".repeat(200_000);
    for (nom, octets) in [("bombe.docx", bombe), ("bombe.png", png), ("bombe.svg", format!("<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>{poupees}").into_bytes())] {
        let debut = Instant::now();
        assert_eq!(banc.montrer(nom, &octets), RIEN, "{nom}");
        assert!(debut.elapsed() < Duration::from_secs(20), "{nom} {:?}", debut.elapsed());
    }
}

fn nuages(octaves: u32, nombre: usize) -> Vec<u8> {
    let nuages = r#"<rect width="2000" height="2000" filter="url(#n)"/>"#.repeat(nombre);
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="2000" height="2000"><filter id="n"><feTurbulence baseFrequency="0.9" numOctaves="{octaves}"/></filter>{nuages}</svg>"#).into_bytes()
}

#[test]
fn un_fichier_interminable_est_abandonne_au_bout_de_huit_secondes() {
    let banc = Banc::nouveau();
    let svg = nuages(5, 300);
    let debut = Instant::now();
    let (id, vignette) = banc.deposer(&banc.ecrire("interminable.svg", &svg));
    assert!((8_000..9_000).contains(&debut.elapsed().as_millis()), "{:?}", debut.elapsed());
    assert_eq!(vignette, RIEN);
    assert_eq!(*banc.reserve.lire(&id, 1 << 20, &Suivi::default()).unwrap(), svg, "le fichier a souffert");
}

/// Ce SVG fait paniquer la bibliothèque qui le dessine : sans sous-processus, il fermerait l'appli.
#[test]
fn un_decodeur_qui_plante_n_emporte_pas_l_appli() {
    let banc = Banc::nouveau();
    assert_eq!(banc.montrer("piège.svg", &nuages(200, 1)), RIEN);
    pixels(&banc.montrer("sage.svg", &nuages(2, 1)));
}

#[test]
fn octets_au_hasard_fichiers_vides_et_coupes() {
    let banc = Banc::nouveau();
    let vrais = [
        ("a.png", encoder(&reperee(300, 200), ImageFormat::Png)),
        ("a.jpg", couchee(300, 200)),
        ("a.pdf", pdf(2, false)),
        ("a.wav", wav(1, 8_000)),
        ("a.mov", film_de_dix_secondes()),
        ("a.docx", archive(&[("word/document.xml", b"<w:p><w:t>abc</w:t></w:p>")])),
        ("a.zip", archive(&[("a", b"1")])),
    ];
    for (nom, octets) in &vrais {
        // Le résultat importe peu, du moment que le dépôt réussit et que l'aperçu se relit.
        for (essai, coupe) in [octets.len() / 2, octets.len() - 1, 20].into_iter().enumerate() {
            banc.deposer(&banc.ecrire(&format!("coupé {essai} {nom}"), &octets[..coupe]));
        }
        let mut abime = octets.clone();
        for (place, octet) in hasard(40, 11).chunks(2).zip(hasard(20, 5)) {
            let place = usize::from(u16::from_le_bytes([place[0], place[1]])) % abime.len();
            abime[place] = octet;
        }
        banc.deposer(&banc.ecrire(&format!("abîmé {nom}"), &abime));
    }
    for extension in ["png", "jpg", "heic", "svg", "pdf", "mov", "mkv", "mp3", "m4a", "ogg", "flac", "docx", "pages", "epub", "zip", "doc", "rs", "exe"] {
        assert_eq!(banc.montrer(&format!("vide.{extension}"), b"").corps, Corps::Rien, "{extension} vide");
        for graine in [1, 2] {
            assert_eq!(banc.montrer(&format!("hasard{graine}.{extension}"), &hasard(30_000, graine)).corps, Corps::Rien, "{extension} au hasard");
        }
    }
}

#[test]
fn rien_en_clair_et_rien_d_echangeable() {
    let banc = Banc::nouveau();
    let phrase = "phrase très reconnaissable numéro 7341";
    let (premier, apercu) = banc.deposer(&banc.ecrire("journal intime.txt", phrase.as_bytes()));
    assert_eq!(texte(&apercu), phrase);
    let (second, autre) = banc.deposer(&banc.ecrire("photo.png", &encoder(&reperee(900, 700), ImageFormat::Png)));
    let Corps::Image(jpeg) = &autre.corps else { panic!() };

    let interdits: Vec<Vec<u8>> = [phrase.as_bytes(), b"reconnaissable", b"journal intime", b"JFIF", "900 × 700".as_bytes()].into_iter().map(<[u8]>::to_vec).chain(jpeg.chunks_exact(24).map(<[u8]>::to_vec)).collect();
    for entree in std::fs::read_dir(banc.cle.path().join("coffre-fort")).unwrap() {
        let chemin = entree.unwrap().path();
        let octets = std::fs::read(&chemin).unwrap();
        for interdit in interdits.iter().take(5).chain(interdits.iter().skip(5).step_by(97)) {
            assert!(!octets.windows(interdit.len()).any(|f| f == interdit), "du clair dans {}", chemin.display());
        }
        if chemin.extension().unwrap() == "vignette" {
            assert_eq!((octets.len() - 8 - 32 - 16) % (16 * 1024), 0, "la taille trahit le contenu");
        }
    }

    let (un, deux) = (banc.range(&premier), banc.range(&second));
    let (octets_un, octets_deux) = (std::fs::read(&un).unwrap(), std::fs::read(&deux).unwrap());
    std::fs::write(&un, &octets_deux).unwrap();
    std::fs::write(&deux, &octets_un).unwrap();
    assert_eq!((banc.reserve.vignette(&premier), banc.reserve.vignette(&second)), (None, None), "deux aperçus échangés sont acceptés");
    for (place, longueur) in [(0, octets_un.len()), (20, octets_un.len()), (100, octets_un.len()), (octets_un.len() - 1, octets_un.len()), (0, 30), (0, 0)] {
        let mut abime = octets_un[..longueur].to_vec();
        if let Some(octet) = abime.get_mut(place) {
            *octet ^= 1;
        }
        std::fs::write(&un, abime).unwrap();
        assert_eq!(banc.reserve.vignette(&premier), None, "octet {place} sur {longueur}");
    }
    // Le fichier n'a pas souffert, et son aperçu se refait.
    assert_eq!(banc.reserve.rattraper_vignette(&premier, &Suivi::default()).unwrap(), apercu);
    assert_eq!(banc.reserve.vignette(&premier), Some(apercu));
}

#[test]
fn suppression_orphelins_et_ancienne_liste() {
    let banc = Banc::nouveau();
    let (premier, _) = banc.deposer(&banc.ecrire("a.txt", b"a"));
    let (second, _) = banc.deposer(&banc.ecrire("b.txt", b"b"));
    let inventaire = banc.reserve.lister().unwrap();
    assert_eq!((inventaire.fichiers.len(), banc.vignettes()), (2, 2), "un aperçu passe pour un fichier");

    banc.reserve.supprimer(&premier).unwrap();
    assert!(!banc.range(&premier).exists() && banc.range(&second).exists());
    assert_eq!(banc.reserve.vignette(&premier), None);

    std::fs::copy(banc.range(&second), banc.range(&[7; 16])).unwrap();
    let etranger = banc.cle.path().join("coffre-fort").join("vacances.vignette");
    std::fs::write(&etranger, b"pas a nous").unwrap();
    banc.reserve.nettoyer();
    assert!(!banc.range(&[7; 16]).exists(), "l'orphelin est resté");
    assert!(banc.range(&second).exists() && etranger.exists(), "un fichier de trop a été enlevé");
    assert!(banc.reserve.vignette(&second).is_some());
}

#[test]
fn annuler_arrete_aussi_l_apercu() {
    let banc = Banc::nouveau();
    let chemin = banc.ecrire("gros.wav", &wav(1_200, 48_000));
    let suivi = Arc::new(Suivi::default());
    let autre = suivi.clone();
    let minuteur = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        autre.annuler();
        Instant::now()
    });
    let rendu = banc.reserve.deposer(&chemin, &suivi);
    let attente = minuteur.join().unwrap().elapsed();
    assert_eq!(rendu.err(), Some(Erreur::Annule));
    assert!(attente < Duration::from_millis(500), "{attente:?}");
    assert_eq!(std::fs::read_dir(banc.cle.path().join("coffre-fort")).unwrap().count(), 0, "l'annulation a laissé des restes");

    let (id, _) = banc.deposer(&banc.ecrire("petit.wav", &wav(60, 8_000)));
    std::fs::remove_file(banc.range(&id)).unwrap();
    let annule = Suivi::default();
    annule.annuler();
    assert_eq!(banc.reserve.rattraper_vignette(&id, &annule).err(), Some(Erreur::Annule));
    assert_eq!(banc.reserve.vignette(&id), None);
}
