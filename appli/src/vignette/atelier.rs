//! Le côté de l'appli : lancer le sous-processus, lui confier un fichier, attendre, et le tuer s'il traîne.

use std::ffi::OsString;
use std::io::{BufReader, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use symphonia::core::io::MediaSource;

use super::{ARGUMENT, Corps, Recette, Vignette, classer};
use crate::fichiers::ouvrir_source;

pub const DELAI: Duration = Duration::from_secs(8);
/// Une image à voir en entier vaut bien d'attendre un peu plus qu'un aperçu.
pub const DELAI_GRANDE: Duration = Duration::from_secs(20);
/// Ce qu'un fichier déjà chiffré peut prendre de mémoire pour être montré.
pub const LIMITE_MEMOIRE: u64 = 64 * 1024 * 1024;
const PAS: Duration = Duration::from_millis(10);

/// Le premier octet d'une demande : ce qui suit le nom, et la taille voulue.
const CHEMIN: u8 = 0;
pub const CONTENU: u8 = 1;
pub const GRANDE: u8 = 2;

/// Ce qui relance l'appli. Sous Linux, c'est parfois le chargeur du système suivi du programme.
static COMMANDE: OnceLock<Vec<OsString>> = OnceLock::new();

pub(super) fn retenir_la_commande() {
    let Ok(executable) = std::env::current_exe() else { return };
    let commande = match std::env::var_os("APARTE_EXECUTABLE") {
        // Sur une clé montée sans droit d'exécution, voir `lancer-linux.sh`.
        Some(programme) if cfg!(target_os = "linux") && est_un_chargeur(&executable) => vec![executable.into(), programme],
        _ => vec![executable.into()],
    };
    let _ = COMMANDE.set(commande);
}

fn est_un_chargeur(executable: &Path) -> bool {
    executable.file_name().is_some_and(|nom| nom.as_encoded_bytes().starts_with(b"ld-"))
}

/// Pour les tests : leur propre programme ne sait pas faire d'aperçu. Sans cet appel, aucun n'est fait.
pub fn indiquer_executable(chemin: impl Into<OsString>) {
    let _ = COMMANDE.set(vec![chemin.into()]);
}

/// Faux dans un test qui n'a pas indiqué d'exécutable.
pub fn pret() -> bool {
    COMMANDE.get().is_some()
}

/// Ce qu'il y a à montrer, d'où que ça vienne.
pub enum Matiere {
    Chemin(PathBuf),
    Memoire(Arc<[u8]>),
}

impl Matiere {
    pub fn source(&self) -> Option<Box<dyn MediaSource>> {
        Some(match self {
            Self::Chemin(chemin) => Box::new(ouvrir_source(chemin).ok()?.0),
            Self::Memoire(octets) => Box::new(Cursor::new(octets.clone())),
        })
    }

    pub fn ouvrir(&self) -> Option<BufReader<Box<dyn MediaSource>>> {
        self.source().map(BufReader::new)
    }

    pub fn taille(&self) -> Option<u64> {
        self.source()?.byte_len()
    }

    /// Tout, ou rien au-delà de la limite.
    pub fn lire(&self, limite: u64) -> Option<Vec<u8>> {
        self.lire_le_debut(limite + 1).filter(|octets| octets.len() as u64 <= limite)
    }

    pub fn lire_le_debut(&self, longueur: u64) -> Option<Vec<u8>> {
        let mut octets = Vec::new();
        self.source()?.take(longueur).read_to_end(&mut octets).ok()?;
        Some(octets)
    }
}

/// Un aperçu en cours. L'abandonner tue le sous-processus.
pub struct Atelier {
    enfant: Child,
    entree: Option<ChildStdin>,
    sortie: Receiver<Vec<u8>>,
}

impl Atelier {
    /// `None` si le sous-processus ne peut pas être lancé.
    pub fn pour_un_contenu(nom: &str) -> Option<Self> {
        Self::ouvrir(COMMANDE.get()?, CONTENU, nom)
    }

    fn ouvrir(commande: &[OsString], suite: u8, nom: &str) -> Option<Self> {
        let (programme, options) = commande.split_first()?;
        let mut commande = Command::new(programme);
        commande.args(options).arg(ARGUMENT).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        // Son propre groupe, pour tuer aussi ce qu'il aurait lancé.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut commande, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut commande, windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        let mut enfant = commande.spawn().ok()?;
        let (dire, sortie) = channel();
        let tube = enfant.stdout.take();
        let entree = enfant.stdin.take();
        let mut atelier = Self { enfant, entree, sortie };
        let tube = tube?;
        std::thread::Builder::new()
            .spawn(move || {
                let mut octets = Vec::new();
                // Une sortie interrompue ou trop longue sera refusée à la relecture.
                let _ = tube.take(Vignette::TAILLE_MAX as u64 + 1).read_to_end(&mut octets);
                let _ = dire.send(octets);
            })
            .ok()?;
        let longueur = u16::try_from(nom.len()).ok()?;
        atelier.envoyer(&[&[suite], &longueur.to_le_bytes()[..], nom.as_bytes()].concat());
        Some(atelier)
    }

    /// Faux si le sous-processus n'écoute plus : inutile de continuer, et ce n'est pas une erreur.
    pub fn envoyer(&mut self, octets: &[u8]) -> bool {
        self.entree.as_mut().is_some_and(|entree| entree.write_all(octets).is_ok())
    }

    /// `None` si c'est annulé. Un aperçu raté ou trop long donne `RIEN`.
    pub fn attendre(self, annule: &dyn Fn() -> bool) -> Option<Vignette> {
        self.attendre_au_plus(DELAI, annule)
    }

    fn attendre_au_plus(self, delai: Duration, annule: &dyn Fn() -> bool) -> Option<Vignette> {
        Some(self.recevoir(delai, annule)?.and_then(|octets| Vignette::relire(&octets)).unwrap_or(Vignette::RIEN))
    }

    /// `None` si c'est annulé, `Some(None)` si rien n'est venu à temps.
    fn recevoir(mut self, delai: Duration, annule: &dyn Fn() -> bool) -> Option<Option<Vec<u8>>> {
        self.entree = None;
        let limite = Instant::now() + delai;
        while !annule() {
            match self.sortie.recv_timeout(PAS) {
                Ok(octets) => return Some(Some(octets)),
                Err(RecvTimeoutError::Timeout) if Instant::now() < limite => {}
                Err(_) => return Some(None),
            }
        }
        None
    }
}

impl Drop for Atelier {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY : l'enfant n'a pas encore été attendu, donc son numéro, qui est aussi celui de son groupe, est toujours à lui.
        unsafe {
            libc::kill(-(self.enfant.id() as libc::pid_t), libc::SIGKILL)
        };
        let _ = self.enfant.kill();
        let _ = self.enfant.wait();
    }
}

/// Depuis l'original, que le sous-processus lit lui-même : une vidéo de 4 Go n'est jamais lue en entier.
/// `None` si c'est annulé ou si le sous-processus n'a pas pu être lancé : il faudra réessayer.
pub fn fabriquer(chemin: &Path, nom: &str, annule: &dyn Fn() -> bool) -> Option<Vignette> {
    let commande = COMMANDE.get()?;
    if classer(nom).1 == Recette::Aucune {
        return Some(Vignette::RIEN);
    }
    let mut atelier = Atelier::ouvrir(commande, CHEMIN, nom)?;
    atelier.envoyer(std::path::absolute(chemin).ok()?.as_os_str().as_encoded_bytes());
    atelier.attendre(annule)
}

/// Une image en grand, recomposée en JPEG par le sous-processus. Sinon ce qu'il en dit, à ne pas montrer sans vérifier.
pub fn agrandir(matiere: &Matiere, annule: &dyn Fn() -> bool) -> Result<Vec<u8>, Option<String>> {
    let suite = GRANDE | if matches!(matiere, Matiere::Chemin(_)) { CHEMIN } else { CONTENU };
    let mut atelier = COMMANDE.get().and_then(|commande| Atelier::ouvrir(commande, suite, "")).ok_or(None)?;
    match matiere {
        Matiere::Chemin(chemin) => atelier.envoyer(std::path::absolute(chemin).map_err(|_| None)?.as_os_str().as_encoded_bytes()),
        Matiere::Memoire(octets) => atelier.envoyer(octets),
    };
    let reponse = atelier.recevoir(DELAI_GRANDE, annule).flatten().and_then(|octets| Vignette::decoder(&octets)).ok_or(None)?;
    match reponse.corps {
        Corps::Image(jpeg) => Ok(jpeg),
        _ => Err(reponse.detail),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Un faux sous-processus, pour voir ce que l'appli fait des pires.
    fn script(corps: &str) -> (tempfile::TempDir, Vec<OsString>) {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("faux");
        std::fs::write(&chemin, format!("#!/bin/sh\n{corps}\n")).unwrap();
        std::fs::set_permissions(&chemin, std::fs::Permissions::from_mode(0o700)).unwrap();
        (dossier, vec!["/bin/sh".into(), chemin.into()])
    }

    fn vivant(pid: i32) -> bool {
        // SAFETY : le signal 0 ne fait que vérifier que le processus existe.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[test]
    fn un_sous_processus_qui_traine_est_tue_avec_sa_descendance() {
        let (dossier, commande) = script("sleep 60 & echo $! > \"$(dirname \"$0\")/petit\"\nwait");
        let atelier = Atelier::ouvrir(&commande, CONTENU, "x.png").unwrap();
        let enfant = atelier.enfant.id() as i32;
        let debut = Instant::now();
        assert_eq!(atelier.attendre_au_plus(Duration::from_millis(700), &|| false), Some(Vignette::RIEN));
        assert!((700..1500).contains(&debut.elapsed().as_millis()), "{:?}", debut.elapsed());
        let petit: i32 = std::fs::read_to_string(dossier.path().join("petit")).unwrap().trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!vivant(enfant) && !vivant(petit), "il reste un processus");
    }

    #[test]
    fn annuler_tue_tout_de_suite() {
        let (_dossier, commande) = script("exec sleep 60");
        let atelier = Atelier::ouvrir(&commande, CONTENU, "x.png").unwrap();
        let enfant = atelier.enfant.id() as i32;
        let debut = Instant::now();
        assert_eq!(atelier.attendre(&|| debut.elapsed() > Duration::from_millis(50)), None);
        assert!(debut.elapsed() < Duration::from_millis(500) && !vivant(enfant));
    }

    #[test]
    fn une_sortie_absurde_ne_donne_rien() {
        for corps in ["exit 3", "kill -9 $$", "echo bonjour", "head -c 50000000 /dev/zero", "yes", "printf '\\001\\000\\004\\000\\000\\000abcd'", "exec 1>&-; sleep 0.2"] {
            let (_dossier, commande) = script(corps);
            let mut atelier = Atelier::ouvrir(&commande, CONTENU, "x.png").unwrap();
            // Plus que la place d'un tube : écrire à un sous-processus déjà parti échoue sans bruit.
            atelier.envoyer(&vec![7; 1 << 20]);
            assert_eq!(atelier.attendre(&|| false), Some(Vignette::RIEN), "{corps}");
        }
        assert!(Atelier::ouvrir(&["/nulle/part".into()], CONTENU, "x.png").is_none());
    }

    #[test]
    fn le_chargeur_de_linux_se_reconnait() {
        for (chemin, attendu) in [("/usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2", true), ("/lib/ld-2.31.so", true), ("/media/cle/APARTE/aparte-linux-x64", false)] {
            assert_eq!(est_un_chargeur(Path::new(chemin)), attendu);
        }
    }
}
