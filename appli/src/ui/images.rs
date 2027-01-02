//! Choisir une image : la glisser, la coller, ou la prendre dans un dossier.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use eframe::egui::{
    self, ColorImage, CursorIcon, ImageData, Key, Modal, Painter, Rect, Role, Sense, TextureHandle, TextureOptions, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use super::entree::en_fond;
use super::explorateur::{Cherche, Choix, Explorateur, LIGNE};
use super::matrice::{brasser, peindre_octet};
use super::panneaux::Suite;
use super::theme::*;
use crate::photo::{Photo, Source, preparer};

/// Une image à l'écran. Elle ne passe à la carte graphique que lorsqu'elle est peinte : fenêtre cachée, egui garde tout ce
/// qu'on lui confie, même retiré ensuite, et un membre pourrait remplir la mémoire à coups d'images.
#[derive(Clone)]
pub struct Vue {
    etat: Rc<RefCell<Etat>>,
    taille: Vec2,
}

enum Etat {
    Pixels(Arc<ColorImage>),
    Texture(TextureHandle),
}

impl Vue {
    pub fn new(pixels: impl Into<Arc<ColorImage>>) -> Self {
        let pixels = pixels.into();
        let taille = vec2(pixels.width() as f32, pixels.height() as f32);
        Self { etat: Rc::new(RefCell::new(Etat::Pixels(pixels))), taille }
    }

    pub fn taille(&self) -> Vec2 {
        self.taille
    }

    pub fn texture(&self, ctx: &egui::Context) -> egui::TextureId {
        let mut etat = self.etat.borrow_mut();
        if let Etat::Pixels(pixels) = &*etat {
            *etat = Etat::Texture(ctx.load_texture("image", ImageData::Color(pixels.clone()), TextureOptions::LINEAR));
        }
        match &*etat {
            Etat::Texture(texture) => texture.id(),
            Etat::Pixels(_) => unreachable!("remplacés juste au-dessus"),
        }
    }

    /// La plus grande taille qui tient dans `place`, sans agrandir ni descendre sous de quoi cliquer.
    pub fn ajuster(&self, place: Vec2) -> Vec2 {
        let echelle = (place / self.taille).min_elem().min(1.0);
        (self.taille * echelle).max(Vec2::splat(28.0)).min(place)
    }

    /// `part` va de 0 (les octets chiffrés) à 1 (l'image) : elle se découvre case par case.
    pub fn peindre(&self, peintre: &Painter, rect: Rect, part: f32, chiffre: &[u8]) {
        const CASE: f32 = 16.0;
        if part > 0.0 {
            peintre.image(self.texture(peintre.ctx()), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        if part >= 1.0 {
            return;
        }
        let peintre = peintre.with_clip_rect(rect.intersect(peintre.clip_rect()));
        let (colonnes, rangees) = ((rect.width() / CASE).ceil() as usize, (rect.height() / CASE).ceil() as usize);
        for rang in 0..colonnes * rangees {
            let tirage = brasser(rang as u64 * 7919 + 13);
            let case = Rect::from_min_size(rect.min + vec2((rang % colonnes) as f32, (rang / colonnes) as f32) * CASE, Vec2::splat(CASE));
            if f32::from(tirage) < part * 256.0 || !peintre.clip_rect().intersects(case) {
                continue;
            }
            peintre.rect_filled(case, 0.0, NOIR);
            peindre_octet(&peintre, case.center(), 15.0, if chiffre.is_empty() { tirage } else { chiffre[rang % chiffre.len()] }, GRIS);
        }
    }
}

/// L'image en grand. Un clic ou Échap la referme.
pub fn agrandir(ui: &Ui, vue: &Vue, lisible: bool) -> Suite {
    let ecran = ui.ctx().content_rect().size();
    let fenetre = Modal::new(egui::Id::unique("image-agrandie"))
        .backdrop_color(egui::Color32::from_black_alpha(225))
        .frame(egui::Frame::NONE.stroke(trait_net(ui.ctx(), TRAIT)))
        .show(ui.ctx(), |ui| {
            let (rect, reponse) = ui.allocate_exact_size(vue.ajuster(ecran - vec2(48.0, 96.0)), Sense::click());
            vue.peindre(ui.painter(), rect, if lisible { 1.0 } else { 0.0 }, &[]);
            reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Close the image"));
            reponse.on_hover_cursor(CursorIcon::ZoomOut).clicked()
        });
    if fenetre.inner || fenetre.should_close() { Suite::Fermer } else { Suite::Rester }
}

pub struct Images {
    explorateur: Explorateur,
    preparation: Option<Receiver<Result<Photo, String>>>,
    prete: Option<(Photo, Vue)>,
    erreur: Option<String>,
}

impl Images {
    pub fn new(ui: &Ui, cle: &Path) -> Self {
        Self { explorateur: Explorateur::new(ui, cle, Cherche::Image), preparation: None, prete: None, erreur: None }
    }

    pub fn preparer(&mut self, ui: &Ui, source: Source) {
        self.erreur = None;
        self.prete = None;
        self.preparation = Some(en_fond(ui, move || preparer(source)));
    }

    fn relever(&mut self) {
        if let Some(resultat) = self.preparation.as_ref().and_then(|p| p.try_recv().ok()) {
            self.preparation = None;
            match resultat {
                Ok(photo) => {
                    let vue = Vue::new(photo.pixels.clone());
                    self.prete = Some((photo, vue));
                }
                Err(erreur) => self.erreur = Some(erreur),
            }
        }
    }

    pub fn montrer(&mut self, ui: &mut Ui, destinataires: usize, lisible: bool) -> Suite {
        self.relever();
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        if self.prete.is_some() {
            return self.relire(ui, destinataires, lisible);
        }
        let raccourci = if cfg!(target_os = "macos") { "Cmd+V" } else { "Ctrl+V" };
        paragraphe(ui, &format!("Drop an image on the window, paste it with {raccourci}, or pick it here."), GRIS);
        if self.preparation.is_some() {
            paragraphe(ui, "Getting the image ready.", BLANC);
            return Suite::Rester;
        }
        if let Some(erreur) = &self.erreur {
            avertissement(ui, erreur, ROUGE);
        }
        match self.explorateur.montrer(ui, |ui| (ui.ctx().content_rect().height() - 440.0).clamp(LIGNE * 4.0, LIGNE * 8.0)) {
            Choix::Fichier(chemin) => self.preparer(ui, Source::Fichier(chemin)),
            Choix::Ailleurs => self.erreur = None,
            Choix::Aucun => {}
        }
        Suite::Rester
    }

    /// Un dernier regard avant l'envoi : une image partie ne se rattrape pas.
    fn relire(&mut self, ui: &mut Ui, destinataires: usize, lisible: bool) -> Suite {
        let Some((photo, vue)) = &self.prete else { return Suite::Rester };
        let place = vec2(ui.available_width(), (ui.ctx().content_rect().height() - 400.0).clamp(120.0, 320.0));
        let (cadre, reponse) = ui.allocate_exact_size(place, Sense::hover());
        ui.painter().rect_stroke(cadre, 0.0, trait_net(ui.ctx(), TRAIT), egui::StrokeKind::Inside);
        vue.peindre(ui.painter(), Rect::from_center_size(cadre.center(), vue.ajuster(place - Vec2::splat(2.0))), if lisible { 1.0 } else { 0.0 }, &photo.jpeg);
        reponse.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Image preview"));
        let [largeur, hauteur] = photo.pixels.resolution();
        paragraphe(ui, &format!("{largeur} × {hauteur}, {} KB. Location, date and device have been removed.", photo.jpeg.len().div_ceil(1024)), GRIS);
        if destinataires == 0 {
            paragraphe(ui, "No one is here to receive it.", GRIS);
        }
        let (mut envoyer, mut changer) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            envoyer = Bouton::new("Send image", Genre::Principal).actif(destinataires > 0).montrer(ui).clicked() || ui.input(|i| i.key_pressed(Key::Enter));
            changer = Bouton::new("Pick another image", Genre::Discret).encadre().montrer(ui).clicked();
        });
        if changer {
            self.prete = None;
        } else if envoyer && destinataires > 0 && let Some((photo, _)) = self.prete.take() {
            return Suite::Image(photo);
        }
        Suite::Rester
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_image_jamais_peinte_ne_va_pas_a_la_carte_graphique() {
        let ctx = egui::Context::default();
        let textures = || ctx.tex_manager().read().num_allocated();
        let avant = textures();
        let vues: Vec<_> = (0..40).map(|_| Vue::new(ColorImage::from_rgb([2, 1], &[9; 6]))).collect();
        assert_eq!(textures(), avant, "recevoir une image suffit à occuper la carte graphique");
        vues[0].texture(&ctx);
        vues[0].clone().texture(&ctx);
        assert_eq!(textures(), avant + 1);
        drop(vues);
        assert_eq!(textures(), avant);
    }
}
