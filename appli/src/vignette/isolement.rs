//! Ce que le sous-processus s'interdit avant d'ouvrir un fichier inconnu.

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
        #[cfg(target_os = "macos")]
        interdire_disque_et_reseau();
    }

    #[cfg(target_os = "linux")]
    fn limiter_la_memoire() {
        let limite = libc::rlimit { rlim_cur: super::MEMOIRE_MAX as _, rlim_max: super::MEMOIRE_MAX as _ };
        // SAFETY : la structure est valide pendant tout l'appel.
        unsafe { libc::setrlimit(libc::RLIMIT_AS, &limite) };
    }

    /// Les décodeurs d'Apple ne doivent laisser ni cache, ni fichier temporaire. Obsolète sur le papier, mais c'est ce
    /// dont se servent encore les navigateurs.
    #[cfg(target_os = "macos")]
    fn interdire_disque_et_reseau() {
        unsafe extern "C" {
            fn sandbox_init(profil: *const libc::c_char, options: u64, erreur: *mut *mut libc::c_char) -> c_int;
        }
        let mut erreur = std::ptr::null_mut();
        // SAFETY : le profil est une chaîne terminée par un zéro. Un refus laisse simplement les droits d'origine.
        unsafe { sandbox_init(c"(version 1)(allow default)(deny network*)(deny file-write*)".as_ptr(), 0, &mut erreur) };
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
