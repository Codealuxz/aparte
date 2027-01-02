//! Ce que le sous-processus s'interdit avant d'ouvrir un fichier inconnu.

use std::path::Path;

/// Une image de 16 000 px de côté passe, une bombe non.
#[cfg(unix)]
const MEMOIRE_MAX: u64 = 3 * 1024 * 1024 * 1024;

pub fn armer() {
    crate::emplacement::interdire_vidage_memoire();
    // Un plantage laisserait un rapport sur l'ordinateur, parfois une fenêtre à l'écran : le sous-processus part sans bruit.
    std::panic::set_hook(Box::new(|_| partir(ECHEC)));
    #[cfg(unix)]
    unix::armer();
    #[cfg(windows)]
    windows::armer();
}

/// À appeler une fois la demande lue, et avant d'ouvrir `fichier`, le seul que le sous-processus aura le droit de lire.
/// Seul le Mac sait le faire simplement : ailleurs, les décodeurs sont presque tous en Rust.
pub fn enfermer(fichier: Option<&Path>) {
    #[cfg(target_os = "macos")]
    if mac::enfermer(fichier).is_none() {
        partir(ECHEC);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = fichier;
}

pub const ECHEC: i32 = 1;

/// Sans rien ranger : un décodeur tourne peut-être encore dans un autre fil.
pub fn partir(code: i32) -> ! {
    #[cfg(unix)]
    // SAFETY : `_exit` ne fait que terminer le processus.
    unsafe {
        libc::_exit(code)
    }
    #[cfg(windows)]
    windows::partir(code)
}

/// Linux refuse lui-même la mémoire en trop, et Windows s'en passe. Sur Mac, la limite du système ne s'applique pas.
pub fn trop_gourmand() -> bool {
    #[cfg(target_os = "macos")]
    {
        // SAFETY : la structure est faite d'entiers, et l'appel la remplit.
        let usage = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            libc::getrusage(libc::RUSAGE_SELF, &raw mut usage);
            usage
        };
        usage.ru_maxrss as u64 > MEMOIRE_MAX
    }
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg(unix)]
mod unix {
    use libc::c_int;

    extern "C" fn partir(_: c_int) {
        super::partir(super::ECHEC);
    }

    pub fn armer() {
        // SAFETY : `partir` n'appelle que `_exit`, permis depuis un signal. SA_ONSTACK : une pile pleine ne peut plus rien empiler.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = partir as extern "C" fn(c_int) as libc::sighandler_t;
            action.sa_flags = libc::SA_ONSTACK;
            for signal in [libc::SIGABRT, libc::SIGBUS, libc::SIGFPE, libc::SIGILL, libc::SIGSEGV, libc::SIGTRAP, libc::SIGSYS] {
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
        #[cfg(target_os = "linux")]
        limiter_la_memoire();
    }

    #[cfg(target_os = "linux")]
    fn limiter_la_memoire() {
        let limite = libc::rlimit { rlim_cur: super::MEMOIRE_MAX as _, rlim_max: super::MEMOIRE_MAX as _ };
        // SAFETY : la structure est valide pendant tout l'appel.
        unsafe { libc::setrlimit(libc::RLIMIT_AS, &limite) };
    }
}

/// Le bac à sable d'Apple. Obsolète sur le papier, mais c'est ce dont se servent encore les navigateurs.
#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{CStr, CString};
    use std::os::fd::AsRawFd;
    use std::path::Path;

    use crate::fichiers::ouvrir_source;

    /// Ni réseau, ni écriture, ni autre programme, ni presse-papiers, ni trousseau, ni fichiers personnels. Lancer une appli ou envoyer
    /// un ordre au Finder passerait par un service du système, qui lui n'est pas enfermé.
    const INTERDITS: &str = r#"(version 1)(allow default)
(deny network*)
(deny file-write*)
(deny process-fork)
(deny process-exec*)
(deny signal)
(allow signal (target self))
(deny lsopen)
(deny appleevent-send)
(deny job-creation)
(deny mach-lookup
  (global-name "com.apple.pasteboard.1")
  (global-name "com.apple.SecurityServer")
  (global-name "com.apple.securityd.xpc")
  (global-name "com.apple.windowserver.active")
  (global-name "com.apple.nsurlsessiond")
  (global-name-prefix "com.apple.metadata.mds")
  (global-name-prefix "com.apple.cfprefsd"))
(deny file-read-data file-read-xattr
  (subpath "/Users")
  (subpath "/Volumes")
  (subpath "/private/tmp")
  (subpath "/private/var/folders"))
"#;

    /// `None` si le système refuse : mieux vaut pas d'aperçu qu'un décodeur en liberté.
    pub fn enfermer(fichier: Option<&Path>) -> Option<()> {
        unsafe extern "C" {
            fn sandbox_init(profil: *const libc::c_char, options: u64, erreur: *mut *mut libc::c_char) -> libc::c_int;
        }
        let mut profil = INTERDITS.to_owned();
        if let Some(fichier) = fichier {
            profil += &format!("(allow file-read-data file-read-xattr (literal \"{}\"))", vrai_chemin(fichier)?.replace('\\', "\\\\").replace('"', "\\\""));
        }
        let profil = CString::new(profil).ok()?;
        let mut erreur = std::ptr::null_mut();
        // SAFETY : le profil est une chaîne terminée par un zéro, et le message d'erreur n'est pas lu.
        (unsafe { sandbox_init(profil.as_ptr(), 0, &mut erreur) } == 0).then_some(())
    }

    /// Le chemin que le système donne lui-même au fichier, sans lien ni autre écriture des accents : le bac à sable compare celui-là.
    fn vrai_chemin(fichier: &Path) -> Option<String> {
        let (ouvert, _) = ouvrir_source(fichier).ok()?;
        let mut chemin = [0u8; libc::PATH_MAX as usize];
        // SAFETY : F_GETPATH écrit au plus PATH_MAX octets, zéro final compris.
        let fait = unsafe { libc::fcntl(ouvert.as_raw_fd(), libc::F_GETPATH, chemin.as_mut_ptr()) };
        (fait == 0).then(|| CStr::from_bytes_until_nul(&chemin).ok()?.to_str().ok().map(str::to_owned))?
    }
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX, SetErrorMode, SetUnhandledExceptionFilter};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

    unsafe extern "system" fn sortir(_: *const EXCEPTION_POINTERS) -> i32 {
        partir(super::ECHEC)
    }

    pub fn armer() {
        // SAFETY : deux réglages du processus, et `sortir` ne fait que le terminer.
        unsafe {
            SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
            SetUnhandledExceptionFilter(Some(sortir));
        }
    }

    pub fn partir(code: i32) -> ! {
        // SAFETY : la poignée renvoyée désigne toujours le processus en cours.
        unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
        std::process::abort()
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::process::Command;

    /// Lancé à part par le test suivant : une fois enfermé, un processus ne peut plus faire marche arrière.
    #[test]
    #[ignore = "s'enferme pour de bon"]
    fn une_fois_enferme() {
        let dossier = std::path::PathBuf::from(std::env::var_os("APARTE_ENFERME").unwrap());
        let (permis, voisin) = (dossier.join("à lire \"ici\" \\.txt"), dossier.join("voisin.txt"));
        let parent = std::os::unix::process::parent_id() as i32;
        // SAFETY : SIGWINCH dit seulement que la fenêtre a changé de taille : personne n'en meurt.
        let peut_signaler = || unsafe { libc::kill(parent, libc::SIGWINCH) == 0 };
        assert!(peut_signaler() && std::fs::read(&voisin).is_ok());
        let ecoute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let joignable = |service: &std::ffi::CStr| {
            unsafe extern "C" {
                static bootstrap_port: libc::mach_port_t;
                fn bootstrap_look_up(depart: libc::mach_port_t, nom: *const libc::c_char, trouve: *mut libc::mach_port_t) -> libc::c_int;
            }
            let mut trouve = 0;
            // SAFETY : le nom finit par un zéro, et la réponse s'écrit dans une variable qui vit pendant tout l'appel.
            unsafe { bootstrap_look_up(bootstrap_port, service.as_ptr(), &mut trouve) == 0 }
        };
        // Ces services téléchargent, indexent ou retiennent pour un autre programme : ils feraient sortir ce que le décodeur a lu.
        let relais = [c"com.apple.nsurlsessiond", c"com.apple.metadata.mds", c"com.apple.cfprefsd.daemon", c"com.apple.cfprefsd.agent"];
        assert!(relais.iter().any(|service| joignable(service)), "aucun de ces services n'existe : l'essai ne prouve rien");
        super::enfermer(Some(&permis));
        for service in relais {
            assert!(!joignable(service), "{service:?} répond encore");
        }

        assert_eq!(std::fs::read(&permis).unwrap(), b"oui", "le fichier demandé ne se lit plus");
        assert!(std::fs::read(&voisin).is_err(), "le voisin se lit");
        assert!(std::fs::read_dir(std::env::var_os("HOME").unwrap()).is_err(), "le dossier personnel se liste");
        assert!(std::fs::write(&permis, b"non").is_err() && std::fs::write("/private/tmp/aparte-essai", b"non").is_err(), "il écrit");
        assert!(std::net::TcpStream::connect(ecoute.local_addr().unwrap()).is_err(), "il a le réseau");
        assert!(Command::new("/usr/bin/true").status().is_err(), "il lance un programme");
        assert!(!peut_signaler(), "il peut tuer l'appli");
        // SAFETY : l'enfant, s'il naît malgré tout, s'arrête aussitôt.
        unsafe {
            let enfant = libc::fork();
            if enfant == 0 {
                libc::_exit(0);
            }
            assert!(enfant < 0, "il se dédouble");
        }
    }

    #[test]
    fn le_bac_a_sable_ne_laisse_lire_que_le_fichier_demande() {
        let dossier = tempfile::tempdir().unwrap();
        std::fs::write(dossier.path().join("à lire \"ici\" \\.txt"), b"oui").unwrap();
        std::fs::write(dossier.path().join("voisin.txt"), b"secret").unwrap();
        let sortie = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "vignette::isolement::tests::une_fois_enferme", "--ignored", "--nocapture", "--test-threads=1"])
            .env("APARTE_ENFERME", dossier.path())
            .output()
            .unwrap();
        let texte = String::from_utf8_lossy(&sortie.stdout) + String::from_utf8_lossy(&sortie.stderr);
        assert!(sortie.status.success() && texte.contains("1 passed"), "{texte}");
    }
}
