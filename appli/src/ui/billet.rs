//! Un message à l'écran : qui parle, à quoi il répond, ce qu'il dit, et ce qu'on peut en faire.

use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, Galley, ImageSource, Rect, Response, Role, Sense, StrokeKind, TextFormat, Ui, Vec2, WidgetInfo, pos2, text::LayoutJob, vec2,
};
use zeroize::{Zeroize, Zeroizing};

use super::images::Vue;
use super::matrice::{brasser, peindre_empreinte, peindre_message, peindre_octet};
use super::presse::copier_un_moment;
use super::theme::*;
use crate::reseau::IdMembre;
use crate::session::Reference;

pub const BORD: f32 = 20.0;
const IMAGE_MAX: Vec2 = vec2(360.0, 280.0);
const IMAGE_ATTENDUE: Vec2 = vec2(200.0, 112.0);
const LARGEUR_TEXTE: f32 = 680.0;
const BADGE: f32 = PETITE_ICONE;
const BROUILLE: &str = "Hidden message";
const OUTIL: f32 = 30.0;
const CARTON: Vec2 = vec2(420.0, 64.0);
/// Fond des messages qui te visent, et de celui que tu viens de retrouver.
const VISE: Color32 = Color32::from_rgb(0x17, 0x17, 0x17);

#[derive(Clone, PartialEq)]
pub enum Auteur {
    Moi,
    Membre { cle: [u8; 32], pseudo: String, usurpe: bool },
    Systeme { alerte: bool },
}

impl Auteur {
    /// Le pseudo peut avoir changé depuis : seule la clé compte.
    pub fn meme_personne(&self, autre: &Self) -> bool {
        match (self, autre) {
            (Self::Membre { cle, .. }, Self::Membre { cle: autre, .. }) => cle == autre,
            _ => self == autre,
        }
    }

    pub fn nom(&self) -> &str {
        match self {
            Self::Moi => "Me",
            Self::Membre { pseudo, .. } => pseudo,
            Self::Systeme { .. } => "",
        }
    }
}

/// Une invitation de groupe reçue dans une discussion. Le texte du billet la contient.
pub struct Carton {
    pub nom: String,
    pub secret: Zeroizing<[u8; 32]>,
    pub relais: String,
}

pub struct Billet {
    pub numero: u64,
    pub auteur: Auteur,
    pub texte: Zeroizing<String>,
    pub chiffre: Vec<u8>,
    pub heure: String,
    pub arrive: Instant,
    pub destinataires: Option<Vec<IdMembre>>,
    pub recus: Vec<IdMembre>,
    /// Créé comme image : une image ne peut pas prendre la place d'un message déjà lu en reprenant son numéro.
    pub est_image: bool,
    pub image: Option<Vue>,
    /// Part de l'image déjà passée, tant que le transfert dure.
    pub transfert: Option<f32>,
    pub reponse: Option<Reference>,
    pub carton: Option<Carton>,
    pub mentions: Vec<Range<usize>>,
    pub me_vise: bool,
    pub supprime: bool,
    /// Ceux à qui ce message est parti et qui n'ont pas confirmé l'avoir supprimé.
    pub restes: Vec<[u8; 32]>,
}

pub enum Clic {
    Aucun,
    Auteur,
    Image(Vue),
    Citation,
    Repondre,
    Supprimer,
    Rejoindre,
}

/// Le message auquel un billet répond, tel qu'il est ici.
pub struct Citation<'a> {
    pub nom: &'a str,
    pub texte: &'a str,
}

/// Ce que le fil sait d'un billet et que le billet ignore.
pub struct Contexte<'a> {
    pub cle: &'a [u8; 32],
    pub verifie: bool,
    /// Même auteur que le billet du dessus, peu de temps après.
    pub suite: bool,
    pub lisible: f32,
    pub citation: Option<Citation<'a>>,
    /// Combien de messages supprimés à la suite ce billet représente, et chez combien de membres il en reste.
    pub supprimes: (usize, usize),
    /// De 1 à 0 après un clic sur la citation qui mène ici.
    pub eclat: f32,
    /// Déjà dans le groupe de cette invitation.
    pub dedans: bool,
    /// Elle passe par un relais que l'utilisateur n'emploie pas.
    pub ailleurs: bool,
}

/// Le signe de chacun tient dans une marge étroite, son pseudo et ses messages s'alignent juste après.
pub struct Marge {
    pub signe: f32,
    pub texte: f32,
}

impl Marge {
    pub fn pour(largeur: f32) -> Self {
        let signe = if largeur < 520.0 { 22.0 } else { 30.0 };
        Self { signe, texte: BORD + signe + 12.0 }
    }
}

impl Billet {
    pub fn new(auteur: Auteur, texte: String) -> Self {
        Self {
            numero: 0,
            auteur,
            texte: Zeroizing::new(texte),
            chiffre: Vec::new(),
            heure: chrono::Local::now().format("%H:%M").to_string(),
            arrive: Instant::now(),
            destinataires: None,
            recus: Vec::new(),
            est_image: false,
            image: None,
            transfert: None,
            reponse: None,
            carton: None,
            mentions: Vec::new(),
            me_vise: false,
            supprime: false,
            restes: Vec::new(),
        }
    }

    pub fn est_alerte(&self) -> bool {
        self.auteur == Auteur::Systeme { alerte: true }
    }

    fn systeme(&self) -> bool {
        matches!(self.auteur, Auteur::Systeme { .. })
    }

    /// Il ne reste que la place du message. L'image quitte la mémoire graphique avec lui.
    pub fn supprimer(&mut self) {
        self.texte.zeroize();
        self.chiffre.zeroize();
        self.mentions.clear();
        (self.image, self.transfert, self.reponse, self.carton) = (None, None, None, None);
        (self.me_vise, self.supprime) = (false, true);
    }

    pub fn resume(&self) -> &str {
        match (self.supprime, self.est_image, &self.carton) {
            (true, ..) => "Message deleted",
            (_, true, _) => "Image",
            (_, _, Some(_)) => "Group invite",
            _ => &self.texte,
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

    pub fn peindre(&self, ui: &mut Ui, contexte: Contexte<'_>) -> Clic {
        const PLACE_SUIVI: f32 = 108.0;
        const CITATION: f32 = 24.0;
        let Contexte { cle, verifie, suite, lisible, citation, supprimes, eclat, dedans, ailleurs } = contexte;
        let largeur = ui.available_width();
        let etroit = largeur + BORD < 520.0;
        let marge = Marge::pour(largeur + BORD);
        let (systeme, moi) = (self.systeme(), self.auteur == Auteur::Moi);
        let (couleur_nom, couleur) = match &self.auteur {
            Auteur::Systeme { alerte } => (GRIS, if *alerte { ROUGE } else { GRIS }),
            Auteur::Membre { usurpe, .. } => (if *usurpe { ROUGE } else { BLANC }, BLANC),
            Auteur::Moi => (SIEN, SIEN),
        };
        let texte = match &self.carton {
            _ if self.supprime => supprimes_en_toutes_lettres(supprimes.0),
            Some(carton) => format!("Invite to {}", carton.nom),
            None => self.texte.to_string(),
        };
        let texte = Zeroizing::new(texte);
        let place_suivi = if etroit { 0.0 } else { PLACE_SUIVI };
        let retrait = if self.supprime { 22.0 } else { 0.0 };
        let place_texte = (largeur - marge.texte - place_suivi - retrait).min(LARGEUR_TEXTE);
        let galley = self.composer(ui, &texte, if self.supprime { GRIS } else { couleur }, place_texte);
        let cadre_image = match &self.image {
            Some(vue) => Some(vue.ajuster(IMAGE_MAX.min(vec2(place_texte, IMAGE_MAX.y)))),
            None => self.transfert.map(|_| IMAGE_ATTENDUE),
        };
        // Le bouton passe sous le nom quand il n'y a pas la place des deux.
        let carton = self.carton.as_ref().map(|carton| (carton, if place_texte < 330.0 { CARTON.y + 46.0 } else { CARTON.y }));
        let corps = match (cadre_image, &carton) {
            (Some(taille), _) => taille.y + 8.0,
            (None, Some((_, hauteur))) => hauteur + 8.0,
            _ => galley.size().y,
        };
        let haut = if suite { 2.0 } else { 14.0 };
        let entete = if suite || systeme { 0.0 } else { 22.0 };
        let cite = if citation.is_some() && !self.supprime { CITATION } else { 0.0 };
        let pied = if etroit && moi { 18.0 } else { 0.0 };
        let (rect, reponse) = ui.allocate_exact_size(vec2(largeur, haut + entete + cite + corps + pied), if systeme { Sense::hover() } else { Sense::click() });
        let bloc = rect.with_min_y(rect.top() + haut - 2.0);
        let gauche = rect.left() + marge.texte;
        let origine = pos2(gauche + retrait, rect.top() + haut + entete + cite);
        let image = cadre_image.map(|taille| Rect::from_min_size(origine + vec2(0.0, 2.0), taille));
        let survole = !systeme && ui.rect_contains_pointer(bloc);
        let mut place_nom = None;

        if ui.is_rect_visible(rect) {
            let fond = NOIR.lerp_to_gamma(VISE, if self.me_vise { 1.0 } else { adoucir(eclat) });
            if self.me_vise || eclat > 0.0 {
                ui.painter().rect_filled(bloc, 0.0, fond);
            }
            if self.me_vise {
                ui.painter().rect_filled(bloc.with_max_x(bloc.left() + 3.0), 0.0, BLANC);
            }
            if entete > 0.0 {
                let ligne = rect.top() + haut + 10.0;
                peindre_empreinte(ui.painter(), pos2(rect.left() + BORD, rect.top() + haut), marge.signe, cle, couleur_nom);
                let place = largeur - marge.texte - place_suivi.max(64.0) - if verifie { BADGE + 6.0 } else { 0.0 };
                let nom = ecrire_ligne(ui, pos2(gauche, ligne), Align2::LEFT_CENTER, self.auteur.nom(), gras(14.5), couleur_nom, place);
                let mut x = nom.right() + 6.0;
                if verifie {
                    peindre_icone(ui, icone::verifie(), pos2(x + BADGE / 2.0, ligne), BADGE, BLANC);
                    x += BADGE + 6.0;
                }
                ui.painter().text(pos2(x + 4.0, ligne + 1.0), Align2::LEFT_CENTER, &self.heure, mono(12.0), GRIS);
                place_nom = Some(nom);
            } else if systeme || survole {
                ui.painter().text(pos2(gauche - 10.0, origine.y - cite + 11.0), Align2::RIGHT_CENTER, &self.heure, mono(11.0), GRIS);
            }
            // Mes propres messages partent en clair de mon clavier : ils n'ont rien à déchiffrer à l'arrivée.
            let part = match self.auteur {
                Auteur::Systeme { .. } => 1.0,
                Auteur::Moi => lisible,
                Auteur::Membre { .. } => self.avancee(ui) * lisible,
            };
            match (&self.image, image) {
                _ if self.supprime => {
                    peindre_icone(ui, icone::fermer(), pos2(gauche + 6.0, origine.y + 11.0), PETITE_ICONE, GRIS);
                    ui.painter().galley(origine, galley, GRIS);
                }
                (Some(vue), Some(cadre)) => vue.peindre(ui.painter(), cadre, part, &self.chiffre),
                (None, Some(cadre)) => peindre_reception(ui, reponse.id, cadre, self.transfert.unwrap_or_default()),
                _ if carton.is_some() => {}
                _ => peindre_message(ui.painter(), origine, &galley, &self.chiffre, part, couleur, GRIS),
            }
            if moi && !survole {
                let (place, ancrage) = if etroit { (pos2(gauche, rect.bottom()), Align2::LEFT_BOTTOM) } else { (pos2(rect.right(), origine.y + 11.0), Align2::RIGHT_CENTER) };
                let recu = !self.supprime && !self.recus.is_empty() && self.transfert.is_none();
                let coche = if recu { 17.0 } else { 0.0 };
                let suivi = ui.painter().text(place + vec2(if etroit { coche } else { 0.0 }, 0.0), ancrage, self.suivi(supprimes.1), mono(12.0), GRIS);
                if recu {
                    peindre_icone(ui, icone::valider(), pos2(suivi.left() - 10.0, suivi.center().y), PETITE_ICONE, GRIS);
                }
            }
        }

        let mut clic = Clic::Aucun;
        if let (Some(citation), true) = (citation, cite > 0.0) {
            let zone = Rect::from_min_size(pos2(gauche, origine.y - cite), vec2(place_texte, cite - 4.0));
            if peindre_citation(ui, reponse.id, zone, &citation, lisible, &self.chiffre) {
                clic = Clic::Citation;
            }
        }
        if let Some((carton, hauteur)) = carton {
            let cadre = Rect::from_min_size(origine + vec2(0.0, 4.0), vec2(place_texte.min(CARTON.x), hauteur));
            if carton.peindre(ui, cadre, lisible, &self.chiffre, dedans, ailleurs) {
                clic = Clic::Rejoindre;
            }
        }
        if let Some(nom) = place_nom {
            let lien = ui.interact(nom.expand2(vec2(4.0, 3.0)), reponse.id.with("fiche"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            lien.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Address: {}", self.auteur.nom())));
            souligner_lien(ui, nom, &lien, couleur_nom);
            if lien.clicked() {
                clic = Clic::Auteur;
            }
        }
        if let (Some(vue), Some(cadre)) = (&self.image, image) {
            let grande = ui.interact(cadre, reponse.id.with("image"), Sense::click());
            grande.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Enlarge the image from {}", self.auteur.nom())));
            if grande.has_focus() {
                cerner(ui, grande.rect);
            }
            if grande.on_hover_cursor(CursorIcon::ZoomIn).clicked() {
                clic = Clic::Image(vue.clone());
            }
        }
        // Un lecteur d'écran, ou un programme qui se fait passer pour lui, ne lit pas non plus ce qui est brouillé à l'écran.
        reponse.widget_info(|| WidgetInfo::labeled(Role::Label, true, if systeme || lisible > 0.5 { texte.as_str() } else { BROUILLE }));
        if !systeme && !self.supprime {
            let outils = self.outils(ui, &reponse, bloc, survole, origine.y - cite);
            clic = self.menu(reponse).or(outils).unwrap_or(clic);
        }
        clic
    }

    fn composer(&self, ui: &Ui, texte: &str, couleur: Color32, largeur: f32) -> Arc<Galley> {
        if self.mentions.is_empty() || self.supprime {
            return composer_texte(ui, texte, couleur, largeur);
        }
        let format = TextFormat { font_id: mono(14.5), color: couleur, line_height: Some(22.0), ..Default::default() };
        let nom = TextFormat { font_id: gras(14.5), background: TRAIT, expand_bg: 2.0, ..format.clone() };
        let (mut travail, mut fin) = (LayoutJob::default(), 0);
        for mention in &self.mentions {
            travail.append(&texte[fin..mention.start], 0.0, format.clone());
            travail.append(&texte[mention.clone()], 0.0, nom.clone());
            fin = mention.end;
        }
        travail.append(&texte[fin..], 0.0, format);
        travail.wrap.max_width = largeur;
        ui.painter().layout_job(travail)
    }

    /// Reçu par qui, ou supprimé chez qui.
    fn suivi(&self, restes: usize) -> String {
        match (&self.destinataires, self.transfert) {
            _ if self.supprime => if restes > 0 { format!("still on {restes}") } else { String::new() },
            (None, _) => "sending".to_owned(),
            (Some(d), _) if d.is_empty() => "not received".to_owned(),
            (Some(d), _) if self.recus.len() >= d.len() => "received".to_owned(),
            (_, Some(part)) => format!("sending {:.0}%", part * 100.0),
            (Some(d), None) => format!("received {}/{}", self.recus.len(), d.len()),
        }
    }

    fn actions(&self) -> impl Iterator<Item = (&'static str, ImageSource<'static>, Genre)> {
        let supprimer = if self.auteur == Auteur::Moi { "Delete for everyone" } else { "Delete for me" };
        let copiable = !self.est_image && self.carton.is_none();
        [
            Some(("Reply", icone::repondre(), Genre::Discret)),
            copiable.then(|| ("Copy", icone::copier(), Genre::Discret)),
            Some((supprimer, icone::supprimer(), Genre::Danger)),
        ]
        .into_iter()
        .flatten()
    }

    fn agir(&self, libelle: &str) -> Option<Clic> {
        match libelle {
            "Reply" => Some(Clic::Repondre),
            "Copy" => {
                copier_un_moment(self.texte.to_string());
                None
            }
            _ => Some(Clic::Supprimer),
        }
    }

    /// Les boutons qui apparaissent sur le message survolé, ou atteint au clavier.
    fn outils(&self, ui: &Ui, reponse: &Response, bloc: Rect, survole: bool, ligne: f32) -> Option<Clic> {
        let identifiant = |rang: usize| reponse.id.with(("outil", rang));
        let au_clavier = ui.memory(|m| m.focused()).is_some_and(|f| f == reponse.id || (0..3).any(|rang| f == identifiant(rang)));
        if !survole && !au_clavier {
            return None;
        }
        let actions: Vec<_> = self.actions().collect();
        let coin = pos2(bloc.right() - OUTIL * actions.len() as f32, (ligne - 3.0).min(bloc.bottom() - OUTIL).max(bloc.top() - 4.0));
        let barre = Rect::from_min_size(coin, vec2(OUTIL * actions.len() as f32, OUTIL));
        ui.painter().rect(barre, 0.0, NOIR, trait_net(ui.ctx(), TRAIT), StrokeKind::Inside);
        let mut choisi = None;
        for (rang, (libelle, source, genre)) in actions.into_iter().enumerate() {
            let case = Rect::from_min_size(barre.min + vec2(OUTIL * rang as f32, 0.0), Vec2::splat(OUTIL));
            let outil = ui.interact(case, identifiant(rang), Sense::click());
            outil.widget_info(|| WidgetInfo::labeled(Role::Button, true, libelle));
            let survol = adoucir(ui.ctx().animate_bool(outil.id.with("survol"), outil.hovered() || outil.has_focus()));
            let (encre, fond) = if genre == Genre::Danger { (ROUGE, ROUGE) } else { (BLANC, BLANC) };
            ui.painter().rect_filled(case.with_max_x(case.left() + OUTIL * survol), 0.0, fond);
            peindre_icone(ui, source, case.center(), ICONE, encre.lerp_to_gamma(NOIR, survol));
            if outil.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(libelle).clicked() {
                choisi = self.agir(libelle);
            }
        }
        choisi
    }

    fn menu(&self, reponse: Response) -> Option<Clic> {
        let mut choisi = None;
        reponse.on_hover_cursor(CursorIcon::Default).context_menu(|ui| {
            for (libelle, _, genre) in self.actions() {
                if Bouton::new(libelle, genre).montrer(ui).clicked() {
                    choisi = self.agir(libelle);
                    ui.close();
                }
            }
        });
        choisi
    }
}

impl Carton {
    /// Renvoie vrai quand on veut entrer dans le groupe, ou l'ouvrir si on y est déjà.
    fn peindre(&self, ui: &mut Ui, cadre: Rect, lisible: f32, chiffre: &[u8], dedans: bool, ailleurs: bool) -> bool {
        const MARGE: f32 = 12.0;
        ui.painter().rect_stroke(cadre, 0.0, trait_net(ui.ctx(), GRIS), StrokeKind::Inside);
        let bouton = if dedans { Bouton::new("Open", Genre::Discret).encadre() } else { Bouton::new("Join group", Genre::Principal) };
        let dessous = cadre.height() > CARTON.y;
        let place = if dessous { Rect::from_min_max(cadre.left_bottom() + vec2(MARGE, -52.0), cadre.max - vec2(MARGE, MARGE)) } else { cadre.shrink(MARGE) };
        let disposition = egui::Layout::right_to_left(egui::Align::Center);
        let bouton = if dessous { bouton.large() } else { bouton };
        let appuye = ui.scope_builder(egui::UiBuilder::new().id_salt(("carton", ui.next_auto_id())).max_rect(place).layout(disposition), |ui| bouton.montrer(ui)).inner;
        let ligne = cadre.top() + CARTON.y / 2.0;
        peindre_icone(ui, icone::groupe(), pos2(cadre.left() + MARGE + ICONE / 2.0, ligne), ICONE, BLANC);
        let gauche = cadre.left() + MARGE + ICONE + 12.0;
        let largeur = if dessous { cadre.right() - MARGE } else { appuye.rect.left() - 12.0 } - gauche;
        let mut nom = LayoutJob::simple_singleline(self.nom.clone(), gras(14.5), BLANC);
        nom.wrap = egui::text::TextWrapping::truncate_at_width(largeur);
        let nom = ui.painter().layout_job(nom);
        peindre_message(ui.painter(), pos2(gauche, ligne - 2.0 - nom.size().y), &nom, chiffre, lisible, BLANC, GRIS);
        let detail = match (dedans, ailleurs) {
            (true, _) => "You're in this group".to_owned(),
            (_, true) => format!("Group invite, through {}", self.relais.trim_start_matches("wss://").trim_start_matches("ws://")),
            _ => "Group invite".to_owned(),
        };
        ecrire_ligne(ui, pos2(gauche, ligne + 2.0), Align2::LEFT_TOP, &detail, mono(12.5), GRIS, largeur);
        appuye.clicked()
    }
}

fn supprimes_en_toutes_lettres(combien: usize) -> String {
    if combien > 1 { format!("{combien} messages deleted") } else { "Message deleted".to_owned() }
}

/// Le message cité, sur une ligne. Renvoie vrai quand on clique dessus pour le retrouver.
fn peindre_citation(ui: &Ui, id: egui::Id, zone: Rect, citation: &Citation<'_>, lisible: f32, chiffre: &[u8]) -> bool {
    let lien = ui.interact(zone, id.with("citation"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    lien.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("In reply to {}: {}", citation.nom, if lisible > 0.5 { citation.texte } else { BROUILLE })));
    if ui.is_rect_visible(zone) {
        let encre = GRIS.lerp_to_gamma(BLANC, ui.ctx().animate_bool(lien.id.with("teinte"), lien.hovered() || lien.has_focus()));
        ui.painter().rect_filled(zone.with_max_x(zone.left() + 2.0), 0.0, encre);
        let nom = ecrire_ligne(ui, pos2(zone.left() + 10.0, zone.center().y), Align2::LEFT_CENTER, citation.nom, gras(12.5), encre, zone.width() * 0.4);
        peindre_extrait(ui, citation.texte, Rect::from_min_max(pos2(nom.right() + 10.0, zone.top()), zone.max), encre, lisible, chiffre);
    }
    lien.clicked()
}

/// Une ligne d'un message, qui redevient illisible en arrière-plan comme le message lui-même.
pub fn peindre_extrait(ui: &Ui, texte: &str, zone: Rect, encre: Color32, lisible: f32, chiffre: &[u8]) {
    let une_ligne = Zeroizing::new(texte.split_whitespace().take(60).collect::<Vec<_>>().join(" "));
    let mut travail = LayoutJob::simple_singleline(une_ligne.to_string(), mono(12.5), encre);
    travail.wrap = egui::text::TextWrapping::truncate_at_width(zone.width());
    let galley = ui.painter().layout_job(travail);
    peindre_message(ui.painter(), pos2(zone.left(), zone.center().y - galley.size().y / 2.0), &galley, chiffre, lisible, encre, GRIS);
}

/// Une image en route : ses cases s'allument à mesure que les morceaux arrivent.
fn peindre_reception(ui: &Ui, id: egui::Id, rect: Rect, part: f32) {
    const CASE: f32 = 16.0;
    ui.painter().rect_stroke(rect, 0.0, trait_net(ui.ctx(), TRAIT), StrokeKind::Inside);
    let (colonnes, rangees) = ((rect.width() / CASE) as usize, ((rect.height() - 34.0) / CASE) as usize);
    let marge = vec2(rect.width() - colonnes as f32 * CASE, 16.0) / 2.0;
    let part = ui.ctx().animate_value_with_time(id.with("reception"), part, ui.style().animation_time);
    for rang in 0..colonnes * rangees {
        let centre = rect.min + marge + vec2((rang % colonnes) as f32 + 0.5, (rang / colonnes) as f32 + 0.5) * CASE;
        let allumee = rang as f32 / ((colonnes * rangees) as f32) < part;
        peindre_octet(ui.painter(), centre, 15.0, brasser(rang as u64 * 7919 + 13), if allumee { GRIS } else { ETEINT });
    }
    ui.painter().text(rect.left_bottom() + vec2(12.0, -10.0), Align2::LEFT_BOTTOM, format!("Image, {:.0}%", part * 100.0), mono(12.5), GRIS);
}
