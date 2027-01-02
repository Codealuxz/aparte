#![cfg_attr(windows, windows_subsystem = "windows")]

use aparte::emplacement::{NOM_COFFRE, copie_isolee, dossier_de, interdire_vidage_memoire};
use aparte::ui::barre::INTEGREE;
use aparte::ui::{Appli, tenir_a_l_ecran};
use eframe::egui::{self, Vec2, vec2};

const TAILLE: Vec2 = vec2(980.0, if INTEGREE { 640.0 } else { 720.0 });

fn main() -> eframe::Result {
    aparte::vignette::servir_si_demande();
    interdire_vidage_memoire();
    aparte::son::activer();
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
            .with_decorations(!INTEGREE)
            .with_inner_size(TAILLE)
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
            tenir_a_l_ecran(ctx, TAILLE);
            Ok(Box::new(match executable.as_deref().map(|e| (copie_isolee(e), dossier_de(e))) {
                Ok((false, Some(dossier))) => Appli::new(ctx, dossier.join(NOM_COFFRE), true),
                Ok((true, _)) => Appli::bloquee(
                    ctx,
                    "macOS isolated the app",
                    "It was downloaded, so macOS is running a copy that can't see your drive. Quit it, drag aparte.app onto the drive with Finder, then open it from there.".into(),
                ),
                _ => Appli::bloquee(ctx, "Drive not found", "Can't tell where the app was opened from. Open it straight from the drive.".into()),
            }))
        }),
    )
}
