pub mod accueil;
pub mod annonce;
pub mod barre;
pub mod billet;
pub mod cadre;
pub mod coffre_fort;
pub mod conversation;
pub mod ecran;
pub mod entree;
pub mod explorateur;
pub mod feu;
pub mod fil;
pub mod images;
pub mod matrice;
pub mod panneaux;
pub mod presse;
pub mod reglages;
pub mod theme;
pub mod vitrine;

use std::path::PathBuf;

use eframe::egui::{self, Vec2, ViewportCommand};

use conversation::{Conversation, Sortie};
use entree::{Creation, Deverrouillage};
use matrice::Matrice;

use crate::coffre::Coffre;

/// Sur un petit écran ou à forte échelle, le bas de la fenêtre passerait sous la barre des tâches, et la saisie avec.
pub fn tenir_a_l_ecran(ctx: &egui::Context, voulue: Vec2) {
    let Some(zone) = annonce::zone_utile(ctx) else { return };
    let taille = voulue.min(zone.size());
    if taille != voulue {
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(taille));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(zone.min + (zone.size() - taille) / 2.0));
    }
}

pub enum Ecran {
    /// Problème qui empêche de démarrer : titre, explication.
    Blocage(&'static str, String, Matrice),
    Creation(Box<Creation>),
    Deverrouillage(Box<Deverrouillage>),
    Conversation(Box<Conversation>),
}

pub struct Appli {
    coffre: PathBuf,
    surveiller: bool,
    pub ecran: Ecran,
}

impl Appli {
    /// `surveiller` ferme l'appli quand la clé est retirée.
    pub fn new(ctx: &egui::Context, coffre: PathBuf, surveiller: bool) -> Self {
        theme::installer(ctx);
        theme::refuser_captures(ctx, true);
        Coffre::recuperer(&coffre);
        let ecran = if coffre.exists() {
            Ecran::Deverrouillage(Box::new(Deverrouillage::new(coffre.clone(), None)))
        } else {
            Ecran::Creation(Box::new(Creation::new(coffre.clone())))
        };
        let appli = Self { coffre, surveiller, ecran };
        if matches!(appli.ecran, Ecran::Deverrouillage(_)) {
            appli.surveiller_cle();
        }
        appli
    }

    pub fn bloquee(ctx: &egui::Context, titre: &'static str, explication: String) -> Self {
        theme::installer(ctx);
        Self { coffre: PathBuf::new(), surveiller: false, ecran: Ecran::Blocage(titre, explication, Matrice::default()) }
    }

    fn verrouiller(&mut self, ctx: &egui::Context, raison: Option<String>) {
        self.changer(ctx, Ecran::Deverrouillage(Box::new(Deverrouillage::new(self.coffre.clone(), raison))));
    }

    fn changer(&mut self, ctx: &egui::Context, suivant: Ecran) {
        theme::oublier_tous_les_champs(ctx);
        presse::vider();
        theme::refuser_captures(ctx, !matches!(&suivant, Ecran::Conversation(c) if c.coffre.contenu.captures_permises));
        self.ecran = suivant;
        ctx.memory_mut(|memoire| memoire.stop_text_input());
        theme::liberer_images(ctx);
        ctx.request_repaint();
    }

    fn surveiller_cle(&self) {
        if self.surveiller {
            crate::emplacement::fermer_si_retiree(self.coffre.clone());
        }
    }
}

impl eframe::App for Appli {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Ecran::Conversation(conversation) = &mut self.ecran
            && let Sortie::Verrouiller(raison) = conversation.veiller(ctx)
        {
            self.verrouiller(ctx, raison);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::NOIR);
        barre::montrer(ui.ctx());
        let suivant = match &mut self.ecran {
            Ecran::Blocage(titre, explication, matrice) => {
                entree::bloquer(ui, matrice, titre, explication);
                None
            }
            Ecran::Creation(creation) => creation.montrer(ui).map(|coffre| {
                self.surveiller_cle();
                Ecran::Conversation(Box::new(Conversation::new(ui.ctx(), coffre)))
            }),
            Ecran::Deverrouillage(entree) => {
                entree.montrer(ui).map(|coffre| Ecran::Conversation(Box::new(Conversation::new(ui.ctx(), coffre))))
            }
            Ecran::Conversation(conversation) => match conversation.montrer(ui) {
                Sortie::Rester => None,
                Sortie::Verrouiller(raison) => return self.verrouiller(ui.ctx(), raison),
            },
        };
        if let Some(suivant) = suivant {
            self.changer(ui.ctx(), suivant);
        }
    }

    fn on_exit(&mut self) {
        crate::fichiers::arreter();
        presse::vider();
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        theme::NOIR.to_normalized_gamma_f32()
    }
}
