//! Le petit son de réception, joué depuis la mémoire : rien n'est écrit sur l'ordinateur.

use std::sync::atomic::{AtomicBool, Ordering};

const RECEPTION: &[u8] = include_bytes!("../ressources/sons/reception.wav");

static ACTIF: AtomicBool = AtomicBool::new(false);

/// Appelé par la vraie appli seulement : les tests restent muets.
pub fn activer() {
    ACTIF.store(true, Ordering::Relaxed);
}

/// Sans effet si l'ordinateur n'a pas de sortie audio : un son manqué ne doit jamais gêner la discussion.
pub fn jouer() {
    if ACTIF.load(Ordering::Relaxed) {
        emettre(RECEPTION);
    }
}

/// Dans un fil à part : réveiller la sortie audio peut prendre un instant, et le son doit exister jusqu'à sa fin.
#[cfg(target_os = "macos")]
fn emettre(son: &'static [u8]) {
    use objc2::AnyThread;
    use objc2_app_kit::NSSound;
    use objc2_foundation::NSData;

    let _ = std::thread::Builder::new().spawn(move || {
        let Some(lecture) = NSSound::initWithData(NSSound::alloc(), &NSData::with_bytes(son)) else { return };
        if lecture.play() {
            std::thread::sleep(std::time::Duration::from_secs_f64(lecture.duration() + 0.3));
        }
    });
}

#[cfg(windows)]
fn emettre(son: &'static [u8]) {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

    // SAFETY : `son` vit aussi longtemps que l'appli, et Windows ne fait que le lire.
    unsafe { PlaySoundW(son.as_ptr().cast(), std::ptr::null_mut(), SND_ASYNC | SND_MEMORY | SND_NODEFAULT) };
}

/// Une bibliothèque audio obligerait à installer ALSA pour lancer aparte : on confie le son au lecteur déjà présent.
#[cfg(target_os = "linux")]
fn emettre(son: &'static [u8]) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    const LECTEURS: [(&str, &[&str]); 2] = [("aplay", &["-q", "-"]), ("pacat", &["--playback", "--format=s16le", "--rate=44100", "--channels=1"])];
    const ENTETE_WAV: usize = 44;
    let _ = std::thread::Builder::new().spawn(move || {
        LECTEURS.iter().any(|(nom, options)| {
            let muet = || Stdio::null();
            let Ok(mut lecteur) = Command::new(nom).args(*options).stdin(Stdio::piped()).stdout(muet()).stderr(muet()).spawn() else { return false };
            let brut = if *nom == "pacat" { &son[ENTETE_WAV..] } else { son };
            let ecrit = lecteur.stdin.take().is_some_and(|mut entree| entree.write_all(brut).is_ok());
            lecteur.wait().is_ok_and(|fin| fin.success()) && ecrit
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pacat` reçoit le son sans son en-tête : un autre format donnerait du bruit.
    #[test]
    fn le_son_a_le_format_annonce() {
        let nombre = |debut: usize, taille: usize| RECEPTION[debut..debut + taille].iter().rev().fold(0usize, |n, octet| n << 8 | usize::from(*octet));
        assert_eq!((&RECEPTION[..4], &RECEPTION[8..16], &RECEPTION[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
        assert_eq!((nombre(22, 2), nombre(24, 4), nombre(34, 2)), (1, 44_100, 16));
        assert_eq!(nombre(40, 4), RECEPTION.len() - 44);
        assert!(nombre(40, 4) < 44_100, "le son doit rester sous une demi-seconde");
    }
}
