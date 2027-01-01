//! L'écran de discussion : les présents, les messages, la saisie.

use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{
    self, Align, Align2, CursorIcon, Frame, Key, KeyboardShortcut, Margin, Modifiers, Panel, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui, UiBuilder, UserAttentionType, ViewportCommand, WidgetInfo, Role, pos2, vec2,
};
use zeroize::{Zeroize, Zeroizing};

use super::matrice::{TAILLE_NOM, peindre_attente, peindre_empreinte, peindre_message, peindre_nom};
use super::panneaux::{Panneau, Suite};
use super::theme::*;
use crate::adresse::Adresse;
use crate::coffre::{Coffre, hasard};
use crate::reseau::{Acces, Evenement, IdMembre, Lien, Ordre, Reseau};
use crate::session::TEXTE_MAX;

const BILLETS_MAX: usize = 500;
const LARGEUR_COTE: f32 = 224.0;
const LARGEUR_DEUX_COLONNES: f32 = 760.0;
const HAUTEUR_BARRE: f32 = 52.0;
const BORD: f32 = 20.0;
const VEILLE: Duration = Duration::from_secs(10 * 60);
const CONTROLE_VEILLE: Duration = Duration::from_secs(5);
const GROUPE: Duration = Duration::from_secs(120);

pub struct Present {
    pub id: IdMembre,
    pub cle: [u8; 32],
    pub pseudo: String,
    pub usurpe: bool,
}

#[derive(Clone, PartialEq)]
enum Auteur {
    Moi,
    Membre { cle: [u8; 32], pseudo: String, usurpe: bool },
    Systeme { alerte: bool },
}

struct Billet {
    numero: u64,
    auteur: Auteur,
    texte: Zeroizing<String>,
    chiffre: Vec<u8>,
    heure: String,
    arrive: Instant,
    destinataires: Option<usize>,
    recus: usize,
}

pub enum Sortie {
    Rester,
    Verrouiller(Option<String>),
}

pub struct Conversation {
    pub coffre: Coffre,
    pub presents: Vec<Present>,
    reseau: Reseau,
    lien: Lien,
    lien_depuis: Instant,
    billets: Vec<Billet>,
    saisie: String,
    panneau: Option<Panneau>,
    derniere_action: Activite,
}

/// `Instant` s'arrête quand le Mac ou Linux dort, et l'heure du système peut être reculée : on garde la plus longue des deux.
struct Activite(Instant, SystemTime);

impl Activite {
    fn maintenant() -> Self {
        Self(Instant::now(), SystemTime::now())
    }

    fn depuis(&self) -> Duration {
        self.0.elapsed().max(self.1.elapsed().unwrap_or_default())
    }
}

impl Conversation {
    pub fn new(ctx: &egui::Context, coffre: Coffre) -> Self {
        let reseau = connecter(ctx, &coffre);
        Self::avec_reseau(ctx, coffre, reseau)
    }

    pub fn avec_reseau(ctx: &egui::Context, coffre: Coffre, reseau: Reseau) -> Self {
        reduire_animations(ctx, coffre.contenu.animations_reduites);
        Self {
            coffre,
            presents: Vec::new(),
            reseau,
            lien: Lien::Connexion,
            lien_depuis: Instant::now(),
            billets: Vec::new(),
            saisie: String::new(),
            panneau: None,
            derniere_action: Activite::maintenant(),
        }
    }

    pub fn montrer(&mut self, ui: &mut Ui) -> Sortie {
        if let verrouille @ Sortie::Verrouiller(_) = self.veiller(ui.ctx()) {
            return verrouille;
        }
        if ui.input(|i| !i.events.is_empty()) {
            self.derniere_action = Activite::maintenant();
        }

        let large = ui.max_rect().width() >= LARGEUR_DEUX_COLONNES;
        let sans_trait = |panneau: Panel| panneau.resizable(false).show_separator_line(false).frame(Frame::NONE);
        let verrouiller = sans_trait(Panel::top("barre").exact_size(HAUTEUR_BARRE + RETRAIT_HAUT)).show(ui, |ui| self.barre(ui, large)).inner;
        if large {
            sans_trait(Panel::left("presents").exact_size(LARGEUR_COTE)).show(ui, |ui| self.cote(ui));
        }
        sans_trait(Panel::bottom("saisie")).show(ui, |ui| self.composer(ui));
        egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| self.fil(ui));
        self.ouvrir_panneau(ui);
        if verrouiller { Sortie::Verrouiller(None) } else { Sortie::Rester }
    }

    /// Tourne aussi quand la fenêtre est cachée : sans ça, le chat resterait ouvert derrière les autres fenêtres.
    pub fn veiller(&mut self, ctx: &egui::Context) -> Sortie {
        self.ecouter(ctx);
        let inactif = self.derniere_action.depuis();
        if inactif >= VEILLE {
            return Sortie::Verrouiller(Some("Verrouillé après 10 minutes sans activité.".into()));
        }
        ctx.request_repaint_after(CONTROLE_VEILLE.min(VEILLE - inactif));
        Sortie::Rester
    }

    fn ecouter(&mut self, ctx: &egui::Context) {
        let evenements: Vec<_> = self.reseau.evenements.try_iter().collect();
        for evenement in evenements {
            match evenement {
                Evenement::Lien(lien) => {
                    self.lien = lien;
                    self.lien_depuis = Instant::now();
                }
                Evenement::Arrivee { id, cle, pseudo } => self.accueillir(id, cle, pseudo),
                Evenement::Depart { id } => {
                    if let Some(place) = self.presents.iter().position(|p| p.id == id) {
                        let parti = self.presents.remove(place);
                        self.noter(format!("{} a quitté le salon", parti.pseudo));
                    }
                }
                Evenement::Message { de, id, texte, chiffre } => {
                    let Some(auteur) = self.presents.iter().find(|p| p.id == de).map(|p| Auteur::Membre { cle: p.cle, pseudo: p.pseudo.clone(), usurpe: p.usurpe }) else { continue };
                    self.ajouter(Billet { numero: id, chiffre, ..Billet::new(auteur, texte.chars().take(TEXTE_MAX).collect()) });
                    if ctx.input(|i| !i.focused || i.viewport().visible() == Some(false)) {
                        ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(UserAttentionType::Informational));
                    }
                }
                Evenement::Parti { id, chiffre, destinataires } => {
                    if let Some(billet) = self.billets.iter_mut().find(|b| b.numero == id && b.auteur == Auteur::Moi) {
                        billet.chiffre = chiffre;
                        billet.destinataires = Some(destinataires);
                    }
                }
                Evenement::Recu { id } => {
                    if let Some(billet) = self.billets.iter_mut().find(|b| b.numero == id && b.auteur == Auteur::Moi) {
                        billet.recus += 1;
                    }
                }
                Evenement::Efface { par } => {
                    let qui = self.presents.iter().find(|p| p.id == par).map_or_else(|| "Un membre".to_owned(), |p| p.pseudo.clone());
                    self.billets.clear();
                    self.noter(format!("{qui} a brûlé la conversation"));
                }
            }
        }
    }

    fn accueillir(&mut self, id: IdMembre, cle: [u8; 32], pseudo: String) {
        if let Some(present) = self.presents.iter_mut().find(|p| p.id == id) {
            if present.pseudo != pseudo {
                let ancien = std::mem::replace(&mut present.pseudo, pseudo.clone());
                self.noter(format!("{ancien} s'appelle maintenant {pseudo}"));
                self.retenir(cle, &pseudo);
            }
            return;
        }
        if cle == self.coffre.contenu.cle_publique {
            self.alerter("Une copie de ta clé vient de se connecter au salon".into());
        }
        let invite_par = self.coffre.contenu.inviteur == Some(Adresse::de_cle(&cle));
        let meme_nom = |autre: &str| autre.to_lowercase() == pseudo.to_lowercase();
        let usurpe = (meme_nom(&self.coffre.contenu.pseudo) || self.coffre.contenu.connus.iter().any(|c| meme_nom(&c.pseudo)))
            && !self.coffre.contenu.connus.iter().any(|c| c.cle == cle)
            && cle != self.coffre.contenu.cle_publique
            && !invite_par;
        // Après une coupure, l'ancienne connexion traîne un instant : la nouvelle la remplace.
        self.presents.retain(|p| p.cle != cle);
        if usurpe {
            self.alerter(format!("{pseudo} a rejoint le salon avec une clé inconnue. Vérifie son adresse avant de lui parler"));
        } else {
            if invite_par {
                self.coffre.contenu.inviteur = None;
                self.coffre.contenu.retenir(cle, &pseudo, Some(true));
                self.enregistrer();
            } else {
                self.retenir(cle, &pseudo);
            }
            let preuve = if self.coffre.contenu.verifie(&cle) { ", adresse vérifiée" } else { "" };
            self.noter(format!("{pseudo} a rejoint le salon{preuve}"));
        }
        self.presents.push(Present { id, cle, pseudo, usurpe });
    }

    fn retenir(&mut self, cle: [u8; 32], pseudo: &str) {
        if self.coffre.contenu.retenir(cle, pseudo, None) {
            self.enregistrer();
        }
    }

    fn enregistrer(&mut self) {
        if let Err(erreur) = self.coffre.enregistrer() {
            self.alerter(erreur.to_string());
        }
    }

    fn ajouter(&mut self, billet: Billet) {
        if self.billets.len() >= BILLETS_MAX {
            self.billets.remove(0);
        }
        self.billets.push(billet);
    }

    fn noter(&mut self, texte: String) {
        self.ajouter(Billet::new(Auteur::Systeme { alerte: false }, texte));
    }

    fn alerter(&mut self, texte: String) {
        self.ajouter(Billet::new(Auteur::Systeme { alerte: true }, texte));
    }

    /// La barre du haut : le nom, l'état du relais, les actions.
    fn barre(&mut self, ui: &mut Ui, large: bool) -> bool {
        const PAS: f32 = 2.5;
        deplacer_fenetre(ui, ui.max_rect());
        let rect = ui.max_rect().with_min_y(ui.max_rect().top() + RETRAIT_HAUT);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, TRAIT));
        let haut = rect.center().y - TAILLE_NOM.1 * PAS / 2.0 - 1.0;
        peindre_nom(ui.painter(), pos2(rect.left() + BORD, haut), PAS);

        let boutons = [
            ("Inviter", icone::inviter(), Genre::Discret),
            ("Réglages", icone::reglages(), Genre::Discret),
            ("Brûler", icone::bruler(), Genre::Danger),
            ("Verrouiller", icone::cadenas(), Genre::Discret),
        ];
        let mut verrouiller = false;
        let zone = rect.shrink2(vec2(if large { 10.0 } else { 8.0 }, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(zone).layout(egui::Layout::right_to_left(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (libelle, source, genre) in boutons.into_iter().rev() {
                let bouton = Bouton::new(libelle, genre);
                let bouton = if large { bouton } else { bouton.icone_seule(source) };
                if bouton.montrer(ui).clicked() {
                    match libelle {
                        "Inviter" => self.panneau = Some(Panneau::inviter(&self.coffre)),
                        "Réglages" => self.panneau = Some(Panneau::reglages(&self.coffre)),
                        "Brûler" => self.panneau = Some(Panneau::Bruler),
                        _ => verrouiller = true,
                    }
                }
            }
        });
        verrouiller
    }

    fn cote(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        let contenu = &self.coffre.contenu;
        let mut ouvrir = None;
        ui.painter().vline(rect.right() - 0.5, rect.y_range(), Stroke::new(1.0, TRAIT));
        Frame::NONE.inner_margin(Margin { left: BORD as i8, right: 12, top: 20, bottom: 12 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if membre(ui, &contenu.pseudo, &contenu.cle_publique, Confiance::Moi) {
                ouvrir = Some(Panneau::membre(contenu.cle_publique, &contenu.pseudo, false));
            }
            ui.add_space(22.0);
            let compte = match self.presents.len() {
                0 => "Personne d'autre ici".to_owned(),
                1 => "1 autre présent".to_owned(),
                n => format!("{n} autres présents"),
            };
            ui.label(RichText::new(compte).font(mono(12.5)).color(GRIS));
            ui.add_space(12.0);
            ScrollArea::vertical().id_salt("liste-presents").auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                for present in &self.presents {
                    let confiance = match (present.usurpe, contenu.verifie(&present.cle)) {
                        (true, _) => Confiance::Usurpe,
                        (false, true) => Confiance::Verifie,
                        (false, false) => Confiance::AVerifier,
                    };
                    if membre(ui, &present.pseudo, &present.cle, confiance) {
                        ouvrir = Some(Panneau::membre(present.cle, &present.pseudo, present.usurpe));
                    }
                }
            });
        });
        if ouvrir.is_some() {
            self.panneau = ouvrir;
        }
    }

    fn etat_lien(&self, ui: &mut Ui) {
        let (message, couleur) = match &self.lien {
            Lien::Connecte => return,
            Lien::Connexion => ("Connexion au relais.".to_owned(), GRIS),
            Lien::Coupe { raison, reprise } => {
                let reste = reprise.saturating_sub(self.lien_depuis.elapsed()).as_secs() + 1;
                ui.ctx().request_repaint_after_secs(1.0);
                (format!("{raison} Nouvel essai dans {reste} s."), ROUGE)
            }
        };
        Frame::NONE.inner_margin(Margin { left: BORD as i8, right: BORD as i8, top: 4, bottom: 10 }).show(ui, |ui| {
            if couleur == ROUGE { avertissement(ui, &message, couleur) } else { paragraphe(ui, &message, couleur) }
        });
    }

    /// L'invite : ton pseudo, le signe « # » des sessions root, et le message aligné sur ceux du fil.
    fn composer(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.etat_lien(ui);
        let seul = self.presents.is_empty();
        let pret = !seul && !self.saisie.trim().is_empty() && self.lien == Lien::Connecte;
        let mut envoyer = false;
        const MARGE: Margin = Margin::symmetric(0, 17);
        const HAUTEUR_MIN: f32 = 52.0;
        const HAUTEUR_MAX: f32 = 160.0;
        const PLACE_BOUTON: f32 = 108.0;
        let colonnes = Colonnes::pour(ui.available_width());
        let gauche = if colonnes.empilees { BORD + 20.0 } else { colonnes.texte };
        let largeur = ui.available_width() - gauche - PLACE_BOUTON - 8.0;
        // La zone grandit avec le texte, puis défile dans son cadre.
        let contenu = ui.painter().layout(self.saisie.clone(), mono(14.5), BLANC, largeur).size().y;
        let hauteur = (contenu + MARGE.sum().y).clamp(HAUTEUR_MIN, HAUTEUR_MAX);
        let (zone, _) = ui.allocate_exact_size(vec2(ui.available_width(), hauteur), Sense::hover());
        let invite = pos2(zone.left() + gauche - 10.0, zone.top() + HAUTEUR_MIN / 2.0);
        ui.painter().text(invite, Align2::RIGHT_CENTER, "#", gras(14.5), if seul { GRIS } else { BLANC });
        if !colonnes.empilees {
            ecrire_ligne(ui, invite - vec2(18.0, 0.0), Align2::RIGHT_CENTER, &self.coffre.contenu.pseudo, mono(14.5), GRIS, colonnes.nom);
        }

        let cadre = Rect::from_min_size(zone.min + vec2(gauche, 0.0), vec2(largeur, hauteur));
        {
            let ui = &mut ui.new_child(UiBuilder::new().max_rect(cadre));
            let indication = if seul { "Personne ne peut encore te lire" } else { "Écrire un message" };
            let reponse = ScrollArea::vertical()
                .id_salt("defilement-saisie")
                .auto_shrink(false)
                .show(ui, |ui| {
                    TextEdit::multiline(&mut self.saisie)
                        .id(egui::Id::unique("saisie-message"))
                        .hint_text(RichText::new(indication).font(mono(14.5)).color(GRIS))
                        .font(mono(14.5))
                        .char_limit(TEXTE_MAX)
                        .frame(Frame::NONE.inner_margin(MARGE))
                        .desired_rows(1)
                        .desired_width(largeur)
                        .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                        .show(ui)
                        .response
                        .response
                })
                .inner;
            reponse.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Message"));
            if self.panneau.is_none() && ui.memory(|m| m.focused().is_none()) {
                reponse.request_focus();
            }
            envoyer |= reponse.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
            let trait_haut = Rect::from_min_max(pos2(zone.left(), zone.top() - 1.0), pos2(zone.right(), zone.top() + 0.5));
            souligner(ui.ctx(), &ui.ctx().layer_painter(ui.layer_id()).with_clip_rect(zone.expand(1.0)), trait_haut, &reponse, TRAIT);
        }
        let coin = Rect::from_min_size(pos2(zone.right() - PLACE_BOUTON - 6.0, zone.bottom() - HAUTEUR_MIN), vec2(PLACE_BOUTON - 6.0, HAUTEUR_MIN));
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(coin).layout(egui::Layout::right_to_left(Align::Center)));
        envoyer |= Bouton::new("Envoyer", Genre::Principal).actif(pret).montrer(ui).clicked();
        if envoyer && pret {
            self.envoyer();
        }
    }

    fn envoyer(&mut self) {
        let Ok(octets) = hasard::<8>() else { return self.alerter("Le générateur aléatoire du système ne répond pas.".into()) };
        let numero = u64::from_le_bytes(octets);
        let message = self.saisie.trim().to_owned();
        self.saisie.zeroize();
        self.reseau.ordonner(Ordre::Envoyer { id: numero, texte: message.clone() });
        self.ajouter(Billet { numero, ..Billet::new(Auteur::Moi, message) });
    }

    fn fil(&mut self, ui: &mut Ui) {
        let attentif = ui.input(|i| i.focused) || !self.coffre.contenu.brouiller_en_arriere_plan;
        let duree = if ui.style().animation_time > 0.0 { 0.35 } else { 0.0 };
        let lisible = ui.ctx().animate_bool_with_time(egui::Id::unique("lisible"), attentif, duree);

        if self.billets.iter().all(|b| matches!(b.auteur, Auteur::Systeme { alerte: false })) && self.presents.is_empty() {
            return self.accueil(ui);
        }
        let mut ouvrir = None;
        ScrollArea::vertical().id_salt("fil").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            Frame::NONE.inner_margin(Margin { left: 0, right: BORD as i8, top: 14, bottom: 14 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut precedent: Option<&Billet> = None;
                for billet in &self.billets {
                    let suite = precedent.is_some_and(|p| p.auteur == billet.auteur && billet.arrive.duration_since(p.arrive) < GROUPE);
                    let meme_minute = precedent.is_some_and(|p| p.heure == billet.heure);
                    if billet.peindre(ui, suite, meme_minute, lisible) {
                        ouvrir = match &billet.auteur {
                            Auteur::Membre { cle, pseudo, usurpe } => Some(Panneau::membre(*cle, pseudo, *usurpe)),
                            _ => Some(Panneau::membre(self.coffre.contenu.cle_publique, &self.coffre.contenu.pseudo, false)),
                        };
                    }
                    precedent = Some(billet);
                }
            });
        });
        if ouvrir.is_some() {
            self.panneau = ouvrir;
        }
    }

    fn accueil(&mut self, ui: &mut Ui) {
        const TEXTE: f32 = 176.0;
        let rect = ui.max_rect();
        let ecran = Rect::from_min_max(rect.min, pos2(rect.right(), (rect.bottom() - TEXTE).max(rect.top() + 90.0)));
        peindre_attente(ui, ecran, &self.coffre.contenu.cle_publique);
        let largeur = (rect.width() - 2.0 * BORD).min(560.0);
        let zone = Rect::from_min_size(pos2(rect.left() + BORD, ecran.bottom() + 14.0), vec2(largeur, TEXTE - 14.0));
        ui.scope_builder(UiBuilder::new().max_rect(zone), |ui| {
            titre(ui, "Personne d'autre dans le salon", 18.0);
            paragraphe(ui, "Les messages passent en direct et ne sont gardés nulle part : il faut être connectés en même temps.", GRIS);
            ui.add_space(6.0);
            if Bouton::new("Inviter quelqu'un", Genre::Principal).montrer(ui).clicked() {
                self.panneau = Some(Panneau::inviter(&self.coffre));
            }
        });
    }

    fn ouvrir_panneau(&mut self, ui: &mut Ui) {
        let Some(mut panneau) = self.panneau.take() else { return };
        let suite = panneau.montrer(ui, &mut self.coffre);
        match suite {
            Suite::Rester => self.panneau = Some(panneau),
            Suite::Fermer => {}
            Suite::Pseudo => {
                self.reseau.ordonner(Ordre::Pseudo(self.coffre.contenu.pseudo.clone()));
                self.panneau = Some(panneau);
            }
            Suite::Confiance(cle) => {
                if self.coffre.contenu.verifie(&cle) {
                    self.presents.iter_mut().filter(|p| p.cle == cle).for_each(|p| p.usurpe = false);
                    for billet in &mut self.billets {
                        if let Auteur::Membre { cle: sienne, usurpe, .. } = &mut billet.auteur && *sienne == cle {
                            *usurpe = false;
                        }
                    }
                }
                self.panneau = Some(panneau);
            }
            Suite::Reconnecter => {
                self.presents.clear();
                self.billets.clear();
                self.lien = Lien::Connexion;
                self.reseau = connecter(ui.ctx(), &self.coffre);
            }
            Suite::Bruler => {
                self.reseau.ordonner(Ordre::Effacer);
                self.billets.clear();
                self.noter("Tu as brûlé la conversation".into());
            }
        }
    }
}

impl Drop for Conversation {
    fn drop(&mut self) {
        self.saisie.zeroize();
    }
}

fn connecter(ctx: &egui::Context, coffre: &Coffre) -> Reseau {
    let contenu = &coffre.contenu;
    let acces = Acces {
        relais: contenu.relais.clone(),
        secret: contenu.secret_salon.into(),
        cle_privee: contenu.cle_privee.into(),
        pseudo: contenu.pseudo.clone(),
    };
    let ctx = ctx.clone();
    Reseau::demarrer(acces, move || ctx.request_repaint())
}

#[derive(Clone, Copy, PartialEq)]
enum Confiance {
    Moi,
    Verifie,
    AVerifier,
    Usurpe,
}

/// Un membre : son signe en points, son pseudo, puis son adresse une fois qu'elle est prouvée. Un clic ouvre sa fiche.
fn membre(ui: &mut Ui, pseudo: &str, cle: &[u8; 32], confiance: Confiance) -> bool {
    const SIGNE: f32 = 30.0;
    const BADGE: f32 = 16.0;
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let adresse = Adresse::de_cle(cle);
    let (couleur, etat) = match confiance {
        Confiance::Moi | Confiance::Verifie => (BLANC, adresse.courte()),
        Confiance::AVerifier => (BLANC, "à vérifier".to_owned()),
        Confiance::Usurpe => (ROUGE, "clé inconnue".to_owned()),
    };
    peindre_empreinte(ui.painter(), rect.min + vec2(0.0, 2.0), SIGNE, cle, couleur);
    let x = rect.left() + SIGNE + 12.0;
    let largeur = rect.right() - x;
    let place_badge = if confiance == Confiance::Verifie { BADGE + 6.0 } else { 0.0 };
    let nom = ecrire_ligne(ui, pos2(x, rect.top()), Align2::LEFT_TOP, pseudo, gras(14.5), couleur, largeur - place_badge);
    if confiance == Confiance::Verifie {
        peindre_icone(ui, icone::verifie(), pos2(nom.right() + 6.0 + BADGE / 2.0, nom.center().y), BADGE, BLANC);
    }
    let teinte = if confiance == Confiance::Usurpe { ROUGE } else { GRIS.lerp_to_gamma(BLANC, ui.ctx().animate_bool(reponse.id.with("teinte"), reponse.hovered())) };
    let ligne = ecrire_ligne(ui, pos2(x, rect.bottom()), Align2::LEFT_BOTTOM, &etat, mono(12.0), teinte, largeur);
    souligner_lien(ui, ligne, &reponse, teinte);
    reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{pseudo}, {etat}")));
    reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Les colonnes du fil : heure, pseudo aligné à droite, texte. En petit, le pseudo passe au-dessus du texte.
struct Colonnes {
    empilees: bool,
    nom: f32,
    texte: f32,
}

impl Colonnes {
    fn pour(largeur: f32) -> Self {
        if largeur < 520.0 {
            return Self { empilees: true, nom: largeur - 2.0 * BORD - 60.0, texte: BORD };
        }
        Self { empilees: false, nom: 104.0, texte: BORD + 48.0 + 104.0 + 28.0 }
    }
}

impl Billet {
    fn new(auteur: Auteur, texte: String) -> Self {
        Self {
            numero: 0,
            auteur,
            texte: Zeroizing::new(texte),
            chiffre: Vec::new(),
            heure: chrono::Local::now().format("%H:%M").to_string(),
            arrive: Instant::now(),
            destinataires: None,
            recus: 0,
        }
    }

    /// Part du message déjà déchiffrée à l'écran.
    fn avancee(&self, ui: &Ui) -> f32 {
        if ui.style().animation_time == 0.0 {
            return 1.0;
        }
        let duree = (0.25 + self.texte.chars().count() as f32 * 0.012).min(0.9);
        let t = self.arrive.elapsed().as_secs_f32() / duree;
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        t.min(1.0)
    }

    /// Renvoie vrai quand on clique sur le pseudo, pour ouvrir la fiche du membre.
    fn peindre(&self, ui: &mut Ui, suite: bool, meme_minute: bool, lisible: f32) -> bool {
        const PLACE_SUIVI: f32 = 96.0;
        let largeur = ui.available_width();
        let colonnes = Colonnes::pour(largeur + BORD);
        let (pseudo, couleur_nom, couleur) = match &self.auteur {
            Auteur::Systeme { alerte: true } => ("", ROUGE, ROUGE),
            Auteur::Systeme { alerte: false } => ("", GRIS, GRIS),
            Auteur::Membre { pseudo, usurpe, .. } => (pseudo.as_str(), if *usurpe { ROUGE } else { BLANC }, BLANC),
            Auteur::Moi => ("moi", GRIS, BLANC),
        };
        let systeme = pseudo.is_empty();
        let moi = self.auteur == Auteur::Moi;
        let place_suivi = if moi && !colonnes.empilees { PLACE_SUIVI } else { 0.0 };
        let galley = composer_texte(ui, &self.texte, couleur, (largeur - colonnes.texte - place_suivi).min(680.0));
        let haut = if suite { 2.0 } else { 12.0 };
        let entete = if colonnes.empilees && !suite && !systeme { 22.0 } else { 0.0 };
        let pied = if colonnes.empilees && moi { 18.0 } else { 0.0 };
        let (rect, reponse) = ui.allocate_exact_size(vec2(largeur, haut + entete + galley.size().y + pied), if systeme { Sense::hover() } else { Sense::click() });
        let mut place_nom = None;
        if ui.is_rect_visible(rect) {
            // Première ligne de texte : l'heure, le pseudo et le suivi s'alignent dessus.
            let ligne = rect.top() + haut + 11.0;
            if colonnes.empilees {
                if !suite && !systeme {
                    let nom = ecrire_ligne(ui, pos2(rect.left() + BORD, ligne), Align2::LEFT_CENTER, pseudo, gras(14.5), couleur_nom, colonnes.nom);
                    ui.painter().text(pos2(nom.right() + 10.0, ligne), Align2::LEFT_CENTER, &self.heure, mono(12.5), GRIS);
                    place_nom = Some(nom);
                }
            } else {
                if !meme_minute {
                    ui.painter().text(pos2(rect.left() + BORD, ligne), Align2::LEFT_CENTER, &self.heure, mono(12.5), GRIS);
                }
                if !suite && !systeme {
                    place_nom = Some(ecrire_ligne(ui, pos2(rect.left() + colonnes.texte - 28.0, ligne), Align2::RIGHT_CENTER, pseudo, gras(14.5), couleur_nom, colonnes.nom));
                }
            }
            let part = self.avancee(ui) * lisible;
            // Mes propres messages partent en clair de mon clavier : ils n'ont rien à déchiffrer à l'arrivée.
            let part = if moi { lisible } else { part };
            peindre_message(ui.painter(), pos2(rect.left() + colonnes.texte, rect.top() + haut + entete), &galley, &self.chiffre, part, couleur, GRIS);
            if moi {
                let (place, ancrage) = if colonnes.empilees { (pos2(rect.left() + BORD, rect.bottom()), Align2::LEFT_BOTTOM) } else { (pos2(rect.right(), ligne), Align2::RIGHT_CENTER) };
                ui.painter().text(place, ancrage, self.suivi(), mono(12.5), GRIS);
            }
        }
        let fiche = place_nom.is_some_and(|nom| {
            let lien = ui.interact(nom.expand2(vec2(4.0, 3.0)), reponse.id.with("fiche"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            lien.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Adresse : {pseudo}")));
            souligner_lien(ui, nom, &lien, couleur_nom);
            lien.clicked()
        });
        if systeme {
            reponse.widget_info(|| WidgetInfo::labeled(Role::Label, true, self.texte.as_str()));
        } else {
            self.menu(reponse);
        }
        fiche
    }

    fn suivi(&self) -> String {
        match self.destinataires {
            None => "envoi".to_owned(),
            Some(0) => "non reçu".to_owned(),
            Some(n) if self.recus >= n => "reçu".to_owned(),
            Some(n) => format!("reçu {}/{n}", self.recus),
        }
    }

    fn menu(&self, reponse: egui::Response) {
        reponse.widget_info(|| WidgetInfo::labeled(Role::Label, true, self.texte.as_str()));
        reponse.on_hover_cursor(CursorIcon::Default).context_menu(|ui| {
            if Bouton::new("Copier le message", Genre::Discret).montrer(ui).clicked() {
                ui.ctx().copy_text(self.texte.to_string());
                ui.close();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_veille_du_systeme_compte_comme_inactivite() {
        let heure = |secondes| SystemTime::now() - Duration::from_secs(secondes);
        assert!(Activite(Instant::now(), heure(3600)).depuis() >= VEILLE);
        assert!(Activite(Instant::now(), heure(60)).depuis() < VEILLE);
        let avance = SystemTime::now() + Duration::from_secs(3600);
        assert!(Activite(Instant::now(), avance).depuis() < VEILLE);
    }
}
