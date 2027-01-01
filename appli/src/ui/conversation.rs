//! L'écran de discussion : les présents, les messages, la saisie.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{
    self, Align, Align2, ColorImage, CursorIcon, Event, Frame, Key, KeyboardShortcut, Margin, Modifiers, Panel, Rect, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui, UiBuilder, UserAttentionType, Vec2, ViewportCommand, WidgetInfo, Role, pos2, vec2,
};
use zeroize::{Zeroize, Zeroizing};

use super::images::{Images, Vue};
use super::matrice::{TAILLE_NOM, brasser, peindre_attente, peindre_empreinte, peindre_message, peindre_nom, peindre_octet};
use super::panneaux::{Panneau, Suite};
use super::presse::copier_un_moment;
use super::theme::*;
use crate::adresse::Adresse;
use crate::coffre::{Coffre, hasard};
use crate::photo::{Photo, Source};
use crate::pseudo::meme_nom;
use crate::reseau::{Acces, Evenement, IdMembre, Lien, Ordre, Reseau};
use crate::session::TEXTE_MAX;

const BILLETS_MAX: usize = 500;
const LETTRES_MAX: usize = 300_000;
/// Les alertes partent du fil en dernier, sauf si quelqu'un en provoque sans fin.
const ALERTES_MAX: usize = 50;
/// Une grande image prend une dizaine de mégaoctets une fois ouverte.
const IMAGES_MAX: usize = 16;
/// Une rafale de changements de pseudo ne doit ni user la clé USB, ni figer la fenêtre à chaque écriture.
const DELAI_ECRITURE: Duration = Duration::from_secs(30);
/// Le billet qui dit chez qui la conversation est effacée.
const NUMERO_BRULAGE: u64 = u64::MAX;
const LARGEUR_COTE: f32 = 224.0;
const LARGEUR_DEUX_COLONNES: f32 = 760.0;
const HAUTEUR_BARRE: f32 = 52.0;
const BORD: f32 = 20.0;
const VEILLE: Duration = Duration::from_secs(10 * 60);
const CONTROLE_VEILLE: Duration = Duration::from_secs(5);
const GROUPE: Duration = Duration::from_secs(120);
const LECTEURS_MAX: usize = 256;

fn champ_message() -> egui::Id {
    egui::Id::unique("saisie-message")
}

fn signaler(ctx: &egui::Context) {
    if ctx.input(|i| !i.focused || i.viewport().visible() == Some(false)) {
        ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(UserAttentionType::Informational));
    }
}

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

impl Auteur {
    /// Le pseudo peut avoir changé depuis : seule la clé compte.
    fn meme_personne(&self, autre: &Self) -> bool {
        match (self, autre) {
            (Self::Membre { cle, .. }, Self::Membre { cle: autre, .. }) => cle == autre,
            _ => self == autre,
        }
    }
}

struct Billet {
    numero: u64,
    auteur: Auteur,
    texte: Zeroizing<String>,
    chiffre: Vec<u8>,
    heure: String,
    arrive: Instant,
    destinataires: Option<Vec<IdMembre>>,
    recus: Vec<IdMembre>,
    /// Créé comme image : une image ne peut pas prendre la place d'un message déjà lu en reprenant son numéro.
    est_image: bool,
    image: Option<Vue>,
    /// Part de l'image déjà passée, tant que le transfert dure.
    transfert: Option<f32>,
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
    a_enregistrer: Option<Instant>,
    /// Tous ceux qui ont pu lire depuis le dernier brûlage, même repartis.
    lecteurs: Vec<([u8; 32], String)>,
    /// Ceux qui n'ont pas encore confirmé avoir tout effacé.
    a_bruler: Vec<([u8; 32], String)>,
    /// Trop d'inconnus sont passés, et l'utilisateur le sait.
    foule_signalee: bool,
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
            a_enregistrer: None,
            lecteurs: Vec::new(),
            a_bruler: Vec::new(),
            foule_signalee: false,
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
        self.deposer_image(ui);
        self.ouvrir_panneau(ui);
        if verrouiller { Sortie::Verrouiller(None) } else { Sortie::Rester }
    }

    /// Tourne aussi quand la fenêtre est cachée : sans ça, le chat resterait ouvert derrière les autres fenêtres.
    pub fn veiller(&mut self, ctx: &egui::Context) -> Sortie {
        self.ecouter(ctx);
        if self.a_enregistrer.is_some_and(|depuis| depuis.elapsed() >= DELAI_ECRITURE) {
            self.enregistrer();
        }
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
                    if matches!(lien, Lien::Coupe { .. }) {
                        self.interrompre(None);
                    }
                    self.lien = lien;
                    self.lien_depuis = Instant::now();
                }
                Evenement::Arrivee { id, cle, pseudo } => self.accueillir(id, cle, pseudo),
                Evenement::Depart { id } => {
                    if let Some(parti) = self.retirer(id) {
                        self.noter(format!("{} a quitté le salon", parti.pseudo));
                    }
                }
                Evenement::Rompu { id } => {
                    if let Some(parti) = self.retirer(id) {
                        self.alerter(format!("{} est coupé de toi : une trame illisible est arrivée à son nom. Il doit se reconnecter", parti.pseudo));
                    }
                }
                Evenement::TropBavard { id } => {
                    if let Some(present) = self.presents.iter().find(|p| p.id == id) {
                        self.alerter(format!("{} envoie trop vite, une partie de ses messages est ignorée", present.pseudo));
                    }
                }
                Evenement::Message { de, id, texte, chiffre } => {
                    let Some(auteur) = self.auteur(de) else { continue };
                    self.ajouter(Billet { numero: id, chiffre, ..Billet::new(auteur, texte.chars().take(TEXTE_MAX).collect()) });
                    signaler(ctx);
                }
                Evenement::Parti { id, chiffre, destinataires } => {
                    if let Some(billet) = self.billet(&Auteur::Moi, id) {
                        billet.chiffre = chiffre;
                        billet.destinataires = Some(destinataires);
                    }
                }
                Evenement::Recu { de, id } => {
                    if let Some(billet) = self.billet(&Auteur::Moi, id)
                        && billet.destinataires.as_ref().is_some_and(|d| d.contains(&de))
                        && !billet.recus.contains(&de)
                    {
                        billet.recus.push(de);
                    }
                }
                Evenement::Transfert { de, id, part } => {
                    let Some(auteur) = de.map_or(Some(Auteur::Moi), |de| self.auteur(de)) else { continue };
                    let transfert = (part < 1.0).then_some(part);
                    match self.billet_image(&auteur, id) {
                        Some(billet) => billet.transfert = transfert,
                        None if de.is_some() => self.ajouter(Billet { numero: id, est_image: true, transfert, ..Billet::new(auteur, "Image".into()) }),
                        None => {}
                    }
                }
                Evenement::Image { de, id, pixels, chiffre } => {
                    let Some(auteur) = self.auteur(de) else { continue };
                    self.recevoir_image(auteur, id, pixels, chiffre);
                    signaler(ctx);
                }
                Evenement::Efface { par } => {
                    let qui = self.presents.iter().find(|p| p.id == par).map_or_else(|| "Un membre".to_owned(), |p| p.pseudo.clone());
                    self.vider(ctx);
                    self.noter(format!("{qui} a brûlé la conversation"));
                }
                Evenement::EffaceChez { cle } => {
                    self.a_bruler.retain(|(sienne, _)| *sienne != cle);
                    self.ecrire_brulage();
                }
            }
        }
    }

    fn auteur(&self, id: IdMembre) -> Option<Auteur> {
        self.presents.iter().find(|p| p.id == id).map(|p| Auteur::Membre { cle: p.cle, pseudo: p.pseudo.clone(), usurpe: p.usurpe })
    }

    fn billet(&mut self, auteur: &Auteur, numero: u64) -> Option<&mut Billet> {
        self.billets.iter_mut().rev().find(|b| b.numero == numero && b.auteur.meme_personne(auteur))
    }

    fn billet_image(&mut self, auteur: &Auteur, numero: u64) -> Option<&mut Billet> {
        self.billets.iter_mut().rev().find(|b| b.est_image && b.numero == numero && b.auteur.meme_personne(auteur))
    }

    fn retirer(&mut self, id: IdMembre) -> Option<Present> {
        let place = self.presents.iter().position(|p| p.id == id)?;
        let parti = self.presents.remove(place);
        self.interrompre(Some(parti.cle));
        Some(parti)
    }

    /// Les images en route ne finiront pas : celles de ce membre, ou toutes si le lien est coupé.
    fn interrompre(&mut self, de: Option<[u8; 32]>) {
        for billet in self.billets.iter_mut().filter(|b| b.transfert.is_some()) {
            match &billet.auteur {
                Auteur::Membre { cle, .. } if de.is_none_or(|de| de == *cle) => {
                    billet.texte = Zeroizing::new("Image interrompue".into());
                    billet.transfert = None;
                }
                Auteur::Moi if de.is_none() => billet.transfert = None,
                _ => {}
            }
        }
    }

    fn recevoir_image(&mut self, auteur: Auteur, numero: u64, pixels: Option<Arc<ColorImage>>, chiffre: Vec<u8>) {
        let vue = pixels.map(Vue::new);
        let texte = if vue.is_some() { "Image" } else { "Image illisible, refusée" };
        let neuf = Billet { numero, chiffre, est_image: true, image: vue, ..Billet::new(auteur, texte.into()) };
        match self.billet_image(&neuf.auteur, numero).filter(|b| b.transfert.is_some()) {
            Some(billet) => *billet = Billet { heure: std::mem::take(&mut billet.heure), ..neuf },
            None => self.ajouter(neuf),
        }
        self.limiter_images();
    }

    fn limiter_images(&mut self) {
        let trop = self.billets.iter().filter(|b| b.image.is_some()).count().saturating_sub(IMAGES_MAX);
        for billet in self.billets.iter_mut().filter(|b| b.image.is_some()).take(trop) {
            billet.image = None;
            billet.texte = Zeroizing::new(format!("Image retirée, seules les {IMAGES_MAX} dernières restent ouvertes"));
        }
    }

    /// Efface les messages. Les alertes restent : sinon, un imposteur effacerait la sienne en brûlant tout. La liste de ceux
    /// qui n'ont pas confirmé ton brûlage reste aussi.
    fn vider(&mut self, ctx: &egui::Context) {
        let en_attente = !self.a_bruler.is_empty();
        self.billets.retain(|b| b.est_alerte() || en_attente && b.numero == NUMERO_BRULAGE && b.auteur == Auteur::Systeme { alerte: false });
        self.lecteurs = self.presents.iter().map(|p| (p.cle, p.pseudo.clone())).collect();
        if matches!(self.panneau, Some(Panneau::Agrandie(_))) {
            self.panneau = None;
        }
        oublier_historique(ctx, champ_message());
        liberer_images(ctx);
    }

    fn bruler(&mut self, ctx: &egui::Context) {
        let mut chez = std::mem::take(&mut self.lecteurs);
        for (cle, pseudo) in std::mem::take(&mut self.a_bruler) {
            if !chez.iter().any(|(sienne, _)| *sienne == cle) {
                chez.push((cle, pseudo));
            }
        }
        self.reseau.ordonner(Ordre::Effacer { chez: chez.iter().map(|(cle, _)| *cle).collect() });
        self.billets.clear();
        self.vider(ctx);
        if chez.is_empty() {
            return self.noter("Tu as brûlé la conversation".into());
        }
        self.ajouter(Billet { numero: NUMERO_BRULAGE, ..Billet::new(Auteur::Systeme { alerte: false }, String::new()) });
        self.a_bruler = chez;
        self.ecrire_brulage();
    }

    /// Dire « c'est brûlé » ne suffit pas : un membre coupé du relais garde tout à l'écran jusqu'à son retour.
    fn ecrire_brulage(&mut self) {
        let texte = if self.a_bruler.is_empty() {
            "Tu as brûlé la conversation, chez tout le monde".to_owned()
        } else {
            let noms: Vec<_> = self.a_bruler.iter().map(|(_, pseudo)| pseudo.as_str()).collect();
            format!("Tu as brûlé la conversation. Pas encore confirmé chez {}", noms.join(", "))
        };
        if let Some(billet) = self.billet(&Auteur::Systeme { alerte: false }, NUMERO_BRULAGE) {
            billet.texte = Zeroizing::new(texte);
        }
    }

    fn accueillir(&mut self, id: IdMembre, cle: [u8; 32], pseudo: String) {
        let connu = self.presents.iter().position(|p| p.id == id && p.cle == cle);
        if connu.is_some_and(|place| self.presents[place].pseudo == pseudo) {
            return;
        }
        let usurpe = self.suspect(&cle, &pseudo);
        self.lecteurs.retain(|(sienne, _)| *sienne != cle);
        let contenu = &self.coffre.contenu;
        let complet = self.lecteurs.len() >= LECTEURS_MAX;
        if cle != contenu.cle_publique && (!complet || contenu.verifie(&cle)) {
            self.lecteurs.push((cle, pseudo.clone()));
        }
        if (complet || contenu.carnet_plein(&cle)) && !std::mem::replace(&mut self.foule_signalee, true) {
            self.alerter("Trop d'inconnus sont passés dans ce salon, aparte ne peut plus tous les retenir. Vérifie les adresses, ou change de salon dans les réglages".into());
        }
        if let Some(place) = connu {
            let present = &mut self.presents[place];
            let ancien = std::mem::replace(&mut present.pseudo, pseudo.clone());
            present.usurpe = usurpe;
            if usurpe {
                return self.alerter(format!("{ancien} prend le nom {pseudo}, que tu connais avec une autre adresse. Vérifie-la avant de lui parler"));
            }
            self.noter(format!("{ancien} s'appelle maintenant {pseudo}"));
            return self.retenir(cle, &pseudo);
        }
        if cle == self.coffre.contenu.cle_publique {
            self.alerter("Ta propre adresse vient de se connecter au salon : une copie de ta clé circule, ou le relais te renvoie tes messages".into());
        }
        // Après une coupure, l'ancienne connexion traîne un instant : la nouvelle la remplace.
        self.presents.retain(|p| p.id != id && p.cle != cle);
        if usurpe {
            self.alerter(format!("{pseudo} a rejoint le salon sous un nom que tu connais, avec une autre adresse. Vérifie-la avant de lui parler"));
        } else {
            if self.coffre.contenu.inviteur == Some(Adresse::de_cle(&cle)) {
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

    fn suspect(&self, cle: &[u8; 32], pseudo: &str) -> bool {
        let contenu = &self.coffre.contenu;
        let deja_vu = contenu.connus.iter().any(|c| c.cle == *cle && meme_nom(&c.pseudo, pseudo));
        // Un présent peut manquer au carnet quand celui-ci est plein.
        contenu.usurpe(cle, pseudo) || *cle != contenu.cle_publique && !deja_vu && self.presents.iter().any(|p| !p.usurpe && p.cle != *cle && meme_nom(&p.pseudo, pseudo))
    }

    fn retenir(&mut self, cle: [u8; 32], pseudo: &str) {
        if self.coffre.contenu.retenir(cle, pseudo, None) {
            self.a_enregistrer.get_or_insert_with(Instant::now);
        }
    }

    fn enregistrer(&mut self) {
        self.a_enregistrer = None;
        if let Err(erreur) = self.coffre.enregistrer() {
            self.alerter(erreur.to_string());
        }
    }

    fn ajouter(&mut self, billet: Billet) {
        self.billets.push(billet);
        let mut lettres: usize = self.billets.iter().map(|b| b.texte.len()).sum();
        while self.billets.len() > BILLETS_MAX || lettres > LETTRES_MAX {
            let trop_d_alertes = self.billets.iter().filter(|b| b.est_alerte()).count() > ALERTES_MAX;
            let place = self.billets.iter().position(|b| b.est_alerte() == trop_d_alertes).unwrap_or(0);
            lettres -= self.billets.remove(place).texte.len();
        }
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
        const PLACE_BOUTON: f32 = 144.0;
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
                        .id(champ_message())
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
        if Bouton::new("Envoyer une image", Genre::Discret).icone_seule(icone::image()).actif(!seul).montrer(ui).clicked() {
            self.choisir_image(ui, None);
        }
        if envoyer && pret {
            self.envoyer();
            oublier_historique(ui.ctx(), champ_message());
        }
    }

    fn choisir_image(&mut self, ui: &Ui, source: Option<Source>) {
        let mut images = match self.panneau.take() {
            Some(Panneau::Images(images)) => images,
            _ => Box::new(Images::new(ui, self.coffre.dossier())),
        };
        if let Some(source) = source {
            images.preparer(ui, source);
        }
        self.panneau = Some(Panneau::Images(images));
    }

    /// Une image glissée sur la fenêtre, ou collée.
    fn deposer_image(&mut self, ui: &mut Ui) {
        let (survol, depot) = ui.input(|i| {
            let collee = i.events.iter().find_map(|e| if let Event::PasteImage(pixels) = e { Some(Source::Pixels(pixels.clone())) } else { None });
            (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.first().map(|f| Source::Fichier(f.path().to_owned())).or(collee))
        });
        let seul = self.presents.is_empty();
        if survol {
            let zone = ui.ctx().content_rect();
            let peintre = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("depot")));
            peintre.rect_filled(zone, 0.0, NOIR.gamma_multiply(0.88));
            peintre.rect_stroke(zone.shrink(12.0), 0.0, Stroke::new(1.0, if seul { GRIS } else { BLANC }), egui::StrokeKind::Inside);
            let consigne = if seul { "Personne n'est là pour la recevoir" } else { "Lâche l'image pour la préparer" };
            peintre.text(zone.center(), Align2::CENTER_CENTER, consigne, gras(18.0), if seul { GRIS } else { BLANC });
        }
        if !seul && let Some(source) = depot && matches!(self.panneau, None | Some(Panneau::Images(_))) {
            self.choisir_image(ui, Some(source));
        }
    }

    fn envoyer_image(&mut self, photo: Photo) {
        let Some(numero) = self.numeroter() else { return };
        self.reseau.ordonner(Ordre::Image { id: numero, jpeg: photo.jpeg });
        let image = Some(Vue::new(photo.pixels));
        self.ajouter(Billet { numero, est_image: true, image, transfert: Some(0.0), ..Billet::new(Auteur::Moi, "Image".into()) });
        self.limiter_images();
    }

    fn numeroter(&mut self) -> Option<u64> {
        let octets = hasard::<8>().ok();
        if octets.is_none() {
            self.alerter("Le générateur aléatoire du système ne répond pas".into());
        }
        octets.map(u64::from_le_bytes)
    }

    fn envoyer(&mut self) {
        let Some(numero) = self.numeroter() else { return };
        let message = self.saisie.trim().to_owned();
        self.saisie.zeroize();
        self.reseau.ordonner(Ordre::Envoyer { id: numero, texte: message.clone() });
        self.ajouter(Billet { numero, ..Billet::new(Auteur::Moi, message) });
    }

    fn attentif(&self, ui: &Ui) -> bool {
        ui.input(|i| i.focused) || !self.coffre.contenu.brouiller_en_arriere_plan
    }

    fn fil(&mut self, ui: &mut Ui) {
        let attentif = self.attentif(ui);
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
                    let verifie = matches!(&billet.auteur, Auteur::Membre { cle, usurpe: false, .. } if self.coffre.contenu.verifie(cle));
                    match billet.peindre(ui, suite, meme_minute, lisible, verifie) {
                        Clic::Aucun => {}
                        Clic::Image(vue) => ouvrir = Some(Panneau::Agrandie(vue)),
                        Clic::Auteur => {
                            ouvrir = Some(match &billet.auteur {
                                Auteur::Membre { cle, pseudo, usurpe } => Panneau::membre(*cle, pseudo, *usurpe),
                                _ => Panneau::membre(self.coffre.contenu.cle_publique, &self.coffre.contenu.pseudo, false),
                            });
                        }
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
        let lisible = self.attentif(ui);
        let suite = panneau.montrer(ui, &mut self.coffre, self.presents.len(), lisible);
        match suite {
            Suite::Rester => self.panneau = Some(panneau),
            Suite::Fermer => {}
            Suite::Pseudo => {
                self.reseau.ordonner(Ordre::Pseudo(self.coffre.contenu.pseudo.clone()));
                self.panneau = Some(panneau);
            }
            Suite::Confiance(cle) => {
                let contenu = &self.coffre.contenu;
                // Vérifier quelqu'un peut aussi démasquer un autre présent qui porte le même nom.
                for present in &mut self.presents {
                    present.usurpe = contenu.usurpe(&present.cle, &present.pseudo);
                }
                for billet in &mut self.billets {
                    if let Auteur::Membre { cle: sienne, pseudo, usurpe } = &mut billet.auteur && *sienne == cle {
                        *usurpe = contenu.usurpe(&cle, pseudo);
                    }
                }
                self.panneau = Some(panneau);
            }
            Suite::Image(photo) => self.envoyer_image(photo),
            Suite::Reconnecter => {
                self.presents.clear();
                self.billets.clear();
                self.lecteurs.clear();
                self.a_bruler.clear();
                self.foule_signalee = false;
                self.lien = Lien::Connexion;
                self.reseau = connecter(ui.ctx(), &self.coffre);
            }
            Suite::Bruler => self.bruler(ui.ctx()),
        }
    }
}

impl Drop for Conversation {
    fn drop(&mut self) {
        self.saisie.zeroize();
        if self.a_enregistrer.is_some() {
            // La clé a pu être retirée : il n'y a plus d'écran pour le dire, et seuls des pseudos sont perdus.
            let _ = self.coffre.enregistrer();
        }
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
        Confiance::Usurpe => (ROUGE, "autre adresse".to_owned()),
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

enum Clic {
    Aucun,
    Auteur,
    Image(Vue),
}

const IMAGE_MAX: Vec2 = vec2(360.0, 280.0);
const IMAGE_ATTENDUE: Vec2 = vec2(200.0, 112.0);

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
            recus: Vec::new(),
            est_image: false,
            image: None,
            transfert: None,
        }
    }

    fn est_alerte(&self) -> bool {
        self.auteur == Auteur::Systeme { alerte: true }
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

    fn peindre(&self, ui: &mut Ui, suite: bool, meme_minute: bool, lisible: f32, verifie: bool) -> Clic {
        const PLACE_SUIVI: f32 = 96.0;
        const BADGE: f32 = 15.0;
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
        let place_texte = (largeur - colonnes.texte - place_suivi).min(680.0);
        let galley = composer_texte(ui, &self.texte, couleur, place_texte);
        let cadre_image = match &self.image {
            Some(vue) => Some(vue.ajuster(IMAGE_MAX.min(vec2(place_texte, IMAGE_MAX.y)))),
            None => self.transfert.map(|_| IMAGE_ATTENDUE),
        };
        let corps = cadre_image.map_or(galley.size().y, |taille| taille.y + 8.0);
        let haut = if suite { 2.0 } else { 12.0 };
        let entete = if colonnes.empilees && !suite && !systeme { 22.0 } else { 0.0 };
        let pied = if colonnes.empilees && moi { 18.0 } else { 0.0 };
        let (rect, reponse) = ui.allocate_exact_size(vec2(largeur, haut + entete + corps + pied), if systeme { Sense::hover() } else { Sense::click() });
        let mut place_nom = None;
        let origine = pos2(rect.left() + colonnes.texte, rect.top() + haut + entete);
        let place_badge = if verifie { BADGE + 6.0 } else { 0.0 };
        if ui.is_rect_visible(rect) {
            // Première ligne de texte : l'heure, le pseudo et le suivi s'alignent dessus.
            let ligne = rect.top() + haut + 11.0;
            if colonnes.empilees {
                if !suite && !systeme {
                    let nom = ecrire_ligne(ui, pos2(rect.left() + BORD, ligne), Align2::LEFT_CENTER, pseudo, gras(14.5), couleur_nom, colonnes.nom - place_badge);
                    ui.painter().text(pos2(nom.right() + 10.0 + place_badge, ligne), Align2::LEFT_CENTER, &self.heure, mono(12.5), GRIS);
                    if verifie {
                        peindre_icone(ui, icone::verifie(), pos2(nom.right() + 6.0 + BADGE / 2.0, ligne), BADGE, BLANC);
                    }
                    place_nom = Some(nom);
                }
            } else {
                if !meme_minute {
                    ui.painter().text(pos2(rect.left() + BORD, ligne), Align2::LEFT_CENTER, &self.heure, mono(12.5), GRIS);
                }
                if !suite && !systeme {
                    let droite = rect.left() + colonnes.texte - 28.0;
                    place_nom = Some(ecrire_ligne(ui, pos2(droite, ligne), Align2::RIGHT_CENTER, pseudo, gras(14.5), couleur_nom, colonnes.nom));
                    if verifie {
                        peindre_icone(ui, icone::verifie(), pos2(droite + 6.0 + BADGE / 2.0, ligne), BADGE, BLANC);
                    }
                }
            }
            let part = self.avancee(ui) * lisible;
            // Mes propres messages partent en clair de mon clavier : ils n'ont rien à déchiffrer à l'arrivée.
            let part = if moi { lisible } else { part };
            match (&self.image, cadre_image) {
                (Some(vue), Some(taille)) => vue.peindre(ui.painter(), Rect::from_min_size(origine + vec2(0.0, 2.0), taille), part, &self.chiffre),
                (None, Some(taille)) => peindre_reception(ui, reponse.id, Rect::from_min_size(origine + vec2(0.0, 2.0), taille), self.transfert.unwrap_or_default()),
                _ => peindre_message(ui.painter(), origine, &galley, &self.chiffre, part, couleur, GRIS),
            }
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
        let agrandie = self.image.as_ref().zip(cadre_image).filter(|(_, taille)| {
            let image = ui.interact(Rect::from_min_size(origine + vec2(0.0, 2.0), *taille), reponse.id.with("image"), Sense::click());
            image.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Agrandir l'image de {pseudo}")));
            if image.has_focus() {
                ui.painter().rect_stroke(image.rect.expand(3.0), 0.0, Stroke::new(1.0, GRIS), egui::StrokeKind::Inside);
            }
            image.on_hover_cursor(CursorIcon::ZoomIn).clicked()
        });
        if systeme {
            reponse.widget_info(|| WidgetInfo::labeled(Role::Label, true, self.texte.as_str()));
        } else {
            self.menu(reponse);
        }
        match agrandie {
            Some((vue, _)) => Clic::Image(vue.clone()),
            None if fiche => Clic::Auteur,
            None => Clic::Aucun,
        }
    }

    fn suivi(&self) -> String {
        match (&self.destinataires, self.transfert) {
            (None, _) => "envoi".to_owned(),
            (Some(d), _) if d.is_empty() => "non reçu".to_owned(),
            (Some(d), _) if self.recus.len() >= d.len() => "reçu".to_owned(),
            (_, Some(part)) => format!("envoi {:.0} %", part * 100.0),
            (Some(d), None) => format!("reçu {}/{}", self.recus.len(), d.len()),
        }
    }

    fn menu(&self, reponse: egui::Response) {
        reponse.widget_info(|| WidgetInfo::labeled(Role::Label, true, self.texte.as_str()));
        if self.image.is_some() || self.transfert.is_some() {
            return;
        }
        reponse.on_hover_cursor(CursorIcon::Default).context_menu(|ui| {
            if Bouton::new("Copier le message", Genre::Discret).montrer(ui).clicked() {
                copier_un_moment(self.texte.to_string());
                ui.close();
            }
        });
    }
}

/// Une image en route : ses cases s'allument à mesure que les morceaux arrivent.
fn peindre_reception(ui: &Ui, id: egui::Id, rect: Rect, part: f32) {
    const CASE: f32 = 16.0;
    ui.painter().rect_stroke(rect, 0.0, Stroke::new(1.0, TRAIT), egui::StrokeKind::Inside);
    let (colonnes, rangees) = ((rect.width() / CASE) as usize, ((rect.height() - 34.0) / CASE) as usize);
    let marge = vec2(rect.width() - colonnes as f32 * CASE, 16.0) / 2.0;
    let part = ui.ctx().animate_value_with_time(id.with("reception"), part, ui.style().animation_time);
    for rang in 0..colonnes * rangees {
        let centre = rect.min + marge + vec2((rang % colonnes) as f32 + 0.5, (rang / colonnes) as f32 + 0.5) * CASE;
        let allumee = rang as f32 / ((colonnes * rangees) as f32) < part;
        peindre_octet(ui.painter(), centre, 15.0, brasser(rang as u64 * 7919 + 13), if allumee { GRIS } else { ETEINT });
    }
    ui.painter().text(rect.left_bottom() + vec2(12.0, -10.0), Align2::LEFT_BOTTOM, format!("Image, {:.0} %", part * 100.0), mono(12.5), GRIS);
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
