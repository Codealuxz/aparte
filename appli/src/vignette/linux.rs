//! Linux n'a pas de décodeur vidéo commun à tous : ffmpeg, s'il est installé, rend une image dans un tube.

use std::ffi::OsString;
use std::io::Cursor;
use std::path::Path;
use std::process::{Command, Stdio};

use image::DynamicImage;

use super::images::{en_vignette, parlante};
use super::{COTE_MAX, Matiere, Vignette, duree};
use crate::photo;

#[cfg(target_os = "linux")]
pub fn image(_: &Matiere) -> Option<Vignette> {
    None
}

pub fn video(matiere: &Matiere) -> Option<Vignette> {
    let Matiere::Chemin(chemin) = matiere else { return None };
    let secondes = mesurer(chemin)?;
    let image = parlante(secondes, |instant| extraire(chemin, instant))?;
    en_vignette(image, duree(secondes))
}

/// Sans sortie demandée, ffmpeg décrit le fichier puis s'arrête.
fn mesurer(chemin: &Path) -> Option<f64> {
    let description = ffmpeg(chemin, 0.0).stdout(Stdio::null()).stderr(Stdio::piped()).output().ok()?.stderr;
    lire_la_duree(&String::from_utf8_lossy(&description)).or(Some(0.0))
}

fn extraire(chemin: &Path, instant: f64) -> Option<DynamicImage> {
    // Les bornes évitent d'agrandir une petite vidéo.
    let taille = format!("scale='min({COTE_MAX},iw)':'min({COTE_MAX},ih)':force_original_aspect_ratio=decrease");
    let sortie = ffmpeg(chemin, instant)
        .args(["-map", "0:V:0", "-frames:v", "1", "-vf", &taille, "-f", "image2pipe", "-c:v", "png", "pipe:1"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    photo::decoder(Cursor::new(sortie.stdout)).ok()
}

/// « file » seul : une liste de lecture déguisée en vidéo ne peut rien demander au réseau.
fn ffmpeg(chemin: &Path, instant: f64) -> Command {
    let mut adresse = OsString::from("file:");
    adresse.push(chemin);
    let mut commande = Command::new("ffmpeg");
    commande.args(["-nostdin", "-hide_banner", "-protocol_whitelist", "file", "-ss", &format!("{instant:.3}"), "-i"]).arg(adresse).stdin(Stdio::null());
    commande
}

/// « Duration: 00:01:24.52, start: 0.000000, bitrate: 1205 kb/s »
fn lire_la_duree(description: &str) -> Option<f64> {
    let (_, suite) = description.split_once("Duration: ")?;
    let mut parties = suite.split(',').next()?.split(':').map(|p| p.trim().parse::<f64>().ok());
    let (heures, minutes, secondes) = (parties.next()??, parties.next()??, parties.next()??);
    Some(heures * 3600.0 + minutes * 60.0 + secondes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vignette::Corps;

    #[test]
    fn duree_annoncee_par_ffmpeg() {
        assert_eq!(lire_la_duree("  Duration: 01:01:24.52, start: 0.000000, bitrate: 1205 kb/s"), Some(3684.52));
        assert_eq!(lire_la_duree("  Duration: N/A, bitrate: N/A"), None);
        assert_eq!(lire_la_duree("No such file"), None);
    }

    #[test]
    fn une_video_passe_par_ffmpeg() {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("-i film d'été %03d.mp4");
        // Deux secondes noires, puis une mire.
        let fabrique = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "color=black:s=640x360:d=2", "-f", "lavfi", "-i", "testsrc=s=640x360:d=6", "-filter_complex", "concat=n=2", "-c:v", "mpeg4"])
            .arg(format!("file:{}", chemin.display()))
            .status();
        if !fabrique.is_ok_and(|statut| statut.success()) {
            eprintln!("ffmpeg absent : essai sauté");
            return;
        }
        let vignette = video(&Matiere::Chemin(chemin)).unwrap();
        assert_eq!(vignette.detail.as_deref(), Some("0:08"));
        let Corps::Image(jpeg) = vignette.corps else { panic!("pas d'image") };
        let pixels = photo::relire(&jpeg).unwrap();
        assert_eq!(pixels.resolution(), [640, 360]);
        assert!(pixels.pixels().iter().filter(|p| p.r().max(p.g()).max(p.b()) > 60).count() > 50_000, "l'image choisie est noire");

        let faux = dossier.path().join("faux.mp4");
        std::fs::write(&faux, "#EXTM3U\n#EXTINF:10,\nhttp://127.0.0.1:9/x.ts\n").unwrap();
        assert_eq!(video(&Matiere::Chemin(faux)), None);
    }
}
