#![cfg_attr(windows, windows_subsystem = "windows")]

use aparte::emplacement::{NOM_COFFRE, copie_isolee, dossier_de, interdire_vidage_memoire};
use aparte::ui::Appli;
use eframe::egui;

fn main() -> eframe::Result {
    interdire_vidage_memoire();
    // Sous Linux, le script de lancement donne le vrai chemin quand il doit passer par le chargeur du système.
    let executable = match std::env::var_os("APARTE_EXECUTABLE") {
        Some(chemin) if cfg!(target_os = "linux") => Ok(chemin.into()),
        _ => std::env::current_exe(),
    }
    .and_then(|chemin: std::path::PathBuf| chemin.canonicalize());
    let icone = eframe::icon_data::from_png_bytes(include_bytes!("../ressources/icone.png")).expect("icône intégrée valide");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("aparte")
            .with_app_id("aparte")
            .with_icon(icone)
            .with_inner_size([980.0, 720.0])
            .with_min_inner_size([360.0, 480.0])
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "aparte",
        options,
        Box::new(move |cc| {
            let ctx = &cc.egui_ctx;
            Ok(Box::new(match executable.as_deref().map(|e| (copie_isolee(e), dossier_de(e))) {
                Ok((false, Some(dossier))) => Appli::new(ctx, dossier.join(NOM_COFFRE), true),
                Ok((true, _)) => Appli::bloquee(
                    ctx,
                    "macOS a isolé l'appli",
                    "Elle a été téléchargée, donc macOS en lance une copie qui ne voit pas la clé. Ferme-la, glisse aparte.app sur la clé avec le Finder, puis relance-la depuis la clé.".into(),
                ),
                _ => Appli::bloquee(ctx, "Clé introuvable", "Impossible de savoir d'où l'appli a été lancée. Relance-la directement depuis la clé.".into()),
            }))
        }),
    )
}
