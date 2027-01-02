//! Une montre qui ne recule jamais et compte aussi la veille. `Instant`, lui, s'arrête quand le Mac ou Linux dort.

/// En millisecondes, depuis un moment fixe choisi par le système.
pub fn maintenant() -> i64 {
    #[cfg(unix)]
    {
        #[cfg(target_os = "macos")]
        const MONTRE: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;
        #[cfg(not(target_os = "macos"))]
        const MONTRE: libc::clockid_t = libc::CLOCK_BOOTTIME;
        let mut temps = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY : la structure est valide pendant tout l'appel. Ces deux montres existent sur tous les systèmes visés.
        unsafe { libc::clock_gettime(MONTRE, &mut temps) };
        #[allow(clippy::unnecessary_cast, reason = "ces champs n'ont pas la même taille partout")]
        return temps.tv_sec as i64 * 1000 + temps.tv_nsec as i64 / 1_000_000;
    }
    #[cfg(not(unix))]
    {
        use std::sync::LazyLock;
        use std::time::Instant;
        // Sous Windows, `Instant` compte déjà la veille.
        static DEPART: LazyLock<Instant> = LazyLock::new(Instant::now);
        DEPART.elapsed().as_millis() as i64
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn avance_au_bon_rythme() {
        let debut = super::maintenant();
        std::thread::sleep(std::time::Duration::from_millis(120));
        assert!((115..1000).contains(&(super::maintenant() - debut)));
    }
}
