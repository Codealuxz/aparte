//! Trouve la clé : le coffre vit à côté de l'appli, quel que soit le système.

use std::path::{Path, PathBuf};
use std::time::Duration;

pub const NOM_COFFRE: &str = "coffre.aparte";

const INTERVALLE_SURVEILLANCE: Duration = Duration::from_millis(600);
/// Une lecture peut échouer une fois au réveil d'une clé lente : on attend la confirmation.
const ABSENCES_AVANT_FERMETURE: u32 = 2;

/// Dossier qui contient l'appli. Sur Mac, l'exécutable est trois niveaux sous `aparte.app`.
pub fn dossier_de(executable: &Path) -> Option<PathBuf> {
    executable
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
        .unwrap_or(executable)
        .parent()
        .map(Path::to_owned)
}

/// macOS lance parfois une copie isolée d'une appli téléchargée : elle ne voit plus la clé.
pub fn copie_isolee(executable: &Path) -> bool {
    executable.components().any(|c| c.as_os_str() == "AppTranslocation")
}

/// Après un plantage, le système peut écrire toute la mémoire de l'appli sur l'ordinateur, clés et messages compris.
pub fn interdire_vidage_memoire() {
    #[cfg(unix)]
    {
        let aucun = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY : la structure est valide pendant tout l'appel, et un refus laisse simplement le réglage du système.
        unsafe { libc::setrlimit(libc::RLIMIT_CORE, &aucun) };
        // Un autre programme de la même session lirait sinon la mémoire de l'appli sans rien demander. macOS l'interdit déjà.
        #[cfg(target_os = "linux")]
        // SAFETY : un simple réglage du processus.
        unsafe {
            libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0)
        };
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode};
        // SAFETY : un réglage du processus : le rapport d'erreurs de Windows enregistrerait un bout de sa mémoire.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    }
}

/// Ferme l'appli dès que le coffre disparaît, donc dès que la clé est retirée.
pub fn fermer_si_retiree(coffre: PathBuf) {
    #[cfg(unix)]
    secours::armer();
    std::thread::spawn(move || {
        // Pendant une mise à jour du format, le coffre attend un instant sous cet autre nom.
        let noms = [coffre.with_extension("nouveau"), coffre];
        let mut absences = 0;
        loop {
            std::thread::sleep(INTERVALLE_SURVEILLANCE);
            absences = if noms.iter().any(|nom| nom.metadata().is_ok()) { 0 } else { absences + 1 };
            if absences >= ABSENCES_AVANT_FERMETURE {
                std::process::exit(0);
            }
        }
    });
}

/// L'appli est lue sur la clé au fur et à mesure : une fois la clé partie, son propre code ne peut plus tourner et la
/// fenêtre resterait figée avec la discussion affichée. C'est donc `_exit`, qui vit dans le système, qui ferme.
#[cfg(unix)]
mod secours {
    pub fn armer() {
        let sortir = libc::_exit as unsafe extern "C" fn(libc::c_int) -> !;
        // SAFETY : `_exit` est utilisable depuis un signal, et prend un entier comme tout gestionnaire.
        unsafe { libc::signal(libc::SIGBUS, sortir as *const () as libc::sighandler_t) };
        #[cfg(target_os = "macos")]
        surveiller_volume();
    }

    /// macOS prévient quand le volume d'un fichier ouvert disparaît, sans passer par le code de l'appli.
    #[cfg(target_os = "macos")]
    fn surveiller_volume() {
        use std::ffi::{CString, c_ulong, c_void};
        use std::os::unix::ffi::OsStringExt;

        const DISPATCH_VNODE_REVOKE: c_ulong = 0x40;
        unsafe extern "C" {
            static _dispatch_source_type_vnode: c_void;
            fn dispatch_get_global_queue(priorite: isize, options: usize) -> *mut c_void;
            fn dispatch_source_create(genre: *const c_void, fichier: usize, masque: c_ulong, file: *mut c_void) -> *mut c_void;
            fn dispatch_source_set_event_handler_f(source: *mut c_void, action: unsafe extern "C" fn(*mut c_void));
            fn dispatch_resume(source: *mut c_void);
        }

        let Some(chemin) = std::env::current_exe().ok().and_then(|e| CString::new(e.into_os_string().into_vec()).ok()) else { return };
        // SAFETY : la source et le fichier restent ouverts jusqu'à la fin. `_exit` reçoit le contexte, nul, comme code de sortie.
        unsafe {
            // O_EVTONLY : surveiller sans empêcher d'éjecter la clé.
            let fichier = libc::open(chemin.as_ptr(), libc::O_EVTONLY);
            if fichier < 0 {
                return;
            }
            let source = dispatch_source_create(&raw const _dispatch_source_type_vnode, fichier as usize, DISPATCH_VNODE_REVOKE, dispatch_get_global_queue(0, 0));
            if source.is_null() {
                return;
            }
            let sortir = std::mem::transmute::<unsafe extern "C" fn(libc::c_int) -> !, unsafe extern "C" fn(*mut c_void)>(libc::_exit);
            dispatch_source_set_event_handler_f(source, sortir);
            dispatch_resume(source);
        }
    }
}
