//! Le presse-papiers. Ce qu'aparte y dépose n'entre pas dans l'historique du système (Windows le garde et peut l'envoyer
//! en ligne), et s'efface au bout d'une minute, au verrouillage ou à la fermeture.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arboard::Clipboard;
use zeroize::Zeroizing;

const DUREE: Duration = Duration::from_secs(60);

/// Les tests copient à blanc : le presse-papiers de la machine reste à son propriétaire.
pub static A_BLANC: AtomicBool = AtomicBool::new(false);
static DEPOT: Mutex<Option<Zeroizing<String>>> = Mutex::new(None);

pub fn copier_un_moment(texte: String) -> bool {
    let texte = Zeroizing::new(texte);
    if A_BLANC.load(Ordering::Relaxed) {
        return true;
    }
    let Ok(mut presse) = Clipboard::new() else { return false };
    let depot = presse.set();
    #[cfg(target_os = "macos")]
    let depot = arboard::SetExtApple::exclude_from_history(depot);
    #[cfg(target_os = "linux")]
    let depot = arboard::SetExtLinux::exclude_from_history(depot);
    #[cfg(windows)]
    let depot = {
        use arboard::SetExtWindows;
        depot.exclude_from_monitoring().exclude_from_cloud().exclude_from_history()
    };
    if depot.text(texte.as_str()).is_err() {
        return false;
    }
    if let Ok(mut depose) = DEPOT.lock() {
        *depose = Some(texte.clone());
    }
    // Sous Linux, le texte n'existe que tant que `presse` vit : le fil le garde pendant toute la minute.
    std::thread::spawn(move || {
        std::thread::sleep(DUREE);
        effacer(&mut presse, &texte);
    });
    true
}

pub fn vider() {
    let Some(texte) = DEPOT.lock().ok().and_then(|mut depose| depose.take()) else { return };
    if let Ok(mut presse) = Clipboard::new() {
        effacer(&mut presse, &texte);
    }
}

/// Sauf si autre chose y a été copié entre-temps.
fn effacer(presse: &mut Clipboard, texte: &str) {
    if presse.get_text().is_ok_and(|actuel| actuel == texte) {
        let _ = presse.clear();
    }
}
