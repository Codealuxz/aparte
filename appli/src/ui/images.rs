//! Choisir une image : la glisser, la coller, ou la prendre dans un dossier. Le sélecteur du système garderait le nom
//! des fichiers ouverts dans l'historique de l'ordinateur, d'où cette liste maison.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use eframe::egui::{
    self, Align, Align2, ColorImage, CursorIcon, ImageData, Key, Layout, Modal, Painter, Rect, Role, ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Ui,
    Vec2, WidgetInfo, pos2, vec2,
};

use super::entree::en_fond;
use super::matrice::{brasser, peindre_octet};
use super::panneaux::Suite;
use super::theme::*;
use crate::photo::{Photo, Source, est_une_image, preparer};

const ENTREES_MAX: usize = 5000;
const LIGNE: f32 = 34.0;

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

    fn texture(&self, ctx: &egui::Context) -> egui::TextureId {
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
        .frame(egui::Frame::NONE.stroke(Stroke::new(1.0, TRAIT)))
        .show(ui.ctx(), |ui| {
            let (rect, reponse) = ui.allocate_exact_size(vue.ajuster(ecran - vec2(48.0, 96.0)), Sense::click());
            vue.peindre(ui.painter(), rect, if lisible { 1.0 } else { 0.0 }, &[]);
            reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Refermer l'image"));
            reponse.on_hover_cursor(CursorIcon::ZoomOut).clicked()
        });
    if fenetre.inner || fenetre.should_close() { Suite::Fermer } else { Suite::Rester }
}

struct Entree {
    nom: String,
    dossier: bool,
}

pub struct Images {
    cle: PathBuf,
    dossier: PathBuf,
    entrees: Result<Vec<Entree>, &'static str>,
    lecture: Option<Receiver<Result<Vec<Entree>, &'static str>>>,
    preparation: Option<Receiver<Result<Photo, String>>>,
    prete: Option<(Photo, Vue)>,
    erreur: Option<String>,
}

impl Images {
    /// `cle` est le dossier du coffre : on y cherche d'abord, une image posée là ne laisse rien sur l'ordinateur.
    pub fn new(ui: &Ui, cle: &Path) -> Self {
        let mut images = Self { cle: cle.to_owned(), dossier: PathBuf::new(), entrees: Ok(Vec::new()), lecture: None, preparation: None, prete: None, erreur: None };
        images.ouvrir(ui, cle.to_owned());
        images
    }

    fn ouvrir(&mut self, ui: &Ui, dossier: PathBuf) {
        self.erreur = None;
        self.dossier.clone_from(&dossier);
        // Au premier accès, macOS demande l'autorisation et bloque la lecture jusqu'à la réponse.
        self.lecture = Some(en_fond(ui, move || lister(&dossier)));
    }

    pub fn preparer(&mut self, ui: &Ui, source: Source) {
        self.erreur = None;
        self.prete = None;
        self.preparation = Some(en_fond(ui, move || preparer(source)));
    }

    fn relever(&mut self) {
        if let Some(entrees) = self.lecture.as_ref().and_then(|l| l.try_recv().ok()) {
            self.lecture = None;
            self.entrees = entrees;
        }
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
        paragraphe(ui, &format!("Glisse une image dans la fenêtre, colle-la avec {raccourci}, ou choisis-la ici."), GRIS);
        if self.preparation.is_some() {
            paragraphe(ui, "Préparation de l'image.", BLANC);
            return Suite::Rester;
        }
        if let Some(erreur) = &self.erreur {
            avertissement(ui, erreur, ROUGE);
        }
        let mut aller = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (nom, dossier) in raccourcis(&self.cle) {
                let genre = if self.dossier == dossier { Genre::Principal } else { Genre::Discret };
                if Bouton::new(nom, genre).encadre().montrer(ui).clicked() {
                    aller = Some(dossier);
                }
            }
        });
        let hauteur = (ui.ctx().content_rect().height() - 440.0).clamp(LIGNE * 4.0, LIGNE * 8.0);
        let choisi = ui.allocate_ui_with_layout(vec2(ui.available_width(), hauteur), Layout::top_down(Align::Min), |ui| self.liste(ui, hauteur)).inner;
        match choisi {
            Some(chemin) if est_une_image(&chemin) => self.preparer(ui, Source::Fichier(chemin)),
            Some(dossier) => aller = Some(dossier),
            None => {}
        }
        if let Some(dossier) = aller {
            self.ouvrir(ui, dossier);
        }
        Suite::Rester
    }

    fn liste(&self, ui: &mut Ui, hauteur: f32) -> Option<PathBuf> {
        ui.set_min_height(hauteur);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut choisi = None;
        let entrees = match (&self.lecture, &self.entrees) {
            (Some(_), _) => return dire(ui, "Lecture du dossier."),
            (None, Err(erreur)) => {
                avertissement(ui, erreur, ROUGE);
                &Vec::new()
            }
            (None, Ok(entrees)) => entrees,
        };
        if let Some(parent) = self.dossier.parent()
            && ligne(ui, icone::retour(), "Dossier parent", GRIS)
        {
            choisi = Some(parent.to_owned());
        }
        if entrees.is_empty() {
            return if self.entrees.is_ok() { dire(ui, "Aucune image dans ce dossier.").or(choisi) } else { choisi };
        }
        ScrollArea::vertical().id_salt(&self.dossier).auto_shrink(false).max_height(hauteur - LIGNE).show_rows(ui, LIGNE, entrees.len(), |ui, visibles| {
            for entree in &entrees[visibles] {
                let source = if entree.dossier { icone::dossier() } else { icone::image() };
                if ligne(ui, source, &entree.nom, BLANC) {
                    choisi = Some(self.dossier.join(&entree.nom));
                }
            }
        });
        choisi
    }

    /// Un dernier regard avant l'envoi : une image partie ne se rattrape pas.
    fn relire(&mut self, ui: &mut Ui, destinataires: usize, lisible: bool) -> Suite {
        let Some((photo, vue)) = &self.prete else { return Suite::Rester };
        let place = vec2(ui.available_width(), (ui.ctx().content_rect().height() - 400.0).clamp(120.0, 320.0));
        let (cadre, reponse) = ui.allocate_exact_size(place, Sense::hover());
        ui.painter().rect_stroke(cadre, 0.0, Stroke::new(1.0, TRAIT), egui::StrokeKind::Inside);
        vue.peindre(ui.painter(), Rect::from_center_size(cadre.center(), vue.ajuster(place - Vec2::splat(2.0))), if lisible { 1.0 } else { 0.0 }, &photo.jpeg);
        reponse.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Aperçu de l'image"));
        let [largeur, hauteur] = photo.pixels.resolution();
        paragraphe(ui, &format!("{largeur} × {hauteur}, {} Ko. Position, date et appareil ont été retirés.", photo.jpeg.len().div_ceil(1024)), GRIS);
        if destinataires == 0 {
            paragraphe(ui, "Personne n'est là pour la recevoir.", GRIS);
        }
        let (mut envoyer, mut changer) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            envoyer = Bouton::new("Envoyer l'image", Genre::Principal).actif(destinataires > 0).montrer(ui).clicked() || ui.input(|i| i.key_pressed(Key::Enter));
            changer = Bouton::new("Choisir une autre image", Genre::Discret).encadre().montrer(ui).clicked();
        });
        if changer {
            self.prete = None;
        } else if envoyer && destinataires > 0 && let Some((photo, _)) = self.prete.take() {
            return Suite::Image(photo);
        }
        Suite::Rester
    }
}

fn dire(ui: &mut Ui, texte: &str) -> Option<PathBuf> {
    ui.add_space(8.0);
    paragraphe(ui, texte, GRIS);
    None
}

fn ligne(ui: &mut Ui, source: egui::ImageSource<'static>, nom: &str, couleur: egui::Color32) -> bool {
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), LIGNE), Sense::click());
    let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
    ui.painter().rect_filled(rect, 0.0, NOIR.lerp_to_gamma(ETEINT, survol));
    peindre_icone(ui, source, pos2(rect.left() + 16.0, rect.center().y), 18.0, couleur);
    ecrire_ligne(ui, pos2(rect.left() + 36.0, rect.center().y), Align2::LEFT_CENTER, nom, mono(14.0), couleur, rect.width() - 46.0);
    reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, nom));
    reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn raccourcis(cle: &Path) -> Vec<(&'static str, PathBuf)> {
    // Sous Linux, ces dossiers portent leur nom traduit.
    const LIEUX: [(&str, &[&str]); 3] = [("Bureau", &["Desktop", "Bureau"]), ("Téléchargements", &["Downloads", "Téléchargements"]), ("Images", &["Pictures", "Images"])];
    let maison = std::env::home_dir().unwrap_or_default();
    let trouver = |noms: &[&str]| noms.iter().map(|nom| maison.join(nom)).find(|chemin| chemin.is_dir());
    std::iter::once(("Clé", cle.to_owned())).chain(LIEUX.iter().filter_map(|(libelle, noms)| Some((*libelle, trouver(noms)?)))).collect()
}

fn lister(dossier: &Path) -> Result<Vec<Entree>, &'static str> {
    let mut entrees: Vec<Entree> = std::fs::read_dir(dossier)
        .map_err(|_| "Impossible de lire ce dossier.")?
        .flatten()
        .filter_map(|entree| {
            let nom = entree.file_name().into_string().ok()?;
            let chemin = entree.path();
            let dossier = chemin.is_dir();
            let utile = if dossier { !nom.ends_with(".app") } else { est_une_image(&chemin) };
            (utile && !nom.starts_with(['.', '$'])).then_some(Entree { nom, dossier })
        })
        .take(ENTREES_MAX)
        .collect();
    entrees.sort_by_cached_key(|e| (!e.dossier, e.nom.to_lowercase()));
    Ok(entrees)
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
