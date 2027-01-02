//! Ce qui touche à la clé elle-même : la place qui reste, et les fichiers qu'on y ouvre, remplace ou efface.

use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// En octets, ou rien si le système ne veut pas le dire.
#[cfg(unix)]
pub fn libre(dossier: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let chemin = std::ffi::CString::new(dossier.as_os_str().as_bytes()).ok()?;
    let mut infos = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY : le chemin se termine par un zéro, et `infos` n'est lu que si le système dit l'avoir rempli.
    let infos = unsafe { (libc::statvfs(chemin.as_ptr(), infos.as_mut_ptr()) == 0).then(|| infos.assume_init())? };
    #[allow(clippy::unnecessary_cast, reason = "ces champs n'ont pas la même taille sur Mac et sur Linux")]
    (infos.f_bavail as u64).checked_mul(infos.f_frsize as u64)
}

#[cfg(windows)]
pub fn libre(dossier: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let chemin: Vec<u16> = dossier.as_os_str().encode_wide().chain([0]).collect();
    let mut octets = 0;
    // SAFETY : le chemin se termine par un zéro, et les deux pointeurs nuls sont permis par la documentation.
    let fait = unsafe { GetDiskFreeSpaceExW(chemin.as_ptr(), &mut octets, std::ptr::null_mut(), std::ptr::null_mut()) };
    (fait != 0).then_some(octets)
}

/// Ouvre en lecture un fichier ordinaire. `None` pour tout le reste : un lien mènerait ailleurs, et un tube ferait attendre sans fin.
pub fn ouvrir_ordinaire(chemin: &Path) -> io::Result<Option<(File, Metadata)>> {
    if !fs::symlink_metadata(chemin)?.is_file() {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    // Le fichier a pu être remplacé depuis.
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let fichier = options.open(chemin)?;
    let infos = fichier.metadata()?;
    Ok(infos.is_file().then_some((fichier, infos)))
}

/// Le contenu d'un fichier ordinaire d'au plus `limite` octets.
pub fn lire_borne(chemin: &Path, limite: u64) -> io::Result<Option<Vec<u8>>> {
    let Some((fichier, infos)) = ouvrir_ordinaire(chemin)?.filter(|(_, infos)| infos.len() <= limite) else { return Ok(None) };
    let mut octets = Vec::with_capacity(infos.len() as usize);
    fichier.take(limite + 1).read_to_end(&mut octets)?;
    Ok((octets.len() as u64 <= limite).then_some(octets))
}

/// Un fichier neuf, lisible par son seul propriétaire. Rien de ce qui porte déjà ce nom n'est suivi ni réutilisé.
pub fn creer_prive(chemin: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(chemin)
}

/// Supprimer un fichier ne retire que son nom : ses octets restent lisibles sur la clé. Son début, qui porte le sel, est donc écrasé
/// d'abord. Une clé USB peut encore en garder une copie dans une puce que l'ordinateur ne voit pas.
pub fn effacer(chemin: &Path, debut: u64) -> io::Result<()> {
    if fs::symlink_metadata(chemin)?.is_file() {
        // Un fichier qui refuse l'écriture peut quand même se supprimer.
        let _ = ouvrir_pour_ecraser(chemin).and_then(|fichier| ecraser(fichier, debut));
    }
    fs::remove_file(chemin)
}

/// Met `nouveau` à la place de `arrivee`, puis écrase le début de l'ancien. Dans cet ordre : une clé arrachée garde l'un ou l'autre.
pub fn remplacer(nouveau: &Path, arrivee: &Path, debut: u64) -> io::Result<()> {
    let ancien = fs::symlink_metadata(arrivee).is_ok_and(|infos| infos.is_file()).then(|| ouvrir_pour_ecraser(arrivee).ok()).flatten();
    let Some(ancien) = ancien else { return fs::rename(nouveau, arrivee) };
    if fs::rename(nouveau, arrivee).is_ok() {
        // Le nom d'abord, pour de bon : une clé arrachée garderait sinon l'ancien nom sur un fichier déjà écrasé.
        fixer_dossier(arrivee);
        let _ = ecraser(ancien, debut);
        return Ok(());
    }
    // Sur une clé exFAT, Windows refuse de remplacer un fichier encore ouvert : l'ancien ne peut pas être écrasé.
    drop(ancien);
    fs::rename(nouveau, arrivee)
}

/// Une seule fenêtre à la fois sur une même clé : deux se supprimeraient leurs fichiers en cours. Le système le rend si l'appli plante.
pub struct Verrou(#[allow(dead_code, reason = "fermer le fichier rend le verrou")] Option<File>);

impl Verrou {
    const NOM: &str = ".aparte.verrou";
    /// Un travail annulé au verrouillage finit parfois juste après.
    const PATIENCE: Duration = Duration::from_secs(3);

    /// `None` si une autre fenêtre le tient. Une clé en lecture seule, ou qui ne connaît pas les verrous, ne bloque personne.
    pub fn prendre(dossier: &Path) -> Option<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).mode(0o600);
        }
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::attributes(&mut options, windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN);
        let Ok(fichier) = options.open(dossier.join(Self::NOM)) else { return Some(Self(None)) };
        let limite = Instant::now() + Self::PATIENCE;
        loop {
            match fichier.try_lock() {
                Ok(()) => return Some(Self(Some(fichier))),
                Err(TryLockError::Error(_)) => return Some(Self(None)),
                Err(TryLockError::WouldBlock) if Instant::now() > limite => return None,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

fn ouvrir_pour_ecraser(chemin: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    options.open(chemin)
}

fn ecraser(mut fichier: File, debut: u64) -> io::Result<()> {
    let longueur = fichier.metadata()?.len().min(debut);
    io::copy(&mut io::repeat(0).take(longueur), &mut fichier)?;
    synchroniser(&fichier)
}

/// Certains volumes, surtout en réseau, refusent la synchronisation complète de macOS mais acceptent l'ordinaire.
pub fn synchroniser(fichier: &File) -> io::Result<()> {
    let complete = fichier.sync_all();
    #[cfg(target_os = "macos")]
    if complete.is_err() {
        use std::os::fd::AsRawFd;
        // SAFETY : le fichier reste ouvert pendant tout l'appel.
        return if unsafe { libc::fsync(fichier.as_raw_fd()) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    }
    complete
}

/// Windows ne sait pas synchroniser un dossier, et certains systèmes de fichiers non plus : c'est une précaution de plus.
pub fn fixer_dossier(chemin: &Path) {
    if cfg!(unix) && let Some(dossier) = chemin.parent() {
        let _ = File::open(dossier).and_then(|d| synchroniser(&d));
    }
}

/// Le système se méfie d'un fichier venu d'Internet avant de l'ouvrir : cette marque ne doit pas se perdre en passant par la clé.
#[cfg(target_os = "macos")]
pub fn vient_d_internet(chemin: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(chemin) = std::ffi::CString::new(chemin.as_os_str().as_bytes()) else { return false };
    // SAFETY : les deux chaînes se terminent par un zéro, et une taille nulle demande seulement la longueur.
    unsafe { libc::getxattr(chemin.as_ptr(), QUARANTAINE.as_ptr(), std::ptr::null_mut(), 0, 0, libc::XATTR_NOFOLLOW) >= 0 }
}

#[cfg(target_os = "macos")]
pub fn marquer_internet(chemin: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(chemin) = std::ffi::CString::new(chemin.as_os_str().as_bytes()) else { return };
    let date = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let marque = format!("0081;{date:08x};aparte;");
    // SAFETY : les chaînes se terminent par un zéro, et la longueur donnée est celle de `marque`.
    unsafe { libc::setxattr(chemin.as_ptr(), QUARANTAINE.as_ptr(), marque.as_ptr().cast(), marque.len(), 0, libc::XATTR_NOFOLLOW) };
}

#[cfg(target_os = "macos")]
const QUARANTAINE: &std::ffi::CStr = c"com.apple.quarantine";

#[cfg(windows)]
pub fn vient_d_internet(chemin: &Path) -> bool {
    let mut marque = String::new();
    let lue = File::open(flux_de_zone(chemin)).and_then(|flux| flux.take(4096).read_to_string(&mut marque));
    lue.is_ok() && marque.lines().filter_map(|l| l.trim().strip_prefix("ZoneId=")).any(|zone| zone.trim().parse::<u32>().is_ok_and(|zone| zone >= 3))
}

#[cfg(windows)]
pub fn marquer_internet(chemin: &Path) {
    // Une clé exFAT ne sait pas porter cette marque.
    let _ = fs::write(flux_de_zone(chemin), "[ZoneTransfer]\r\nZoneId=3\r\n");
}

#[cfg(windows)]
fn flux_de_zone(chemin: &Path) -> std::path::PathBuf {
    let mut flux = chemin.as_os_str().to_owned();
    flux.push(":Zone.Identifier");
    flux.into()
}

/// Linux n'a pas de marque que tous les bureaux comprennent.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn vient_d_internet(_: &Path) -> bool {
    false
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn marquer_internet(_: &Path) {}

/// Un dossier remplacé par un lien ferait écrire, et nettoyer, n'importe où sur l'ordinateur.
pub fn est_detourne(dossier: &Path) -> bool {
    match fs::symlink_metadata(dossier) {
        Ok(infos) => !infos.is_dir(),
        Err(erreur) => erreur.kind() != ErrorKind::NotFound,
    }
}

/// Compte ce qui serait écrit, sans rien garder.
#[derive(Default)]
pub struct Compteur(pub usize);

impl Write for Compteur {
    fn write(&mut self, octets: &[u8]) -> io::Result<usize> {
        self.0 += octets.len();
        Ok(octets.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_verrou_ne_se_prend_qu_une_fois() {
        let dossier = tempfile::tempdir().unwrap();
        let premier = Verrou::prendre(dossier.path()).unwrap();
        assert!(premier.0.is_some(), "ce disque ne connaît pas les verrous");
        assert!(Verrou::prendre(dossier.path()).is_none());
        let rendre = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(premier);
        });
        assert!(Verrou::prendre(dossier.path()).is_some(), "il n'attend pas celui qui finit");
        rendre.join().unwrap();
        assert!(Verrou::prendre(Path::new("/nulle/part/ici")).is_some_and(|verrou| verrou.0.is_none()), "un dossier absent bloque l'appli");
    }

    #[test]
    fn un_vrai_dossier_a_de_la_place_et_un_faux_ne_dit_rien() {
        assert!(libre(&std::env::temp_dir()).is_some_and(|octets| octets > 0));
        assert_eq!(libre(Path::new("/nulle/part/ici")), None);
    }

    /// Une poignée gardée ouverte montre ce qui reste sur le disque après la disparition du nom.
    #[cfg(unix)]
    #[test]
    fn effacer_et_remplacer_ecrasent_le_debut() {
        use std::io::{Seek, SeekFrom};
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("secret");
        let reste = |mut poignee: File| {
            let mut octets = Vec::new();
            poignee.seek(SeekFrom::Start(0)).unwrap();
            poignee.read_to_end(&mut octets).unwrap();
            octets
        };
        fs::write(&chemin, [7; 100]).unwrap();
        let poignee = File::open(&chemin).unwrap();
        effacer(&chemin, 40).unwrap();
        assert!(!chemin.exists());
        assert_eq!(reste(poignee), [[0; 40].as_slice(), &[7; 60]].concat());

        fs::write(&chemin, [7; 30]).unwrap();
        let poignee = File::open(&chemin).unwrap();
        let nouveau = dossier.path().join("nouveau");
        fs::write(&nouveau, [9; 30]).unwrap();
        remplacer(&nouveau, &chemin, 4096).unwrap();
        assert_eq!((reste(poignee), fs::read(&chemin).unwrap()), (vec![0; 30], vec![9; 30]));
        assert!(!nouveau.exists());

        // Un lien se retire sans toucher à ce qu'il montre.
        let lien = dossier.path().join("lien");
        std::os::unix::fs::symlink(&chemin, &lien).unwrap();
        effacer(&lien, 40).unwrap();
        assert!(!lien.exists() && fs::read(&chemin).unwrap() == [9; 30]);
    }

    #[cfg(unix)]
    #[test]
    fn seul_un_fichier_ordinaire_et_court_se_lit() {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("vrai");
        fs::write(&chemin, [1; 10]).unwrap();
        assert_eq!(lire_borne(&chemin, 10).unwrap(), Some(vec![1; 10]));
        assert_eq!(lire_borne(&chemin, 9).unwrap(), None);
        let lien = dossier.path().join("lien");
        std::os::unix::fs::symlink(&chemin, &lien).unwrap();
        assert_eq!(lire_borne(&lien, 10).unwrap(), None);
        assert_eq!(lire_borne(Path::new("/dev/zero"), 10).unwrap(), None);
        assert_eq!(lire_borne(dossier.path(), 10).unwrap(), None);
        assert!(est_detourne(&lien) && est_detourne(&chemin) && !est_detourne(dossier.path()) && !est_detourne(&dossier.path().join("absent")));
    }
}
