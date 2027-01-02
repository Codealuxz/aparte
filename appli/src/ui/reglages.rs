//! L'onglet « Settings » : une section à la fois, et un petit dessin par réglage pour le comprendre sans le lire.

use std::time::Instant;

use eframe::egui::emath::GuiRounding;
use eframe::egui::{
    self, Align2, CursorIcon, Frame, Margin, Painter, Rect, Role, ScrollArea, Sense, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use zeroize::Zeroize;

use super::annonce::fenetre_possible;
use super::cadre::{self, Onglet, arrivee, depuis, ligne_menu};
use super::entree::{CODE_FACILE, champ_vide};
use super::matrice::{brasser, peindre_octet};
use super::panneaux::{Suite, bouton_copier_adresse, carte_adresse};
use super::theme::*;
use crate::coffre::{CODE_MIN, Coffre, code_trop_facile};
use crate::pseudo::{PSEUDO_MAX, choisir_pseudo, nettoyer_pseudo};
use crate::salon::{RELAIS_MAX, RELAIS_PAR_DEFAUT, verifier_relais};
use crate::son::{self, FORMES, NIVEAUX, SONS};

const LARGEUR: f32 = 760.0;
const APERCU: Vec2 = vec2(148.0, 84.0);
const AIDE_NOTIFICATION: &str = "Only while you're in another window. The message stays scrambled until your mouse moves over it.";
const AIDE_WAYLAND: &str = "Your desktop doesn't let an app place a window in a corner, so aparte's icon asks for your attention instead.";
const AIDE_CAPTURES: &str = if cfg!(windows) {
    "Windows shows black instead, including in its screen history."
} else if cfg!(target_os = "macos") {
    "aparte asks macOS to, but recent versions let some apps get around it."
} else {
    "Has no effect on most Linux desktops."
};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Section {
    #[default]
    Profil,
    ViePrivee,
    Notifications,
    Code,
    APropos,
}

const SECTIONS: [(Section, &str); 5] = [
    (Section::Profil, "Profile"),
    (Section::ViePrivee, "Privacy"),
    (Section::Notifications, "Notifications"),
    (Section::Code, "Passcode"),
    (Section::APropos, "About"),
];

impl Section {
    fn icone(self) -> egui::ImageSource<'static> {
        match self {
            Self::Profil => icone::utilisateur(),
            Self::ViePrivee => icone::bouclier(),
            Self::Notifications => icone::cloche(),
            Self::Code => icone::cle(),
            Self::APropos => icone::info(),
        }
    }
}

#[derive(Default)]
pub struct Reglages {
    section: Section,
    pseudo: String,
    relais: String,
    ancien: String,
    nouveau: String,
    confirmation: String,
    adresse_copiee_a: Option<Instant>,
    note: Option<Result<&'static str, String>>,
    /// Le son qu'on vient d'essayer, et quand.
    essai: Option<(usize, f64)>,
}

impl Drop for Reglages {
    fn drop(&mut self) {
        for secret in [&mut self.ancien, &mut self.nouveau, &mut self.confirmation] {
            secret.zeroize();
        }
    }
}

impl Reglages {
    pub fn new(coffre: &Coffre) -> Self {
        let mut reglages = Self::default();
        reglages.reprendre(coffre);
        reglages
    }

    /// Tout redevient comme à l'ouverture, sauf la section où on était.
    pub fn reprendre(&mut self, coffre: &Coffre) {
        let section = self.section;
        *self = Self::default();
        self.section = section;
        for champ in [&mut self.ancien, &mut self.nouveau, &mut self.confirmation] {
            *champ = champ_vide();
        }
        self.pseudo.clone_from(&coffre.contenu.pseudo);
        self.relais.clone_from(&coffre.contenu.relais);
    }

    fn ouvrir(&mut self, rang: usize) {
        self.section = SECTIONS[rang].0;
        self.note = None;
    }

    pub fn menu(&mut self, ui: &mut Ui) {
        ui.add_space(14.0);
        for (rang, (section, nom)) in SECTIONS.iter().enumerate() {
            if ligne_menu(ui, section.icone(), nom, *section == self.section, "") {
                self.ouvrir(rang);
            }
        }
    }

    pub fn rangee(&mut self, ui: &mut Ui) {
        let liste = SECTIONS.map(|(section, nom)| Onglet { nom: nom.into(), icone: Some(section.icone()), ..Default::default() });
        let ouverte = SECTIONS.iter().position(|(section, _)| *section == self.section).unwrap_or(0);
        if let Some(rang) = cadre::rangee(ui, "sections", &liste, ouverte) {
            self.ouvrir(rang);
        }
    }

    pub fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        let nom = SECTIONS.iter().find(|(section, _)| *section == self.section).map_or("", |(_, nom)| nom);
        cadre::entete(ui, |ui, rect| {
            ecrire_ligne(ui, rect.left_center(), Align2::LEFT_CENTER, nom, gras(19.0), BLANC, rect.width());
        });
        let marge = if ui.available_width() < cadre::LARGEUR_ETROITE { 14 } else { 22 };
        let zone = ScrollArea::vertical().id_salt(("reglages", nom)).auto_shrink(false);
        zone.show(ui, |ui| {
            Frame::NONE.inner_margin(Margin { left: marge, right: marge, top: 20, bottom: 26 }).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(LARGEUR));
                ui.multiply_opacity(arrivee(ui.ctx(), egui::Id::unique(("section", nom)), 0.0, 0.24));
                ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
                let suite = match self.section {
                    Section::Profil => self.profil(ui, coffre),
                    Section::ViePrivee => self.vie_privee(ui, coffre),
                    Section::Notifications => self.notifications(ui, coffre),
                    Section::Code => self.code(ui, coffre),
                    Section::APropos => self.a_propos(ui, coffre),
                };
                // Ailleurs que là, la note est déjà à côté de ce dont elle parle.
                if !matches!(self.section, Section::Profil | Section::APropos) {
                    self.dire(ui);
                }
                suite
            })
            .inner
        })
        .inner
    }

    fn dire(&self, ui: &mut Ui) {
        match &self.note {
            Some(Ok(message)) => paragraphe(ui, message, BLANC),
            Some(Err(message)) => avertissement(ui, message, ROUGE),
            None => {}
        }
    }

    fn profil(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        let change = nettoyer_pseudo(&self.pseudo).filter(|p| *p != coffre.contenu.pseudo);
        let (ecrit, demande) = a_enregistrer(ui, Champ { libelle: "Name", max: PSEUDO_MAX, ..Default::default() }, &mut self.pseudo, change.is_some());
        if ecrit {
            self.note = None;
        }
        let mut suite = Suite::Rester;
        if let (Some(nouveau), true) = (change, demande) {
            self.note = Some(match choisir_pseudo(&nouveau) {
                Err(erreur) => Err(erreur.into()),
                Ok(_) => {
                    let ancien = std::mem::replace(&mut coffre.contenu.pseudo, nouveau);
                    match coffre.enregistrer() {
                        Ok(()) => {
                            self.pseudo.clone_from(&coffre.contenu.pseudo);
                            suite = Suite::Pseudo;
                            Ok("Name changed.")
                        }
                        Err(erreur) => {
                            coffre.contenu.pseudo = ancien;
                            Err(erreur.to_string())
                        }
                    }
                }
            });
        }
        self.dire(ui);
        ui.add_space(18.0);
        titre(ui, "Your address", 15.0);
        paragraphe(ui, "Public, like a Bitcoin address. Others compare it to be sure it's really you.", GRIS);
        ui.add_space(4.0);
        carte_adresse(ui, &coffre.contenu.cle_publique, BLANC);
        ui.add_space(6.0);
        bouton_copier_adresse(ui, &coffre.contenu.cle_publique, Genre::Discret, &mut self.adresse_copiee_a);
        suite
    }

    fn vie_privee(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        let regles = |coffre: &Coffre| {
            let c = &coffre.contenu;
            (c.brouiller_en_arriere_plan, c.captures_permises, c.animations_reduites, c.frappe)
        };
        let avant = regles(coffre);
        let contenu = &mut coffre.contenu;
        let mut refuser = !contenu.captures_permises;
        carte(ui, 0, &mut refuser, "Block screenshots", AIDE_CAPTURES, 1.6, dessiner_capture);
        contenu.captures_permises = !refuser;
        carte(ui, 1, &mut contenu.brouiller_en_arriere_plan, "Scramble messages in the background", "They turn into random bytes as soon as you switch to another window.", 0.25, dessiner_brouillage);
        carte(ui, 2, &mut contenu.frappe, "Show when I'm typing", "Others see “is typing” next to your name, never what you write.", 0.35, dessiner_frappe);
        carte(ui, 3, &mut contenu.animations_reduites, "Reduce motion", "Messages and pages show up right away, without animation.", 1.5, dessiner_mouvement);
        if avant != regles(coffre) {
            refuser_captures(ui.ctx(), refuser);
            reduire_animations(ui.ctx(), coffre.contenu.animations_reduites);
            self.note = coffre.enregistrer().err().map(|e| Err(e.to_string()));
        }
        Suite::Rester
    }

    fn notifications(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        let avant = (coffre.contenu.son, coffre.contenu.notification, coffre.contenu.sonnerie.clone());
        let contenu = &mut coffre.contenu;
        let mut rang = son::rang(&contenu.sonnerie);
        carte(ui, 0, &mut contenu.notification, "Notify in the top right corner", if fenetre_possible() { AIDE_NOTIFICATION } else { AIDE_WAYLAND }, 1.0, dessiner_annonce);
        carte(ui, 1, &mut contenu.son, "Play a sound", "When a message or an image comes in, in every group.", 0.2, |ui, rect, temps, actif| {
            let joue = if actif { (temps % 1.4) / 0.5 } else { 9.0 };
            let pas = rect.width() * 0.8 / NIVEAUX as f32;
            for (i, niveau) in FORMES[rang].iter().enumerate() {
                let passe = i as f32 / (NIVEAUX as f32) < joue && joue < 1.3;
                let centre = pos2(rect.left() + rect.width() * 0.1 + (i as f32 + 0.5) * pas, rect.center().y);
                barre(ui.painter(), centre, pas * 0.6, niveau * rect.height() * 0.32, if !actif { TRAIT } else if passe { BLANC } else { GRIS });
            }
        });
        ui.add_space(16.0);
        titre(ui, "Sound", 15.0);
        paragraphe(ui, "Click one to hear it and use it.", GRIS);
        if let Some(choisi) = self.choisir_son(ui, rang) {
            rang = choisi;
            contenu.sonnerie = SONS[rang].cle.into();
            contenu.son = true;
            son::jouer(&contenu.sonnerie);
            self.essai = Some((rang, ui.input(|i| i.time)));
        }
        if avant != (coffre.contenu.son, coffre.contenu.notification, coffre.contenu.sonnerie.clone()) {
            self.note = coffre.enregistrer().err().map(|e| Err(e.to_string()));
        }
        Suite::Rester
    }

    fn choisir_son(&mut self, ui: &mut Ui, choisi: usize) -> Option<usize> {
        const ECART: f32 = 8.0;
        const HAUTEUR: f32 = 54.0;
        let colonnes = if ui.available_width() < 480.0 { 1 } else { 2 };
        let largeur = (ui.available_width() - ECART * (colonnes - 1) as f32) / colonnes as f32;
        let hauteur = SONS.len().div_ceil(colonnes) as f32 * (HAUTEUR + ECART) - ECART;
        let (zone, _) = ui.allocate_exact_size(vec2(ui.available_width(), hauteur), Sense::hover());
        let temps = ui.input(|i| i.time);
        let mut clic = None;
        for (rang, son) in SONS.iter().enumerate() {
            let coin = zone.min + vec2((rang % colonnes) as f32 * (largeur + ECART), (rang / colonnes) as f32 * (HAUTEUR + ECART));
            let rect = Rect::from_min_size(coin, vec2(largeur, HAUTEUR));
            let reponse = ui.interact(rect, ui.scope_id().with(son.cle), Sense::click());
            let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
            let actif = rang == choisi;
            let bord = if actif { BLANC } else { TRAIT.lerp_to_gamma(GRIS, survol) };
            ui.painter().rect(rect, 0.0, if actif { ETEINT } else { NOIR }, trait_net(ui.ctx(), bord), StrokeKind::Inside);
            peindre_icone(ui, icone::lire(), pos2(rect.left() + 27.0, rect.center().y), ICONE, if actif { BLANC } else { GRIS.lerp_to_gamma(BLANC, survol) });
            ecrire_ligne(ui, pos2(rect.left() + 54.0, rect.center().y), Align2::LEFT_CENTER, son.nom, gras(14.0), BLANC, largeur - 168.0);
            let joue = match self.essai {
                Some((essaye, debut)) if essaye == rang => (temps - debut) as f32 / son.duree(),
                _ => 1.0,
            };
            if joue < 1.0 {
                ui.ctx().request_repaint();
            }
            for (i, niveau) in FORMES[rang].iter().enumerate() {
                let passe = actif && i as f32 / (NIVEAUX as f32) < joue;
                let centre = pos2(rect.right() - 104.0 + i as f32 * 3.0, rect.center().y);
                barre(ui.painter(), centre, 1.8, niveau * 11.0, if passe { BLANC } else { GRIS.gamma_multiply(0.7) });
            }
            reponse.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, actif, son.nom));
            if reponse.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                clic = Some(rang);
            }
        }
        clic
    }

    fn code(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        ui.set_max_width(ui.available_width().min(420.0));
        ui.spacing_mut().item_spacing.y = 16.0;
        let mut ecrit = false;
        for (libelle, valeur) in [("Current passcode", &mut self.ancien), ("New passcode", &mut self.nouveau), ("New passcode again", &mut self.confirmation)] {
            ecrit |= Champ { libelle, secret: true, ..Default::default() }.montrer(ui, valeur).changed();
        }
        if ecrit {
            self.note = None;
        }
        let rempli = ![&self.ancien, &self.nouveau, &self.confirmation].iter().any(|c| c.is_empty());
        if Bouton::new("Change passcode", Genre::Discret).avec(icone::cle()).encadre().actif(rempli).montrer(ui).clicked() {
            self.note = Some(self.changer_code(coffre));
        }
        if self.note.is_none() {
            paragraphe(ui, "There's no way to recover a forgotten passcode. Without it, nobody can open this drive, you included.", GRIS);
        }
        Suite::Rester
    }

    fn changer_code(&mut self, coffre: &mut Coffre) -> Result<&'static str, String> {
        if self.nouveau.chars().count() < CODE_MIN {
            return Err(format!("The new passcode needs at least {CODE_MIN} characters."));
        }
        if code_trop_facile(&self.nouveau) {
            return Err(CODE_FACILE.into());
        }
        if self.nouveau != self.confirmation {
            return Err("The two new passcodes don't match.".into());
        }
        if !coffre.code_correct(&self.ancien) {
            return Err("The current passcode is wrong.".into());
        }
        coffre.changer_code(&self.nouveau).map_err(|e| e.to_string())?;
        for champ in [&mut self.ancien, &mut self.nouveau, &mut self.confirmation] {
            champ.zeroize();
        }
        Ok("Passcode changed. Any copy of this drive made before still opens with the old one.")
    }

    fn a_propos(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        fiche_technique(ui, coffre);
        ui.add_space(18.0);
        titre(ui, "Relay for new chats", 15.0);
        paragraphe(ui, "The server your next invites and groups go through. It sees your IP address, never your messages. Chats you already have keep their own.", GRIS);
        ui.add_space(4.0);
        let change = self.relais.trim() != coffre.contenu.relais;
        let champ = Champ { libelle: "Relay server", indication: RELAIS_PAR_DEFAUT, max: RELAIS_MAX, ..Default::default() };
        let (ecrit, demande) = a_enregistrer(ui, champ, &mut self.relais, change);
        if ecrit {
            self.note = None;
        }
        if change && demande {
            self.note = Some(self.changer_relais(coffre));
        }
        self.dire(ui);
        Suite::Rester
    }

    /// Un champ vide remet le relais d'origine.
    fn changer_relais(&mut self, coffre: &mut Coffre) -> Result<&'static str, String> {
        let choisi = if self.relais.trim().is_empty() { RELAIS_PAR_DEFAUT } else { &self.relais };
        let ancien = std::mem::replace(&mut coffre.contenu.relais, verifier_relais(choisi)?);
        if let Err(erreur) = coffre.enregistrer() {
            coffre.contenu.relais = ancien;
            return Err(erreur.to_string());
        }
        self.relais.clone_from(&coffre.contenu.relais);
        Ok("Relay changed for your next chats.")
    }
}

/// Un champ et son bouton « Save ». Renvoie s'il vient de changer, et si on demande à l'enregistrer.
fn a_enregistrer(ui: &mut Ui, champ: Champ<'_>, valeur: &mut String, actif: bool) -> (bool, bool) {
    const BOUTON: Vec2 = vec2(104.0, 40.0);
    let (rang, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
    let place = Rect::from_min_max(rang.min, pos2(rang.right() - BOUTON.x - 14.0, rang.bottom()));
    let champ = ui.scope_builder(UiBuilder::new().max_rect(place), |ui| champ.montrer(ui, valeur)).inner;
    let place = Rect::from_min_max(rang.max - BOUTON, rang.max);
    let clic = ui.scope_builder(UiBuilder::new().max_rect(place), |ui| Bouton::new("Save", Genre::Discret).avec(icone::valider()).encadre().large().actif(actif).montrer(ui).clicked()).inner;
    (champ.changed(), clic || entree_pressee(ui, &champ))
}

fn fiche_technique(ui: &mut Ui, coffre: &Coffre) {
    let mut relais: Vec<&str> = coffre.contenu.groupes.iter().map(|g| g.relais.trim_start_matches("wss://").trim_start_matches("ws://")).collect();
    relais.sort_unstable();
    relais.dedup();
    let depot = env!("CARGO_PKG_REPOSITORY").trim_start_matches("https://");
    let espace = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
    let haut = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), haut, trait_net(ui.ctx(), TRAIT));
    for (nom, valeur) in [
        ("Version", env!("CARGO_PKG_VERSION")),
        ("Relay in use", relais.join(", ").as_str()),
        ("License", env!("CARGO_PKG_LICENSE")),
        ("Source code", depot),
        ("Sounds", "Aarni Koskela, Stefan Mertens, Vidsyn, Kenney (CC0)"),
    ] {
        const LIBELLE: f32 = 124.0;
        if valeur.is_empty() {
            continue;
        }
        let mut travail = egui::text::LayoutJob::simple(valeur.to_owned(), mono(14.0), BLANC, ui.available_width() - LIBELLE);
        travail.halign = egui::Align::RIGHT;
        let galley = ui.painter().layout_job(travail);
        let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), galley.size().y + 28.0), Sense::hover());
        ui.painter().hline(rect.x_range(), rect.bottom(), trait_net(ui.ctx(), TRAIT));
        ecrire_ligne(ui, rect.left_center(), Align2::LEFT_CENTER, nom, mono(14.0), GRIS, LIBELLE);
        ui.painter().galley(pos2(rect.right(), rect.center().y - galley.size().y / 2.0), galley, BLANC);
        reponse.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{nom}: {valeur}")));
    }
    ui.spacing_mut().item_spacing.y = espace;
}

/// Un réglage : son dessin, ce qu'il fait, et son interrupteur. Toute la carte se clique.
/// `repos` est l'instant du dessin montré quand la souris est ailleurs.
fn carte(ui: &mut Ui, rang: usize, actif: &mut bool, libelle: &str, aide: &str, repos: f32, dessin: impl FnOnce(&Ui, Rect, f32, bool)) {
    let largeur = ui.available_width();
    let etroit = largeur < 480.0;
    let apercu = if etroit { APERCU * 0.8 } else { APERCU };
    let place = if etroit { largeur - 24.0 } else { largeur - apercu.x - 30.0 - 18.0 - 40.0 - 18.0 };
    let titre = ui.painter().layout(libelle.to_owned(), gras(14.0), BLANC, place);
    let note = composer_aide(ui, aide, place);
    let texte = titre.size().y + 4.0 + note.size().y;
    let hauteur = if etroit { apercu.y + texte + 36.0 } else { (apercu.y + 24.0).max(texte + 28.0) };
    let (rect, reponse) = ui.allocate_exact_size(vec2(largeur, hauteur), Sense::click());
    if reponse.clicked() {
        *actif = !*actif;
    }
    reponse.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, *actif, libelle));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let survole = reponse.hovered() || reponse.has_focus();
    let survol = ui.ctx().animate_bool(reponse.id.with("survol"), survole);
    let allume = ui.ctx().animate_bool(reponse.id.with("allume"), *actif);
    let mut calque = ui.new_child(UiBuilder::new().max_rect(rect));
    calque.multiply_opacity(arrivee(ui.ctx(), reponse.id.with("arrivee"), rang as f32 * 0.04, 0.3));
    let peintre = calque.painter().clone();
    peintre.rect_stroke(rect, 0.0, trait_net(ui.ctx(), TRAIT.lerp_to_gamma(GRIS, survol)), StrokeKind::Inside);

    let cadre = Rect::from_min_size(rect.min + vec2(12.0, if etroit { 12.0 } else { (hauteur - apercu.y) / 2.0 }), apercu);
    let temps = if survole && ui.style().animation_time > 0.0 {
        ui.ctx().request_repaint();
        depuis(ui.ctx(), reponse.id.with("anime"))
    } else {
        repos
    };
    let mut dedans = calque.new_child(UiBuilder::new().max_rect(cadre));
    dedans.set_clip_rect(cadre.intersect(ui.clip_rect()));
    dedans.multiply_opacity(0.4 + 0.6 * allume);
    dessin(&dedans, cadre, temps, *actif);
    peintre.rect_stroke(cadre, 0.0, trait_net(ui.ctx(), TRAIT), StrokeKind::Inside);

    let coin = if etroit { pos2(rect.left() + 12.0, cadre.bottom() + 12.0) } else { pos2(cadre.right() + 18.0, rect.center().y - texte / 2.0) };
    let sous_titre = coin + vec2(0.0, titre.size().y + 4.0);
    peintre.galley(coin, titre, BLANC);
    peintre.galley(sous_titre, note, GRIS);
    let rail = if etroit { pos2(rect.right() - 52.0, cadre.top() + 6.0) } else { pos2(rect.right() - 58.0, rect.center().y - 10.0) };
    interrupteur(&calque, rail, allume, reponse.has_focus());
    reponse.on_hover_cursor(CursorIcon::PointingHand);
}

fn composer_aide(ui: &Ui, aide: &str, largeur: f32) -> std::sync::Arc<egui::Galley> {
    let format = egui::TextFormat { font_id: mono(13.0), color: GRIS, line_height: Some(18.5), ..Default::default() };
    let mut travail = egui::text::LayoutJob::single_section(aide.to_owned(), format);
    travail.wrap.max_width = largeur;
    ui.painter().layout_job(travail)
}

fn barre(peintre: &Painter, centre: egui::Pos2, largeur: f32, demi: f32, couleur: egui::Color32) {
    peintre.rect_filled(Rect::from_center_size(centre, vec2(largeur, demi.max(0.8) * 2.0)), 0.0, couleur);
}

/// Les dessins sont posés sur une grille de 148 × 84, puis mis à la taille de leur cadre.
struct Grille(Rect);

impl Grille {
    fn echelle(&self) -> f32 {
        self.0.width() / APERCU.x
    }
    fn place(&self, x: f32, y: f32) -> egui::Pos2 {
        self.0.min + vec2(x, y) * self.echelle()
    }
    fn cadre(&self, x: f32, y: f32, largeur: f32, hauteur: f32) -> Rect {
        Rect::from_min_size(self.place(x, y), vec2(largeur, hauteur) * self.echelle())
    }
}

fn dessiner_capture(ui: &Ui, rect: Rect, temps: f32, actif: bool) {
    let peintre = ui.painter();
    let grille = Grille(rect);
    let fenetre = grille.cadre(34.0, 12.0, 80.0, 60.0);
    let phase = temps % 2.4;
    peintre.rect_stroke(fenetre, 0.0, trait_net(peintre.ctx(), GRIS), StrokeKind::Inside);
    if !actif || phase <= 1.0 {
        for (rang, largeur) in [40.0, 58.0, 34.0].into_iter().enumerate() {
            peintre.rect_filled(grille.cadre(43.0, 24.0 + rang as f32 * 14.0, largeur, 5.0), 0.0, if rang == 0 { BLANC } else { GRIS });
        }
        return;
    }
    // L'éclair de la capture, puis ce qu'elle a pris : rien.
    let eclair = (1.0 - (phase - 1.0) * 5.0).clamp(0.0, 1.0);
    let (centre, demi) = (grille.place(74.0, 42.0), 14.0 * grille.echelle());
    peindre_icone(ui, icone::appareil(), centre, demi * 2.0, BLANC);
    barrer(ui, centre, cote_icone(ui.ctx(), demi * 2.0));
    peintre.rect_filled(fenetre, 0.0, BLANC.gamma_multiply(eclair));
}

/// Une barre en escalier, sur la même grille que l'icône qu'elle raye.
fn barrer(ui: &Ui, centre: egui::Pos2, cote: f32) {
    let case = cote / 24.0;
    let coin = (centre - Vec2::splat(cote / 2.0)).round_to_pixels(ui.pixels_per_point());
    for (epaisseur, couleur) in [(6.0, NOIR), (2.0, BLANC)] {
        for marche in 2..22 {
            let place = coin + vec2((marche as f32 - epaisseur / 2.0 + 0.5).floor(), marche as f32) * case;
            ui.painter().rect_filled(Rect::from_min_size(place, vec2(epaisseur, 1.0) * case), 0.0, couleur);
        }
    }
}

fn dessiner_brouillage(ui: &Ui, rect: Rect, temps: f32, actif: bool) {
    let peintre = ui.painter();
    let grille = Grille(rect);
    let part = if actif { ((temps * 1.6).sin() * 2.5 + 0.5).clamp(0.0, 1.0) } else { 0.0 };
    let police = mono(11.0 * grille.echelle());
    for (ligne, texte) in ["See you at the", "lock, north side", "after 22:00"].into_iter().enumerate() {
        for (colonne, lettre) in texte.chars().enumerate() {
            let centre = grille.place(24.0 + colonne as f32 * 6.7, 24.0 + ligne as f32 * 18.0);
            let graine = (colonne * 7 + ligne * 5) as u64;
            if (graine % 17) as f32 / 17.0 < part {
                peindre_octet(peintre, centre, 11.0 * grille.echelle(), brasser(graine * 131 + (temps * 9.0) as u64), GRIS);
            } else {
                peintre.text(centre, Align2::CENTER_CENTER, lettre, police.clone(), BLANC);
            }
        }
    }
}

fn dessiner_frappe(ui: &Ui, rect: Rect, temps: f32, actif: bool) {
    let peintre = ui.painter();
    let grille = Grille(rect);
    let (texte, points) = if actif { (GRIS, BLANC) } else { (TRAIT, TRAIT) };
    let ecrit = peintre.text(grille.place(14.0, 42.0), Align2::LEFT_CENTER, "Zina is typing", mono(11.0 * grille.echelle()), texte);
    for rang in 0..3 {
        let saut = if actif { (temps * 6.0 - rang as f32 * 0.8).sin().max(0.0) * 5.0 } else { 0.0 };
        peintre.circle_filled(pos2(ecrit.right() + (9.0 + rang as f32 * 7.0) * grille.echelle(), ecrit.center().y - saut * grille.echelle()), 2.4 * grille.echelle(), points);
    }
}

fn dessiner_mouvement(ui: &Ui, rect: Rect, temps: f32, actif: bool) {
    let peintre = ui.painter();
    let grille = Grille(rect);
    let part = if actif { 1.0 } else { adoucir((temps % 1.8) / 0.7) };
    for (rang, (largeur, couleur)) in [(84.0, BLANC), (62.0, GRIS), (74.0, TRAIT)].into_iter().enumerate() {
        peintre.rect_filled(grille.cadre(24.0, 23.0 + rang as f32 * 16.0 + (1.0 - part) * 14.0, largeur, 6.0), 0.0, couleur.gamma_multiply(part));
    }
}

fn dessiner_annonce(ui: &Ui, rect: Rect, temps: f32, actif: bool) {
    let peintre = ui.painter();
    let grille = Grille(rect);
    let ecran = grille.cadre(12.0, 9.0, 124.0, 66.0);
    peintre.rect_stroke(ecran, 0.0, trait_net(peintre.ctx(), TRAIT), StrokeKind::Inside);
    peintre.rect_filled(grille.cadre(13.0, 10.0, 122.0, 7.0), 0.0, ETEINT);
    if !actif {
        return;
    }
    let part = adoucir((temps % 3.0) / 0.35);
    let x = 72.0 + (1.0 - part) * 64.0;
    let peintre = peintre.with_clip_rect(ecran.shrink(1.0).intersect(peintre.clip_rect()));
    peintre.rect(grille.cadre(x, 22.0, 58.0, 26.0), 0.0, NOIR, trait_net(peintre.ctx(), BLANC), StrokeKind::Inside);
    peintre.rect_filled(grille.cadre(x + 6.0, 28.0, 20.0, 3.5), 0.0, BLANC);
    for colonne in 0..8 {
        peindre_octet(&peintre, grille.place(x + 9.0 + colonne as f32 * 5.6, 39.0), 8.0 * grille.echelle(), brasser(colonne * 131 + (temps * 8.0) as u64), GRIS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chaque_section_a_son_nom() {
        assert_eq!(SECTIONS[0].0, Section::default());
        for (rang, (section, nom)) in SECTIONS.iter().enumerate() {
            assert!(!nom.is_empty());
            assert!(SECTIONS[..rang].iter().all(|(autre, _)| autre != section));
        }
    }
}
