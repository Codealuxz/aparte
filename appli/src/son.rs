//! Le petit son de réception, joué depuis la mémoire : rien n'est écrit sur l'ordinateur.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Un son au choix dans les réglages. La clé est ce que le coffre retient.
pub struct Son {
    pub cle: &'static str,
    pub nom: &'static str,
    wav: &'static [u8],
}

macro_rules! sons {
    ($($cle:literal, $nom:literal, $fichier:literal;)+) => {
        &[$(Son { cle: $cle, nom: $nom, wav: include_bytes!(concat!("../ressources/sons/", $fichier, ".wav")) }),+]
    };
}

/// Le premier est celui d'un coffre neuf. Les autres sont dans le domaine public (CC0), leurs auteurs sont cités dans le README.
pub const SONS: &[Son] = sons! {
    "two-notes", "Two notes", "reception";
    "ping", "Ping", "ping";
    "friendly", "Friendly", "friendly";
    "tintong", "Tin tong", "tintong";
    "chime", "Chime", "chime";
    "stairs", "Stairs", "stairs";
    "bink", "Bink", "bink";
    "polite", "Polite", "polite";
    "chord", "Chord", "chord";
    "chord-2", "Chord 2", "chord-2";
    "glass", "Glass", "glass";
    "cloud", "Cloud", "cloud";
    "unphased", "Unphased", "unphased";
    "confirm", "Confirm", "confirm";
    "double-tap", "Double tap", "double-tap";
    "zaping", "Zaping", "zaping";
};

const ENTETE_WAV: usize = 44;
const ECHANTILLONS_PAR_SECONDE: f32 = 44_100.0;
pub const NIVEAUX: usize = 30;

static ACTIF: AtomicBool = AtomicBool::new(false);

/// Appelé par la vraie appli seulement : les tests restent muets.
pub fn activer() {
    ACTIF.store(true, Ordering::Relaxed);
}

/// Un son retiré depuis redevient le premier de la liste.
pub fn rang(cle: &str) -> usize {
    SONS.iter().position(|son| son.cle == cle).unwrap_or(0)
}

/// Sans effet si l'ordinateur n'a pas de sortie audio : un son manqué ne doit jamais gêner la discussion.
pub fn jouer(cle: &str) {
    if ACTIF.load(Ordering::Relaxed) {
        emettre(SONS[rang(cle)].wav);
    }
}

impl Son {
    pub fn duree(&self) -> f32 {
        (self.wav.len() - ENTETE_WAV) as f32 / 2.0 / ECHANTILLONS_PAR_SECONDE
    }
}

/// La forme de chaque son, pour la dessiner : le plus fort de chaque tranche, entre 0 et 1.
pub static FORMES: LazyLock<Vec<[f32; NIVEAUX]>> = LazyLock::new(|| {
    SONS.iter()
        .map(|son| {
            let echantillons: Vec<f32> = son.wav[ENTETE_WAV..].chunks_exact(2).map(|o| f32::from(i16::from_le_bytes([o[0], o[1]])).abs()).collect();
            let tranche = echantillons.len().div_ceil(NIVEAUX).max(1);
            let mut forme = [0.0; NIVEAUX];
            for (niveau, morceau) in forme.iter_mut().zip(echantillons.chunks(tranche)) {
                *niveau = morceau.iter().copied().fold(0.0, f32::max);
            }
            let crete = forme.iter().copied().fold(1.0, f32::max);
            forme.map(|niveau| niveau / crete)
        })
        .collect()
});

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
    fn les_sons_ont_le_format_annonce() {
        for Son { cle, wav, .. } in SONS {
            let nombre = |debut: usize, taille: usize| wav[debut..debut + taille].iter().rev().fold(0usize, |n, octet| n << 8 | usize::from(*octet));
            assert_eq!((&wav[..4], &wav[8..16], &wav[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]), "{cle}");
            assert_eq!((nombre(22, 2), nombre(24, 4), nombre(34, 2)), (1, 44_100, 16), "{cle}");
            assert_eq!(nombre(40, 4), wav.len() - ENTETE_WAV, "{cle}");
            assert!(nombre(40, 4) < 2 * 2 * 44_100, "{cle} doit rester sous deux secondes");
        }
    }

    #[test]
    fn chaque_son_a_sa_cle_et_sa_forme() {
        for (place, son) in SONS.iter().enumerate() {
            assert_eq!(rang(son.cle), place);
            assert!(FORMES[place].iter().any(|niveau| *niveau > 0.99), "{}", son.cle);
        }
        assert_eq!(rang("un son retiré"), 0);
    }
}
