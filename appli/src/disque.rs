//! La place qui reste sur la clé.

use std::path::Path;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_vrai_dossier_a_de_la_place_et_un_faux_ne_dit_rien() {
        assert!(libre(&std::env::temp_dir()).is_some_and(|octets| octets > 0));
        assert_eq!(libre(Path::new("/nulle/part/ici")), None);
    }
}
