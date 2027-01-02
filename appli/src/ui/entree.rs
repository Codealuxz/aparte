//! Les deux écrans d'entrée : préparer une clé neuve, puis taper le code d'accès.
//! Une question à la fois, sous le grand écran à points.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Align2, Color32, Frame, Key, Margin, Rect, Response, RichText, Role, ScrollArea, Sense, Stroke, TextEdit, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use zeroize::{Zeroize, Zeroizing};

use super::barre::deplacer_fenetre;
use super::matrice::{Activite, Matrice, brasser, peindre_octet};
use super::theme::*;
use crate::coffre::{CODE_MIN, Coffre, Contenu, ErreurCoffre, Groupe, PREMIER_GROUPE, code_trop_facile, hasard};
use crate::pseudo::{choisir_pseudo, nettoyer_nom};
use crate::salon::{Invitation, verifier_relais};
use crate::session::nouvelle_identite;

pub const CODE_FACILE: &str = "Too easy to guess. Use several random words.";
pub const RELAIS_PAR_DEFAUT: &str = "wss://aparte.codealuxz.fr";
const DUREE_REFUS: f64 = 0.5;
const HAUTEUR_LIGNE: f32 = 36.0;
/// Un code déjà tapé s'affiche toujours avec ce nombre de cases, pour ne pas révéler sa longueur.
const CASES_FIGEES: usize = 12;

type Attente = Receiver<Result<Coffre, ErreurCoffre>>;

/// Fait un travail long sans figer la fenêtre.
pub fn en_fond<T: Send + 'static>(ui: &Ui, travail: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (emetteur, attente) = mpsc::channel();
    let ctx = ui.ctx().clone();
    std::thread::spawn(move || {
        // L'écran a pu être fermé pendant le calcul : le résultat est alors simplement jeté.
        let _ = emetteur.send(travail());
        ctx.request_repaint();
    });
    attente
}

/// L'écran à points prend la hauteur que les questions (`besoin`) lui laissent. Elles s'alignent sur le « r » du nom.
fn disposer(ui: &mut Ui, matrice: &mut Matrice, besoin: f32, activite: Activite, refus: f32, contenu: impl FnOnce(&mut Ui, &mut Matrice)) {
    let ecran = ui.max_rect();
    let haut = (ecran.height() - besoin).clamp(140.0, ecran.height() * 0.68);
    let points = Rect::from_min_size(ecran.min, vec2(ecran.width(), haut));
    deplacer_fenetre(ui, points);
    matrice.peindre(ui, points, activite, refus);
    let marge = Matrice::bord(ecran.width());
    let zone = Rect::from_min_max(pos2(ecran.left() + marge, ecran.top() + haut), pos2(ecran.right() - 4.0, ecran.bottom()));
    ui.scope_builder(UiBuilder::new().max_rect(zone), |ui| {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_width((ecran.width() - 2.0 * marge).min(720.0));
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(20.0);
            contenu(ui, matrice);
            ui.add_space(20.0);
        });
    });
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Etape {
    Pseudo,
    Code,
    Encore,
    Salon,
    Acces,
}

impl Etape {
    const TOUTES: [Self; 5] = [Self::Pseudo, Self::Code, Self::Encore, Self::Salon, Self::Acces];

    fn suivante(self) -> Option<Self> {
        Self::TOUTES.get(self as usize + 1).copied()
    }
}

pub struct Creation {
    chemin: PathBuf,
    etape: Etape,
    /// La ligne active doit prendre le clavier à la prochaine image.
    saisir: bool,
    pseudo: String,
    code: String,
    confirmation: String,
    mode: usize,
    invitation: String,
    relais: String,
    erreur: Option<String>,
    attente: Option<Attente>,
    matrice: Matrice,
}

impl Creation {
    pub fn new(chemin: PathBuf) -> Self {
        Self {
            chemin,
            etape: Etape::Pseudo,
            saisir: true,
            pseudo: String::new(),
            code: String::new(),
            confirmation: String::new(),
            mode: 0,
            invitation: String::new(),
            relais: RELAIS_PAR_DEFAUT.into(),
            erreur: None,
            attente: None,
            matrice: Matrice::default(),
        }
    }

    pub fn montrer(&mut self, ui: &mut Ui) -> Option<Coffre> {
        if let Some(resultat) = self.attente.as_ref().and_then(|a| a.try_recv().ok()) {
            self.attente = None;
            match resultat {
                Ok(coffre) => return Some(coffre),
                Err(erreur) => self.erreur = Some(erreur.to_string()),
            }
        }
        let occupe = self.attente.is_some();
        let activite = if occupe { Activite::Calcul } else { Activite::Calme };
        let mut matrice = std::mem::take(&mut self.matrice);
        disposer(ui, &mut matrice, 356.0, activite, 0.0, |ui, matrice| {
            let mut avancer = false;
            for etape in Etape::TOUTES {
                avancer |= self.ligne(ui, etape, occupe, matrice);
            }
            ui.add_space(12.0);
            match &self.erreur {
                Some(erreur) => avertissement(ui, erreur, ROUGE),
                None if occupe => paragraphe(ui, "Encrypting the drive.", GRIS),
                None => paragraphe(ui, &self.aide(), GRIS),
            }
            ui.add_space(14.0);
            let libelle = if self.etape == Etape::Acces { "Set up drive" } else { "Continue" };
            avancer |= Bouton::new(libelle, Genre::Principal).actif(!occupe).montrer(ui).clicked();
            if avancer && !occupe {
                self.avancer(ui);
            }
        });
        self.matrice = matrice;
        None
    }

    fn aide(&self) -> String {
        if self.etape == Etape::Acces && self.mode == 1 && let Ok(invitation) = Invitation::lire(&self.invitation) {
            return format!("This group goes through {}, picked by whoever invited you. That server will see your IP address, not your messages.", invitation.relais);
        }
        let aide = match self.etape {
            Etape::Pseudo => "New drive. Pick the name others will see.",
            Etape::Code => "At least 8 characters, ideally several random words. If you forget it, it can't be recovered.",
            Etape::Encore => "The same passcode, to be sure.",
            Etape::Salon => "Create a group, or join someone's. You can add more later.",
            Etape::Acces if self.mode == 0 => "The server that passes messages along. It can't read them.",
            Etape::Acces => "Paste the text that starts with “aparte-”.",
        };
        aide.to_owned()
    }

    /// Une ligne « nom, valeur ». Renvoie vrai quand on valide avec Entrée.
    fn ligne(&mut self, ui: &mut Ui, etape: Etape, occupe: bool, matrice: &mut Matrice) -> bool {
        let (court, complet) = match etape {
            Etape::Pseudo => ("name", "Name"),
            Etape::Code => ("passcode", "Passcode"),
            Etape::Encore => ("again", "Same passcode again"),
            Etape::Salon => ("group", "Group"),
            Etape::Acces if self.mode == 0 => ("relay", "Relay server"),
            Etape::Acces => ("invite", "Invite"),
        };
        let active = etape == self.etape && !occupe;
        let (rect, place) = poser_ligne(ui, court, active, etape <= self.etape);
        if !active {
            if etape > self.etape {
                return false;
            }
            match etape {
                Etape::Code | Etape::Encore => cases(ui, place, CASES_FIGEES, etape as u64, GRIS),
                _ => {
                    let valeur = match etape {
                        Etape::Pseudo => self.pseudo.trim(),
                        Etape::Salon => CHOIX[self.mode],
                        _ if self.mode == 0 => &self.relais,
                        _ => &self.invitation,
                    };
                    ecrire_ligne(ui, place.left_center(), Align2::LEFT_CENTER, valeur, mono(16.0), GRIS, place.width());
                }
            }
            if occupe {
                return false;
            }
            let reponse = ui.interact(rect, ui.scope_id().with(("revenir", etape as usize)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Edit: {complet}")));
            if reponse.hovered() || reponse.has_focus() {
                ecrire_ligne(ui, place.right_center(), Align2::RIGHT_CENTER, "edit", mono(13.0), BLANC, 90.0);
            }
            if reponse.clicked() {
                self.etape = etape;
                self.saisir = true;
                self.erreur = None;
            }
            return false;
        }

        let saisir = std::mem::take(&mut self.saisir);
        let reponse = match etape {
            Etape::Salon => {
                let avant = self.mode;
                let reponse = ui.scope_builder(UiBuilder::new().max_rect(place), |ui| alternative(ui, CHOIX, &mut self.mode)).inner;
                if reponse.has_focus() {
                    let (gauche, droite) = ui.input(|i| (i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight)));
                    self.mode = if gauche { 0 } else if droite { 1 } else { self.mode };
                }
                if self.mode != avant {
                    self.erreur = None;
                    matrice.frapper(ui.input(|i| i.time));
                }
                // Entrée confirme le choix affiché, même sans avoir touché aux boutons.
                let entree = !saisir && ui.input(|i| i.key_pressed(Key::Enter));
                return entree;
            }
            Etape::Code => champ_code(ui, place, &mut self.code, complet, true),
            Etape::Encore => champ_code(ui, place, &mut self.confirmation, complet, true),
            Etape::Pseudo => champ_ligne(ui, place, &mut self.pseudo, complet, 24),
            Etape::Acces if self.mode == 0 => champ_ligne(ui, place, &mut self.relais, complet, 200),
            Etape::Acces => champ_ligne(ui, place, &mut self.invitation, complet, 1200),
        };
        if saisir || ui.memory(|m| m.focused().is_none()) && !ui.input(|i| i.key_pressed(Key::Enter)) {
            reponse.request_focus();
        }
        if reponse.changed() {
            self.erreur = None;
            matrice.frapper(ui.input(|i| i.time));
        }
        entree_pressee(ui, &reponse)
    }

    fn avancer(&mut self, ui: &Ui) {
        self.saisir = true;
        self.erreur = self.probleme();
        if self.erreur.is_some() {
            return;
        }
        match self.etape.suivante() {
            Some(suivante) => self.etape = suivante,
            None => self.preparer(ui),
        }
    }

    fn probleme(&self) -> Option<String> {
        match self.etape {
            Etape::Pseudo => choisir_pseudo(&self.pseudo).err().map(Into::into),
            Etape::Code => {
                let longueur = self.code.chars().count();
                if longueur < CODE_MIN {
                    return Some(format!("Too short: {longueur} of {CODE_MIN} characters."));
                }
                code_trop_facile(&self.code).then(|| CODE_FACILE.into())
            }
            Etape::Encore => (self.code != self.confirmation).then(|| "The two passcodes don't match.".into()),
            Etape::Salon => None,
            Etape::Acces if self.mode == 0 => verifier_relais(&self.relais).err().map(Into::into),
            Etape::Acces => Invitation::lire(&self.invitation).err().map(Into::into),
        }
    }

    fn preparer(&mut self, ui: &Ui) {
        // Une ligne déjà validée a pu être modifiée depuis : tout est relu avant d'écrire sur la clé.
        for etape in Etape::TOUTES {
            self.etape = etape;
            self.erreur = self.probleme();
            if self.erreur.is_some() {
                return;
            }
        }
        let groupe = if self.mode == 0 {
            match (verifier_relais(&self.relais), hasard::<32>()) {
                (Ok(relais), Ok(secret)) => Groupe { nom: PREMIER_GROUPE.into(), secret, relais, inviteur: None },
                _ => return self.erreur = Some("Your system's random generator isn't responding.".into()),
            }
        } else {
            match Invitation::lire(&self.invitation) {
                Ok(invitation) => Groupe {
                    nom: invitation.nom.as_deref().and_then(nettoyer_nom).unwrap_or_else(|| PREMIER_GROUPE.into()),
                    secret: invitation.secret,
                    relais: invitation.relais.clone(),
                    inviteur: Some(invitation.inviteur),
                },
                Err(erreur) => return self.erreur = Some(erreur.into()),
            }
        };
        let Ok(pseudo) = choisir_pseudo(&self.pseudo) else { return };
        let (chemin, code) = (self.chemin.clone(), Zeroizing::new(self.code.clone()));
        self.attente = Some(en_fond(ui, move || {
            Coffre::creer(&chemin, &code, Contenu::nouveau(pseudo, nouvelle_identite()?, groupe))
        }));
    }
}

const CHOIX: [&str; 2] = ["New", "I have an invite"];

impl Drop for Creation {
    fn drop(&mut self) {
        self.code.zeroize();
        self.confirmation.zeroize();
        self.invitation.zeroize();
    }
}

pub struct Deverrouillage {
    chemin: PathBuf,
    code: String,
    message: Option<String>,
    refuse_a: f64,
    attente: Option<Attente>,
    matrice: Matrice,
}

impl Deverrouillage {
    pub fn new(chemin: PathBuf, message: Option<String>) -> Self {
        Self { chemin, code: String::new(), message, refuse_a: f64::NEG_INFINITY, attente: None, matrice: Matrice::default() }
    }

    pub fn montrer(&mut self, ui: &mut Ui) -> Option<Coffre> {
        let maintenant = ui.input(|i| i.time);
        if let Some(resultat) = self.attente.as_ref().and_then(|a| a.try_recv().ok()) {
            self.attente = None;
            match resultat {
                Ok(coffre) => return Some(coffre),
                Err(erreur) => {
                    self.message = Some(erreur.to_string());
                    self.code.zeroize();
                    self.refuse_a = maintenant;
                }
            }
        }
        let occupe = self.attente.is_some();
        let depuis_refus = ((maintenant - self.refuse_a) / DUREE_REFUS).clamp(0.0, 1.0) as f32;
        let refus = if ui.style().animation_time > 0.0 { 1.0 - depuis_refus } else { 0.0 };
        if refus > 0.0 {
            ui.ctx().request_repaint();
        }
        let activite = if occupe { Activite::Calcul } else { Activite::Calme };
        let mut matrice = std::mem::take(&mut self.matrice);
        disposer(ui, &mut matrice, 232.0, activite, refus, |ui, matrice| {
            let (_, place) = poser_ligne(ui, "passcode", !occupe, true);
            let champ = champ_code(ui, place, &mut self.code, "Passcode", !occupe);
            if !occupe && ui.memory(|m| m.focused().is_none()) && !ui.input(|i| i.key_pressed(Key::Enter)) {
                champ.request_focus();
            }
            if champ.changed() {
                self.message = None;
                matrice.frapper(maintenant);
            }
            ui.add_space(12.0);
            match &self.message {
                Some(message) if self.refuse_a.is_finite() => avertissement(ui, message, ROUGE),
                Some(message) => paragraphe(ui, message, GRIS),
                None if occupe => paragraphe(ui, "Unlocking.", GRIS),
                None => paragraphe(ui, "Type your passcode to unlock the drive.", GRIS),
            }
            ui.add_space(14.0);
            let pret = !occupe && !self.code.is_empty();
            let ouvrir = Bouton::new("Unlock", Genre::Principal).actif(pret).montrer(ui).clicked();
            if pret && (ouvrir || entree_pressee(ui, &champ)) {
                let (chemin, code) = (self.chemin.clone(), Zeroizing::new(self.code.clone()));
                self.attente = Some(en_fond(ui, move || Coffre::ouvrir(&chemin, &code)));
            }
        });
        self.matrice = matrice;
        None
    }
}

impl Drop for Deverrouillage {
    fn drop(&mut self) {
        self.code.zeroize();
    }
}

/// Réserve une ligne et écrit son nom. Renvoie la ligne entière et la place de la valeur.
fn poser_ligne(ui: &mut Ui, nom: &str, active: bool, atteinte: bool) -> (Rect, Rect) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HAUTEUR_LIGNE), Sense::hover());
    let retrait = if rect.width() > 480.0 { 140.0 } else { 104.0 };
    let couleur = if active { BLANC } else if atteinte { GRIS } else { Color32::from_rgb(0x5C, 0x5C, 0x5C) };
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, nom, if active { gras(16.0) } else { mono(16.0) }, couleur);
    (rect, Rect::from_min_max(rect.min + vec2(retrait, 0.0), rect.max))
}

fn champ_ligne(ui: &mut Ui, place: Rect, valeur: &mut String, nom: &str, max: usize) -> Response {
    let reponse = ui
        .scope_builder(UiBuilder::new().max_rect(place), |ui| {
            let sortie = TextEdit::singleline(valeur)
                .id_salt(nom)
                .char_limit(max)
                .font(mono(16.0))
                .frame(Frame::NONE.inner_margin(Margin::symmetric(0, 8)))
                .desired_width(place.width())
                .show(ui);
            sans_historique(ui, sortie)
        })
        .inner;
    reponse.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, nom));
    souligner(ui.ctx(), ui.painter(), place, &reponse, TRAIT);
    reponse
}

/// Le code s'affiche en cases de points tirées au hasard, sans lien avec ce qui est tapé.
fn champ_code(ui: &mut Ui, place: Rect, code: &mut String, nom: &str, actif: bool) -> Response {
    let reponse = ui
        .scope_builder(UiBuilder::new().max_rect(place), |ui| {
            ui.visuals_mut().text_cursor.stroke = Stroke::NONE;
            ui.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
            let sortie = TextEdit::singleline(code)
                .id_salt(nom)
                .password(true)
                .char_limit(128)
                .interactive(actif)
                .font(mono(16.0))
                .text_color(Color32::TRANSPARENT)
                .frame(Frame::NONE.inner_margin(Margin::symmetric(0, 8)))
                .desired_width(place.width())
                .show(ui);
            sans_historique(ui, sortie)
        })
        .inner;
    reponse.widget_info(|| WidgetInfo::labeled(Role::TextInput, actif, nom));
    souligner(ui.ctx(), ui.painter(), place, &reponse, TRAIT);
    let nombre = code.chars().count();
    let image = if actif { 0 } else { (ui.input(|i| i.time) * 14.0) as u64 };
    cases(ui, place, nombre, image, if actif { BLANC } else { GRIS });
    if reponse.has_focus() {
        let x = place.left() + 2.0 + nombre.min(places_code(place)) as f32 * PAS_CASE;
        ui.painter().vline(x, place.center().y - 9.0..=place.center().y + 9.0, Stroke::new(pixels_entiers(ui.ctx(), 2.0), BLANC));
    }
    reponse
}

const PAS_CASE: f32 = 14.0;

fn places_code(place: Rect) -> usize {
    ((place.width() - 12.0) / PAS_CASE) as usize
}

fn cases(ui: &Ui, place: Rect, nombre: usize, image: u64, couleur: Color32) {
    let places = places_code(place);
    for i in 0..nombre.min(places) {
        let rang = nombre.saturating_sub(places) + i;
        let octet = brasser(rang as u64 * 131 + image * 977) | 1 << (rang % 8);
        peindre_octet(ui.painter(), pos2(place.left() + 5.0 + i as f32 * PAS_CASE, place.center().y), 19.0, octet, couleur);
    }
}

/// Un problème empêche de démarrer : même écran, avec l'explication à la place des questions.
pub fn bloquer(ui: &mut Ui, matrice: &mut Matrice, nom: &str, explication: &str) {
    disposer(ui, matrice, 232.0, Activite::Calme, 0.0, |ui, _| {
        ui.label(RichText::new(nom).font(gras(20.0)));
        ui.add_space(8.0);
        paragraphe(ui, explication, GRIS);
    });
}
