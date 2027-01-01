//! Ajoute l'icône et la fiche de version à l'exécutable Windows.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=ressources/windows.rc");
    println!("cargo:rerun-if-changed=ressources/aparte.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let objet = format!("{}/windows.o", std::env::var("OUT_DIR").unwrap());
    let statut = Command::new("x86_64-w64-mingw32-windres")
        .args(["ressources/windows.rc", "-O", "coff", "-o", &objet])
        .status()
        .expect("windres introuvable : brew install mingw-w64");
    assert!(statut.success(), "windres a échoué");
    println!("cargo:rustc-link-arg-bins={objet}");
}
