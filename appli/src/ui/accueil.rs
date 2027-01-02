//! Les pages de l'onglet Messages quand aucune discussion n'est ouverte : l'accueil, les groupes, et les deux façons d'inviter.

use std::time::{Duration, Instant};

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, Align, Align2, CentralPanel, Color32, CursorIcon, Frame, Id, ImageSource, Layout, Margin, Panel, Rect, Role, ScrollArea, Sense, StrokeKind, TextFormat, Ui,
    UiBuilder, WidgetInfo, pos2, vec2,
};
use zeroize::Zeroizing;

use super::cadre::{self, LARGEUR_DEUX_COLONNES, arrivee, bord, dire_attente, peindre_compte, sans_trait};
use super::ecran;
use super::fil::{Fil, Present};
use super::matrice::{allume_empreinte, peindre_empreinte, peindre_message, peindre_signe};
use super::panneaux::{Panneau, Suite, complet};
use super::presse::copier_un_moment;
use super::theme::*;
use crate::coffre::{Contenu, Duo, Groupe, hasard};
use crate::pseudo::{PSEUDO_MAX, meme_nom, nettoyer_nom};
use crate::reseau::Lien;
use crate::salon::abreger;

/// Ce que l'onglet Messages montre. Les nombres sont des rangs parmi les groupes du coffre.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lieu {
    Accueil,
    /// Une invitation à deux, pas encore donnée.
    Inviter,
    /// La même, une fois copiée : elle attend celui qui s'en servira.
    Attente(usize),
    Groupes,
    InviterDans { rang: usize, depuis_la_liste: bool },
    Fil(usize),
}

/// Ce que les pages d'invitation retiennent d'une image à l'autre.
#[derive(Default)]
pub struct Pages {
    nom: String,
    brouillon: Option<Groupe>,
    copie: Option<(Instant, bool)>,
    /// Ceux qui viennent de recevoir l'invitation du groupe affiché.
    invites: Vec<[u8; 32]>,
    pub erreur: Option<String>,
}

const DUREE_COPIE: Duration = Duration::from_secs(3);
const GRIS_SUR_BLANC: Color32 = Color32::from_rgb(0x4A, 0x4A, 0x48);
const CREUX_SUR_BLANC: Color32 = Color32::from_rgb(0xD3, 0xD3, 0xCF);
pub const CREUX: Color32 = Color32::from_rgb(0x4A, 0x4A, 0x48);
const PLUS: [u8; 5] = [0b00100, 0b00100, 0b11111, 0b00100, 0b00100];

pub fn est_etroit(ctx: &egui::Context) -> bool {
    ctx.content_rect().width() < LARGEUR_DEUX_COLONNES
}

/// Le nombre de personnes dans un groupe, toi compris.
pub fn compter(autres: usize) -> String {
    match autres {
        0 => "No one else here".to_owned(),
        n => format!("{} people here", n + 1),
    }
}

/// Un bouton des barres : son icône, et son libellé quand il y a la place.
pub fn en_tete<'a>(libelle: &'a str, genre: Genre, icone: ImageSource<'static>, nomme: bool) -> Bouton<'a> {
    let bouton = Bouton::new(libelle, genre);
    if nomme { bouton.avec(icone) } else { bouton.icone_seule(icone) }
}

#[derive(Clone, Copy, PartialEq)]
enum Retour {
    Aucun,
    Possible,
}

/// Le titre de la page, ses boutons, et la flèche pour en sortir. Renvoie vrai quand on la prend.
fn haut(ui: &mut Ui, titre: &str, retour: Retour, aussi: &str, boutons: impl FnOnce(&mut Ui) -> Option<Suite>) -> (bool, Option<Suite>) {
    cadre::entete(ui, |ui, place| {
        let actions = UiBuilder::new().id_salt("actions").max_rect(place).layout(Layout::right_to_left(Align::Center));
        let (suite, droite) = ui.scope_builder(actions, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let suite = boutons(ui);
            (suite, ui.cursor().right())
        }).inner;
        let (mut gauche, mut sortir) = (place.left(), false);
        if retour == Retour::Possible {
            let fleche = Rect::from_min_size(pos2(gauche - 6.0, place.top()), vec2(34.0, place.height()));
            let disposition = UiBuilder::new().id_salt("retour").max_rect(fleche).layout(Layout::left_to_right(Align::Center));
            sortir = ui.scope_builder(disposition, |ui| Bouton::new("Back", Genre::Discret).icone_seule(icone::retour()).montrer(ui).clicked()).inner;
            gauche += 38.0;
        }
        let galley = ui.painter().layout_no_wrap(aussi.to_owned(), mono(12.5), GRIS);
        let largeur = droite - gauche - 12.0 - if aussi.is_empty() { 0.0 } else { galley.size().x + 12.0 };
        let ecrit = ecrire_ligne(ui, pos2(gauche, place.center().y), Align2::LEFT_CENTER, titre, gras(19.0), BLANC, largeur);
        ui.painter().galley(pos2(ecrit.right() + 12.0, place.center().y - galley.size().y / 2.0 + 1.0), galley, GRIS);
        ui.interact(ecrit, ui.scope_id().with("titre"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Heading, true, titre));
        (sortir, suite)
    })
}

/// Un écran à points, ce qu'il montre en toutes lettres, puis `reste` points de haut pour la suite. Trop bas, la page défile.
pub fn annoncer(
    ui: &mut Ui, annonce: &str, explication: &str, reste: f32,
    dessiner: impl FnOnce(&mut Ui, Rect) -> Option<Suite>, suite: impl FnOnce(&mut Ui, Rect) -> Option<Suite>,
) -> Option<Suite> {
    const ECRAN_MIN: f32 = 72.0;
    let rect = ui.max_rect();
    let marge = bord(rect.width());
    let largeur = (rect.width() - 2.0 * marge).min(560.0);
    let ligne = |texte: &str, police, interligne, couleur| {
        let format = TextFormat { font_id: police, color: couleur, line_height: Some(interligne), ..Default::default() };
        let mut travail = LayoutJob::single_section(texte.to_owned(), format);
        travail.wrap = TextWrapping::wrap_at_width(largeur);
        travail
    };
    let titre = ui.painter().layout_job(ligne(annonce, gras(18.0), 23.0, BLANC));
    let texte = ui.painter().layout_job(ligne(explication, mono(14.0), 21.0, GRIS));
    let dessous = 14.0 + titre.size().y + 5.0 + texte.size().y + reste;
    ScrollArea::vertical().id_salt("annonce").auto_shrink(false).show(ui, |ui| {
        // Sinon la zone dépasse d'un interligne, et défile pour rien.
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let (zone, _) = ui.allocate_exact_size(vec2(rect.width(), rect.height().max(dessous + ECRAN_MIN)), Sense::hover());
        let coupe = (zone.bottom() - dessous).floor();
        let choix = dessiner(ui, zone.with_max_y(coupe));
        let presence = arrivee(ui.ctx(), Id::unique("annonce").with(annonce), 0.0, 0.24);
        ui.scope(|ui| {
            ui.multiply_opacity(presence);
            let origine = pos2(zone.left() + marge, coupe + 14.0);
            let place = Rect::from_min_size(origine, titre.size());
            let sous = place.bottom() + 5.0;
            ui.interact(place, ui.scope_id().with("annonce"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Heading, true, annonce));
            ui.painter().galley(origine, titre, BLANC);
            let fin = sous + texte.size().y;
            let dessous = Rect::from_min_size(pos2(origine.x, sous), texte.size());
            ui.interact(dessous, ui.scope_id().with("explication"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, explication));
            ui.painter().galley(dessous.min, texte, GRIS);
            suite(ui, Rect::from_min_max(pos2(origine.x, fin), pos2(zone.right() - marge, zone.bottom())))
        }).inner.or(choix)
    }).inner
}

/// Des boutons côte à côte sous une annonce, l'un sous l'autre s'ils ne tiennent pas.
pub fn sous_l_annonce(ui: &mut Ui, place: Rect, boutons: impl FnOnce(&mut Ui) -> Option<Suite>) -> Option<Suite> {
    let place = place.with_min_y(place.top() + 16.0);
    ui.scope_builder(UiBuilder::new().max_rect(place).layout(Layout::left_to_right(Align::Min).with_main_wrap(true)), |ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        boutons(ui)
    }).inner
}

fn en_ligne<'a>(contenu: &'a Contenu, fils: &'a [Fil]) -> impl Iterator<Item = (usize, &'a Fil, &'a Present)> {
    let a_deux = contenu.groupes.iter().zip(fils).enumerate().filter(|(_, (groupe, _))| groupe.a_deux());
    a_deux.filter_map(|(rang, (_, fil))| fil.presents.first().map(|present| (rang, fil, present)))
}

fn plein_cadre<R>(ui: &mut Ui, contenu: impl FnOnce(&mut Ui) -> R) -> R {
    CentralPanel::default().frame(Frame::NONE).show(ui, contenu).inner
}

// ---- L'accueil

pub fn accueil(ui: &mut Ui, contenu: &Contenu, fils: &[Fil]) -> Option<Suite> {
    let recue = |ui: &mut Ui| Bouton::new("I have an invite", Genre::Discret).avec(icone::cle()).montrer(ui).clicked().then(|| Suite::Ouvrir(Panneau::coller()));
    let (_, mut suite) = haut(ui, "Home", Retour::Aucun, "", recue);

    let etroit = est_etroit(ui.ctx());
    let (hauteur, ecart, marge_haut) = if etroit { (72.0, 8.0, 14.0) } else { (88.0, 10.0, 18.0) };
    // Ceux dont un message attend passent devant.
    let mut la: Vec<_> = en_ligne(contenu, fils).collect();
    la.sort_by_key(|(_, fil, _)| fil.non_lus == 0);
    let gens: Vec<_> = la.iter().map(|(_, _, present)| ecran::Autre { nom: &present.pseudo, cle: Some(present.cle), la: true, usurpe: present.usurpe }).collect();
    let (annonce, explication) = match gens.len() {
        0 if contenu.compter(true) == 0 => ("No one else is here yet".to_owned(), ENSEMBLE),
        0 => ("No one is online".to_owned(), ENSEMBLE),
        1 => ("1 person online".to_owned(), PENDANT),
        n => (format!("{n} people online"), PENDANT),
    };
    let groupes = || contenu.groupes.iter().zip(fils).filter(|(groupe, _)| !groupe.a_deux());
    let attend = groupes().fold((0, 0), |(n, p), (_, fil)| (n + fil.non_lus, p + fil.pings));
    let nombre = groupes().count();
    let mut tetes = vec![contenu.cle_publique];
    for present in groupes().flat_map(|(_, fil)| &fil.presents) {
        if !tetes.contains(&present.cle) {
            tetes.push(present.cle);
        }
    }

    let choix = plein_cadre(ui, |ui| {
        let reste = marge_haut + 2.0 * hauteur + ecart + bord(ui.max_rect().width());
        let dessiner = |ui: &mut Ui, cadre: Rect| {
            let choisi = ecran::presents(ui, cadre, &contenu.cle_publique, &gens)?;
            Some(Suite::Aller(Lieu::Fil(la[choisi].0)))
        };
        annoncer(ui, &annonce, explication, reste, dessiner, |ui, place| {
            let premiere = Rect::from_min_size(place.min + vec2(0.0, marge_haut), vec2(place.width(), hauteur));
            let seconde = premiere.translate(vec2(0.0, hauteur + ecart));
            let inviter = Bande { libelle: "Invite someone", texte: "A private chat, just the two of you.", blanche: true, droite: String::new(), attend: (0, 0) };
            let droite = match nombre {
                0 => String::new(),
                1 => "1 group".to_owned(),
                n => format!("{n} groups"),
            };
            let tous = Bande { libelle: "Groups", texte: "Several people in the same chat.", blanche: false, droite, attend };
            let inviter = inviter.montrer(ui, premiere, etroit, |ui, centre, k| dessiner_invitation(ui, centre, k, &contenu.cle_publique));
            let tous = tous.montrer(ui, seconde, etroit, |ui, centre, k| dessiner_groupes(ui, centre, k, &tetes));
            inviter.then_some(Suite::Aller(Lieu::Inviter)).or(tous.then_some(Suite::Aller(Lieu::Groupes)))
        })
    });
    suite = suite.or(choix);
    suite
}

pub const ENSEMBLE: &str = "Messages go through live and aren't stored anywhere, so you both need to be online at the same time.";
const PENDANT: &str = "Messages aren't stored anywhere, so write while they're here.";

/// Un des deux grands choix de l'accueil. Blanche, c'est pour une seule personne ; noire, pour plusieurs.
struct Bande {
    libelle: &'static str,
    texte: &'static str,
    blanche: bool,
    droite: String,
    attend: (usize, usize),
}

impl Bande {
    fn montrer(self, ui: &mut Ui, rect: Rect, etroit: bool, dessin: impl FnOnce(&Ui, egui::Pos2, f32)) -> bool {
        let reponse = ui.interact(rect, ui.scope_id().with(self.libelle), Sense::click());
        let survol = adoucir(ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus()));
        let (fond, encre, gris) = if self.blanche { (BLANC, NOIR, GRIS_SUR_BLANC) } else { (NOIR, BLANC, GRIS) };
        let contour = if self.blanche { BLANC } else { GRIS.lerp_to_gamma(BLANC, survol) };
        ui.painter().rect(rect, 0.0, fond, trait_net(ui.ctx(), contour), StrokeKind::Inside);
        if reponse.has_focus() {
            cerner(ui, rect);
        }
        let (k, bords, ecart) = if etroit { (0.6, (14.0, 12.0), 14.0) } else { (1.0, (22.0, 18.0), 22.0) };
        dessin(ui, pos2(rect.left() + bords.0 + 65.0 * k, rect.center().y), k);

        let mut droite = rect.right() - bords.1 - ICONE;
        peindre_icone(ui, icone::avancer(), pos2(droite + ICONE / 2.0 + 4.0 * survol, rect.center().y), ICONE, encre);
        droite -= if etroit { 6.0 } else { 12.0 };
        if let Some(compte) = peindre_compte(ui, pos2(droite, rect.center().y), Align2::RIGHT_CENTER, self.attend.0, self.attend.1) {
            droite = compte.left() - 12.0;
        }
        if !etroit && !self.droite.is_empty() {
            droite = ui.painter().text(pos2(droite, rect.center().y), Align2::RIGHT_CENTER, &self.droite, mono(14.0), gris).left() - 12.0;
        }

        let gauche = rect.left() + bords.0 + 130.0 * k + ecart;
        let (grand, petit, interligne) = if etroit { (15.5, 12.5, 17.0) } else { (17.0, 13.5, 19.0) };
        let titre = ui.painter().layout_no_wrap(self.libelle.to_owned(), gras(grand), encre);
        let format = TextFormat { font_id: mono(petit), color: gris, line_height: Some(interligne), ..Default::default() };
        let mut travail = LayoutJob::single_section(self.texte.to_owned(), format);
        travail.wrap = TextWrapping { max_width: droite - gauche, max_rows: 2, ..Default::default() };
        let texte = ui.painter().layout_job(travail);
        let haut = rect.center().y - (titre.size().y + 3.0 + texte.size().y) / 2.0;
        let sous = haut + titre.size().y + 3.0;
        ui.painter().galley(pos2(gauche, haut), titre, encre);
        ui.painter().galley(pos2(gauche, sous), texte, gris);

        let droite = if self.droite.is_empty() { String::new() } else { format!(", {}", self.droite) };
        let libelle = format!("{}{droite}{}", self.libelle, dire_attente(self.attend));
        reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, &libelle));
        reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
    }
}

/// Ton signe, et la personne qui manque.
fn dessiner_invitation(ui: &Ui, centre: egui::Pos2, k: f32, moi: &[u8; 32]) {
    let coin = centre - vec2(65.0, 25.0) * k;
    peindre_signe(ui.painter(), coin, 50.0 * k, |colonne, rangee| allume_empreinte(moi, colonne, rangee), NOIR, CREUX_SUR_BLANC);
    peindre_signe(ui.painter(), coin + vec2(80.0 * k, 0.0), 50.0 * k, |colonne, rangee| PLUS[rangee] >> colonne & 1 == 1, NOIR, CREUX_SUR_BLANC);
    for x in [60.0, 70.0] {
        ui.painter().circle_filled(coin + vec2(x, 25.0) * k, 2.4 * k, NOIR);
    }
}

/// Toi et ceux de tes groupes qui sont là, sur huit places.
fn dessiner_groupes(ui: &Ui, centre: egui::Pos2, k: f32, tetes: &[[u8; 32]]) {
    let coin = centre - vec2(65.0, 30.0) * k;
    for place in 0..8 {
        let origine = coin + vec2((place % 4) as f32, (place / 4) as f32) * 35.0 * k;
        match tetes.get(place) {
            Some(cle) => peindre_empreinte(ui.painter(), origine, 25.0 * k, cle, BLANC),
            None => peindre_signe(ui.painter(), origine, 25.0 * k, |_, _| false, BLANC, Color32::from_gray(0x3A)),
        }
    }
}

// ---- Inviter une personne

impl Pages {
    /// À chaque page qu'on ouvre, rien ne reste de la précédente.
    pub fn ouvrir(&mut self, lieu: Lieu, contenu: &Contenu) {
        *self = Self { nom: if let Lieu::Attente(rang) = lieu { contenu.groupes[rang].nom.clone() } else { String::new() }, ..Self::default() };
    }

    /// L'invitation vient d'entrer dans le coffre : la page continue avec elle.
    fn dire_copie(&mut self, texte: &str) {
        self.copie = Some((Instant::now(), copier_un_moment(texte.to_owned())));
    }

    /// Une invitation pour une seule personne, avant puis après l'avoir copiée. `rang` est sa place dans le coffre, une fois copiée.
    /// `attentif` : la fenêtre est celle qu'on utilise. Sinon l'invitation se brouille, comme les messages.
    pub fn inviter(&mut self, ui: &mut Ui, contenu: &Contenu, rang: Option<usize>, attentif: bool) -> Option<Suite> {
        let annuler = |ui: &mut Ui| {
            let rang = rang?;
            en_tete("Cancel invite", Genre::Discret, icone::fermer(), !est_etroit(ui.ctx())).montrer(ui).clicked().then_some(Suite::Annuler(rang))
        };
        let (sortir, mut suite) = haut(ui, "Invite someone", Retour::Possible, "", annuler);
        if sortir {
            return Some(Suite::Aller(Lieu::Accueil));
        }
        if rang.is_none()
            && let Some(complet) = complet(contenu, true)
        {
            return plein_cadre(ui, |ui| {
                annoncer(ui, "No room left", &complet, 22.0, |ui, cadre| {
                    ecran::seul(ui, cadre, &contenu.cle_publique);
                    None
                }, |_, _| None)
            });
        }
        // Le relais a pu changer dans les réglages depuis.
        if rang.is_none() && self.brouillon.as_ref().is_none_or(|brouillon| brouillon.relais != contenu.relais) {
            match hasard() {
                Ok(secret) => self.brouillon = Some(Groupe { nom: String::new(), secret, relais: contenu.relais.clone(), inviteur: None, duo: Some(Duo::default()) }),
                Err(erreur) => self.erreur = Some(erreur.to_string()),
            }
        }
        let texte = rang.map(|rang| &contenu.groupes[rang]).or(self.brouillon.as_ref()).map(|groupe| contenu.invitation(groupe)).unwrap_or_default();

        let choix = plein_cadre(ui, |ui| {
            const ETAT: f32 = 69.0;
            let (rect, etroit) = (ui.max_rect(), est_etroit(ui.ctx()));
            let marge = bord(rect.width());
            let presence = arrivee(ui.ctx(), Id::unique("inviter"), 0.0, 0.24);
            let zone = ScrollArea::vertical().id_salt("inviter").max_height(rect.height() - ETAT).auto_shrink([false, true]).show(ui, |ui| {
                ui.multiply_opacity(presence);
                let (haut, bas) = if etroit { (12, 14) } else { (18, 20) };
                let cadre = Frame::NONE.inner_margin(Margin { left: marge as i8, right: marge as i8, top: haut, bottom: bas });
                cadre.show(ui, |ui| self.remplir(ui, &texte, etroit, rang.is_some(), attentif)).inner
            });
            // `inner_rect` garde la hauteur permise, même quand le contenu est plus court.
            let coupe = zone.inner_rect.top() + zone.content_size.y.min(zone.inner_rect.height());
            ui.painter().hline(rect.x_range(), coupe + 0.5, trait_net(ui.ctx(), TRAIT));
            let nom = nettoyer_nom(&self.nom);
            let cadre = Rect::from_min_max(pos2(rect.left(), coupe + 1.0), pos2(rect.right(), rect.bottom() - ETAT));
            if cadre.height() > 0.0 {
                ecran::a_deux(ui, cadre, &contenu.cle_publique, ecran::Autre { nom: nom.as_deref().unwrap_or("Them"), cle: None, la: false, usurpe: false }, rang.is_some());
            }
            let (etat, suite) = match rang {
                None => ("They'll show up here".to_owned(), "Copy the invite, then hand it over."),
                Some(_) => (format!("Waiting for {} to join", nom.as_deref().unwrap_or("them")), "You can leave, they'll appear in People."),
            };
            let (gauche, haut, largeur) = (rect.left() + marge, rect.bottom() - ETAT + 13.0, rect.width() - 2.0 * marge);
            let place = ecrire_ligne(ui, pos2(gauche, haut), Align2::LEFT_TOP, &etat, gras(15.0), BLANC, largeur);
            ui.interact(place, ui.scope_id().with("etat"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, &etat));
            ecrire_ligne(ui, pos2(gauche, haut + 23.0), Align2::LEFT_TOP, suite, mono(12.5), GRIS, largeur);
            zone.inner
        });
        suite = suite.or(choix);
        suite
    }

    fn remplir(&mut self, ui: &mut Ui, texte: &str, etroit: bool, donnee: bool, attentif: bool) -> Option<Suite> {
        let (taille, interligne, ecart) = if etroit { (13.0, 18.0, 11.0) } else { (14.0, 21.0, 14.0) };
        ui.set_max_width(ui.available_width().min(600.0));
        ui.spacing_mut().item_spacing = vec2(16.0, ecart);
        let mut suite = None;
        let champ = Champ { libelle: "Who is it for?", indication: "A name, only you see it", max: PSEUDO_MAX, ..Default::default() }.montrer(ui, &mut self.nom);
        if champ.changed() && donnee {
            suite = Some(Suite::NommerAttente(nettoyer_nom(&self.nom).unwrap_or_default()));
        }
        ecrire_texte(ui, "They open aparte on their own drive, pick “I have an invite” and paste this text. Your address is in it, so they'll know it's really you.", taille, interligne, GRIS);
        ecrire_invitation(ui, texte, etroit, attentif);
        avertissement(ui, "Anyone with this text can take their place. Hand it over in person or through Signal, never in public.", BLANC);
        if let Some(erreur) = &self.erreur {
            avertissement(ui, erreur, ROUGE);
        }
        let copie = ui.horizontal(|ui| {
            let copie = self.bouton_copier(ui, false).clicked();
            if let Some((quand, true)) = self.copie {
                let part = adoucir(quand.elapsed().as_secs_f32() / 0.2);
                if part < 1.0 && ui.style().animation_time > 0.0 {
                    ui.ctx().request_repaint();
                    ui.multiply_opacity(part);
                }
                let texte = ui.painter().layout("Cleared from your clipboard in a minute.".to_owned(), mono(12.5), GRIS, ui.available_width());
                let (place, _) = ui.allocate_exact_size(texte.size(), Sense::hover());
                ui.painter().galley(place.min, texte, GRIS);
            }
            copie
        }).inner;
        if copie && !texte.is_empty() {
            match self.brouillon.take().filter(|_| !donnee) {
                // D'abord dans le coffre : une invitation donnée mais oubliée ne mènerait à personne.
                Some(mut groupe) => {
                    groupe.nom = nettoyer_nom(&self.nom).unwrap_or_default();
                    return Some(Suite::Donner { groupe, texte: Zeroizing::new(texte.to_owned()) });
                }
                None => self.dire_copie(texte),
            }
        }
        suite
    }

    /// L'invitation est dans le coffre, ou n'a pas pu y entrer.
    pub fn donner(&mut self, texte: &str, resultat: Result<(), String>) {
        match resultat {
            Ok(()) => self.dire_copie(texte),
            Err(erreur) => self.erreur = Some(erreur),
        }
    }

    fn bouton_copier(&self, ui: &mut Ui, large: bool) -> egui::Response {
        let recente = self.copie.filter(|(quand, _)| quand.elapsed() < DUREE_COPIE);
        if let Some((quand, _)) = recente {
            ui.ctx().request_repaint_after(DUREE_COPIE.saturating_sub(quand.elapsed()));
        }
        let (libelle, icone) = match recente {
            None => ("Copy invite", icone::copier()),
            Some((_, true)) => ("Copied", icone::valider()),
            Some((_, false)) => ("Copy failed", icone::alerte()),
        };
        let bouton = Bouton::new(libelle, Genre::Principal).avec(icone).au_moins(160.0);
        if large { bouton.large() } else { bouton }.montrer(ui)
    }

    /// Celui qu'on attendait est là.
    pub fn arrivee(&self, ui: &mut Ui, contenu: &Contenu, rang: usize, present: &Present) -> Option<Suite> {
        if haut(ui, "Invite someone", Retour::Possible, "", |_| None).0 {
            return Some(Suite::Aller(Lieu::Accueil));
        }
        // Le nom écrit ici vient de l'utilisateur : celui que cette personne se donne peut en être un autre.
        let autre_nom = if meme_nom(&present.pseudo, &present.annonce) { String::new() } else { format!("They go by {}. ", present.annonce) };
        let suite = if present.usurpe {
            "You know someone else by that name, with a different address. Check it in the chat before you talk to them."
        } else {
            "It's just the two of you. To be sure it's really them, check their address in the chat."
        };
        let texte = format!("{autre_nom}{suite}");
        plein_cadre(ui, |ui| {
            let reste = 56.0 + bord(ui.max_rect().width());
            let dessiner = |ui: &mut Ui, cadre: Rect| {
                ecran::a_deux(ui, cadre, &contenu.cle_publique, ecran::Autre { nom: &present.pseudo, cle: Some(present.cle), la: true, usurpe: present.usurpe }, true);
                None
            };
            annoncer(ui, &format!("{} is here", present.pseudo), &texte, reste, dessiner, |ui, place| {
                let ouvrir = |ui: &mut Ui| Bouton::new("Open chat", Genre::Principal).avec(icone::message()).montrer(ui).clicked().then_some(Suite::Aller(Lieu::Fil(rang)));
                sous_l_annonce(ui, place, ouvrir)
            })
        })
    }

    // ---- Inviter dans un groupe

    pub fn inviter_dans(&mut self, ui: &mut Ui, contenu: &Contenu, fils: &mut [Fil], rang: usize, depuis_la_liste: bool) -> Option<Suite> {
        let groupe = &contenu.groupes[rang];
        let etroit = est_etroit(ui.ctx());
        let presents = compter(fils[rang].presents.len());
        if haut(ui, &format!("Invite to {}", groupe.nom), Retour::Possible, if etroit { "" } else { &presents }, |_| None).0 {
            return Some(Suite::Aller(if depuis_la_liste { Lieu::Groupes } else { Lieu::Fil(rang) }));
        }
        let texte = contenu.invitation(groupe);
        let dedans = |cle: &[u8; 32], fils: &[Fil]| fils[rang].presents.iter().any(|p| p.cle == *cle);
        let mut gens: Vec<_> = en_ligne(contenu, fils).map(|(place, _, present)| (place, present.pseudo.clone(), present.cle, present.usurpe)).collect();
        gens.sort_by_key(|(_, _, cle, _)| dedans(cle, fils));
        let absents: Vec<_> = contenu.groupes.iter().zip(fils.iter()).filter(|(g, fil)| g.a_deux() && !g.en_attente() && fil.presents.is_empty()).map(|(g, _)| contenu.titre(g)).collect();
        let absence = match absents.as_slice() {
            [] if gens.is_empty() => Some("No one is online right now.".to_owned()),
            [] => None,
            [seul] => Some(format!("{seul} is offline. An invite only reaches people who are online.")),
            [premier, autres @ ..] => Some(format!("{premier} and {} more are offline. An invite only reaches people who are online.", autres.len())),
        };
        let gens: Vec<_> = gens.into_iter().map(|(place, pseudo, cle, usurpe)| {
            let etat = if dedans(&cle, fils) { Etat::Dedans } else if self.invites.contains(&cle) { Etat::Invite } else { Etat::Libre };
            (place, pseudo, cle, usurpe, etat)
        }).collect();

        let mut choisi = None;
        let mut liste = |ui: &mut Ui| {
            for (rangee, (place, pseudo, cle, usurpe, etat)) in gens.iter().enumerate() {
                if ligne_a_inviter(ui, rangee, pseudo, cle, *usurpe, contenu.verifie(cle), *etat) {
                    choisi = Some((*place, *cle));
                }
            }
            if let Some(absence) = &absence {
                Frame::NONE.inner_margin(Margin::symmetric(bord(ui.available_width()) as i8, 14)).show(ui, |ui| ecrire_texte(ui, absence, 12.5, 18.0, GRIS));
            }
        };
        let mut copie = false;
        // Trop bas pour que la liste défile entre ses deux voisins : toute la page défile.
        if ui.ctx().content_rect().height() < 560.0 {
            plein_cadre(ui, |ui| {
                ScrollArea::vertical().id_salt("inviter-dans").auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    presenter(ui);
                    liste(ui);
                    copie = self.quelqu_un_d_autre(ui, &texte, etroit);
                })
            });
        } else {
            sans_trait(Panel::bottom("quelqu-un-d-autre")).show(ui, |ui| copie = self.quelqu_un_d_autre(ui, &texte, etroit));
            plein_cadre(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                presenter(ui);
                ScrollArea::vertical().id_salt("inviter-dans").auto_shrink(false).show(ui, |ui| liste(ui));
            });
        }
        if copie {
            self.dire_copie(&texte);
        }
        if let Some((place, cle)) = choisi
            && fils[place].inviter(&groupe.nom, &texte)
        {
            self.invites.push(cle);
        }
        None
    }

    /// Le bas de la page : l'invitation à donner à quelqu'un qu'on n'a pas encore. Renvoie vrai quand on la copie.
    fn quelqu_un_d_autre(&self, ui: &mut Ui, texte: &str, etroit: bool) -> bool {
        let marge = bord(ui.available_width());
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top() + 0.5, trait_net(ui.ctx(), BLANC));
        Frame::NONE.inner_margin(Margin { left: marge as i8, right: if etroit { marge as i8 } else { 12 }, top: 16, bottom: 18 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 3.0);
            titre(ui, "Someone new", 15.0);
            paragraphe(ui, "Copy the invite and hand it over in person or through Signal. Anyone with this text can join the group.", GRIS);
            ui.add_space(9.0);
            if etroit {
                return self.bouton_copier(ui, true).clicked();
            }
            let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 40.0));
            ui.scope_builder(UiBuilder::new().max_rect(place).layout(Layout::right_to_left(Align::Center)), |ui| {
                let bouton = self.bouton_copier(ui, false);
                let cadre = Rect::from_min_max(place.min, pos2(bouton.rect.left() - 10.0, place.bottom()));
                ui.painter().rect_stroke(cadre, 0.0, trait_net(ui.ctx(), TRAIT), StrokeKind::Inside);
                ecrire_ligne(ui, cadre.left_center() + vec2(14.0, 0.0), Align2::LEFT_CENTER, &abreger(texte), mono(13.0), BLANC, cadre.width() - 28.0);
                bouton.clicked()
            }).inner
        }).inner
    }
}

fn presenter(ui: &mut Ui) {
    let (marge, large) = (bord(ui.available_width()) as i8, ui.max_rect().x_range());
    let cadre = Frame::NONE.inner_margin(Margin { left: marge, right: marge, top: 16, bottom: 14 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 3.0;
        titre(ui, "People online", 15.0);
        paragraphe(ui, "They get it in your private chat, encrypted, and join in one click.", GRIS);
    });
    ui.painter().hline(large, cadre.response.rect.bottom() - 0.5, trait_net(ui.ctx(), TRAIT));
}

/// Le texte de l'invitation. En petit, une ligne sans le secret suffit : personne ne le recopie à la main.
fn ecrire_invitation(ui: &mut Ui, texte: &str, etroit: bool, attentif: bool) {
    let (marge, taille, interligne) = if etroit { (Margin::symmetric(11, 8), 12.0, 18.0) } else { (Margin::same(14), 13.0, 20.0) };
    Frame::NONE.stroke(trait_net(ui.ctx(), TRAIT)).inner_margin(marge).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let texte = Zeroizing::new(if etroit { abreger(texte) } else { texte.to_owned() });
        let mut travail = LayoutJob::simple_format(texte.to_string(), TextFormat { font_id: mono(taille), color: BLANC, line_height: Some(interligne), ..Default::default() });
        // Sans ça, le texte casse sur les tirets de l'invitation et laisse des lignes presque vides.
        travail.wrap = TextWrapping { max_width: ui.available_width(), break_anywhere: true, max_rows: if etroit { 1 } else { usize::MAX }, ..Default::default() };
        let galley = ui.painter().layout_job(travail);
        let duree = if ui.style().animation_time > 0.0 { 0.35 } else { 0.0 };
        let lisible = ui.ctx().animate_bool_with_time(Id::unique("invitation-lisible"), attentif, duree);
        let (place, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), galley.size().y), Sense::hover());
        peindre_message(ui.painter(), place.min, &galley, &[], lisible, BLANC, GRIS);
        reponse.widget_info(|| WidgetInfo::labeled(Role::Label, true, if lisible > 0.5 { texte.as_str() } else { "Hidden invite" }));
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Etat {
    Libre,
    Invite,
    Dedans,
}

/// Une personne en ligne, et de quoi l'inviter. Renvoie vrai quand on l'invite.
fn ligne_a_inviter(ui: &mut Ui, rangee: usize, pseudo: &str, cle: &[u8; 32], usurpe: bool, verifie: bool, etat: Etat) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
    let presence = arrivee(ui.ctx(), Id::unique("a-inviter").with(cle), rangee as f32 * 0.024, 0.28);
    ui.scope(|ui| {
        ui.multiply_opacity(presence);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, trait_net(ui.ctx(), TRAIT));
        let marge = bord(rect.width());
        let place = Rect::from_min_max(pos2(rect.left() + marge, rect.top()), pos2(rect.right() - 12.0, rect.bottom() - 1.0));
        let disposition = UiBuilder::new().id_salt(("a-inviter", rangee)).max_rect(place).layout(Layout::right_to_left(Align::Center));
        let dit = format!("Invite {pseudo}");
        let (droite, invite) = ui.scope_builder(disposition, |ui| {
            if etat == Etat::Libre {
                let bouton = Bouton::new("Invite", Genre::Discret).avec(icone::inviter()).dit(&dit).montrer(ui);
                return (bouton.rect.left(), bouton.clicked());
            }
            let libelle = if etat == Etat::Invite { "Invited" } else { "already here" };
            let ecrit = ui.painter().text(pos2(place.right() - 10.0, place.center().y), Align2::RIGHT_CENTER, libelle, mono(14.0), GRIS);
            ui.interact(ecrit, ui.scope_id().with("etat"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{pseudo}, {}", libelle.to_lowercase())));
            if etat == Etat::Dedans {
                return (ecrit.left(), false);
            }
            peindre_icone(ui, icone::valider(), pos2(ecrit.left() - 8.0 - ICONE / 2.0, place.center().y), ICONE, GRIS);
            (ecrit.left() - 8.0 - ICONE, false)
        }).inner;
        let couleur = if usurpe { ROUGE } else { BLANC };
        peindre_empreinte(ui.painter(), pos2(place.left(), place.center().y - 15.0), 30.0, cle, couleur);
        let (gauche, sous) = (place.left() + 44.0, if usurpe { "different address" } else if verifie { "" } else { "unverified" });
        let y = place.center().y - if sous.is_empty() { 0.0 } else { 9.0 };
        ecrire_nom(ui, pos2(gauche, y), pseudo, gras(15.0), couleur, droite - gauche - 12.0, verifie && !usurpe);
        ecrire_ligne(ui, pos2(gauche, place.center().y + 10.0), Align2::LEFT_CENTER, sous, mono(12.5), if usurpe { ROUGE } else { GRIS }, droite - gauche - 12.0);
        invite
    }).inner
}

/// Un nom, suivi de la coche si son adresse est vérifiée.
pub fn ecrire_nom(ui: &Ui, place: egui::Pos2, nom: &str, police: egui::FontId, couleur: Color32, largeur: f32, verifie: bool) -> Rect {
    const BADGE: f32 = PETITE_ICONE + 6.0;
    let ecrit = ecrire_ligne(ui, place, Align2::LEFT_CENTER, nom, police, couleur, largeur - if verifie { BADGE } else { 0.0 });
    if !verifie {
        return ecrit;
    }
    peindre_icone(ui, icone::verifie(), pos2(ecrit.right() + 6.0 + PETITE_ICONE / 2.0, ecrit.center().y), PETITE_ICONE, couleur);
    ecrit.with_max_x(ecrit.right() + BADGE)
}

// ---- Les groupes

pub fn groupes(ui: &mut Ui, contenu: &Contenu, fils: &[Fil]) -> Option<Suite> {
    let etroit = est_etroit(ui.ctx());
    let vide = contenu.compter(false) == 0;
    let creer = |ui: &mut Ui| Bouton::new("New group", Genre::Principal).avec(icone::ajouter()).montrer(ui).clicked().then(|| Suite::Ouvrir(Panneau::nouveau(contenu)));
    let boutons = |ui: &mut Ui| {
        if vide {
            return None;
        }
        let nouveau = creer(ui);
        let recue = !etroit && Bouton::new("Join with an invite", Genre::Discret).avec(icone::cle()).montrer(ui).clicked();
        nouveau.or_else(|| recue.then(|| Suite::Ouvrir(Panneau::coller())))
    };
    let (_, suite) = haut(ui, "Groups", Retour::Aucun, "", boutons);
    let choix = plein_cadre(ui, |ui| {
        if vide {
            let largeur = ui.max_rect().width();
            let reste = if largeur < 440.0 { 106.0 } else { 56.0 } + bord(largeur);
            let places = |ui: &mut Ui, cadre: Rect| {
                ecran::places_libres(ui, cadre, &contenu.cle_publique);
                None
            };
            return annoncer(ui, "No groups yet", "A group is one chat for several people. Create it, then invite whoever you want.", reste, places, |ui, place| {
                sous_l_annonce(ui, place, |ui| {
                    let nouveau = creer(ui);
                    let recue = Bouton::new("Join with an invite", Genre::Discret).avec(icone::cle()).encadre().montrer(ui).clicked();
                    nouveau.or_else(|| recue.then(|| Suite::Ouvrir(Panneau::coller())))
                })
            });
        }
        ScrollArea::vertical().id_salt("groupes").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut choix = None;
            for (place, (rang, (groupe, fil))) in contenu.groupes.iter().zip(fils).enumerate().filter(|(_, (groupe, _))| !groupe.a_deux()).enumerate() {
                match ligne_groupe(ui, place, groupe, fil, etroit) {
                    Some(Choix::Ouvrir) => choix = Some(Suite::Aller(Lieu::Fil(rang))),
                    Some(Choix::Inviter) => choix = Some(Suite::Aller(Lieu::InviterDans { rang, depuis_la_liste: true })),
                    None => {}
                }
            }
            if etroit && cadre::ligne_menu(ui, icone::cle(), "Join with an invite", false, "") {
                choix = Some(Suite::Ouvrir(Panneau::coller()));
            }
            choix
        }).inner
    });
    suite.or(choix)
}

enum Choix {
    Ouvrir,
    Inviter,
}

/// Toute la ligne ouvre le groupe, sauf son bouton.
fn ligne_groupe(ui: &mut Ui, rangee: usize, groupe: &Groupe, fil: &Fil, etroit: bool) -> Option<Choix> {
    const SIGNE: f32 = 24.0;
    const MONTRES: usize = 5;
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), 70.0), Sense::click());
    let presence = arrivee(ui.ctx(), Id::unique("groupe").with(groupe.secret), rangee as f32 * 0.024, 0.28);
    let coupe = matches!(fil.lien, Lien::Coupe { .. });
    let etat = if coupe { "The relay isn't responding".to_owned() } else { compter(fil.presents.len()) };
    reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Open {}, {etat}{}", groupe.nom, dire_attente((fil.non_lus, fil.pings)))));
    let inviter = ui.scope(|ui| {
        ui.multiply_opacity(presence);
        let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.contains_pointer() || reponse.has_focus());
        let fond = NOIR.lerp_to_gamma(ETEINT, survol);
        ui.painter().rect_filled(rect, 0.0, fond);
        ui.painter().rect_filled(Rect::from_center_size(pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, rect.height() * adoucir(survol))), 0.0, BLANC);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, trait_net(ui.ctx(), TRAIT));
        let place = Rect::from_min_max(pos2(rect.left() + bord(rect.width()), rect.top()), pos2(rect.right() - 12.0, rect.bottom() - 1.0));
        let disposition = UiBuilder::new().id_salt(("groupe", rangee)).max_rect(place).layout(Layout::right_to_left(Align::Center));
        let dit = format!("Invite to {}", groupe.nom);
        let bouton = ui.scope_builder(disposition, |ui| en_tete("Invite", Genre::Discret, icone::inviter(), !etroit).dit(&dit).sur(fond).montrer(ui)).inner;
        let mut droite = bouton.rect.left() - 14.0;
        let compte = peindre_compte(ui, pos2(droite, place.center().y), Align2::RIGHT_CENTER, fil.non_lus, fil.pings);
        droite = compte.map_or(droite, |compte| compte.left()).min(droite - if etroit { 0.0 } else { 34.0 }) - 14.0;
        if !etroit && !coupe {
            if fil.presents.len() > MONTRES {
                let reste = format!("+{}", fil.presents.len() - MONTRES);
                droite = ui.painter().text(pos2(droite, place.center().y), Align2::RIGHT_CENTER, reste, mono(12.5), GRIS).left() - 9.0;
            }
            for present in fil.presents.iter().take(MONTRES).rev() {
                droite -= SIGNE;
                peindre_empreinte(ui.painter(), pos2(droite, place.center().y - SIGNE / 2.0), SIGNE, &present.cle, if present.usurpe { ROUGE } else { BLANC });
                droite -= 9.0;
            }
        }
        let largeur = droite - 5.0 - place.left();
        ecrire_ligne(ui, pos2(place.left(), place.center().y - 9.0), Align2::LEFT_CENTER, &groupe.nom, gras(15.0), BLANC, largeur);
        ecrire_ligne(ui, pos2(place.left(), place.center().y + 11.0), Align2::LEFT_CENTER, &etat, mono(12.5), if coupe { ROUGE } else { GRIS }, largeur);
        bouton.clicked()
    }).inner;
    let ouvrir = reponse.on_hover_cursor(CursorIcon::PointingHand).clicked();
    if inviter { Some(Choix::Inviter) } else { ouvrir.then_some(Choix::Ouvrir) }
}
