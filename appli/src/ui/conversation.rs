//! L'écran une fois le coffre ouvert : les trois onglets, et celui des messages avec ses personnes, ses groupes et sa saisie.

use std::ops::Range;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Event, Frame, Key, KeyboardShortcut, Margin, Modifiers, Order, Panel, Rect, RichText, ScrollArea, Sense, TextEdit,
    Ui, UiBuilder, WidgetInfo, Role, pos2, vec2,
};

use super::accueil::{self, Lieu, Pages, compter, ecrire_nom, en_tete, est_etroit};
use super::annonce::{Annonces, Origine, Quoi, a_le_clavier};
use super::barre::{self, deplacer_fenetre};
use super::cadre::{self, LARGEUR_COTE, LARGEUR_DEUX_COLONNES, LARGEUR_ETROITE, Noms, Onglet, Signe, dire_attente, peindre_compte, sans_trait};
use super::coffre_fort::CoffreFort;
use super::billet::{BORD, Marge, peindre_extrait};
use super::fil::{Fil, Present, connecter};
use super::images::Images;
use super::matrice::{TAILLE_NOM, peindre_empreinte, peindre_nom};
use super::panneaux::{self, Panneau, Situation, Suite};
use super::reglages::Reglages;
use super::theme::*;
use crate::adresse::Adresse;
use crate::coffre::{Coffre, Contenu, Groupe};
use crate::mentions;
use crate::photo::Source;
use crate::pseudo::TOUS;
use crate::reseau::{Lien, Ordre, Reseau};
use crate::session::TEXTE_MAX;

/// Une rafale de changements de pseudo ne doit ni user la clé USB, ni figer la fenêtre à chaque écriture.
const DELAI_ECRITURE: Duration = Duration::from_secs(30);
const VEILLE: Duration = Duration::from_secs(10 * 60);
const CONTROLE_VEILLE: Duration = Duration::from_secs(5);

fn champ_message() -> egui::Id {
    egui::Id::unique("saisie-message")
}

/// La ligne de ceux qui écrivent, entre les messages et la saisie.
pub const HAUTEUR_FRAPPE: f32 = 22.0;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Page {
    #[default]
    Messages,
    Coffre,
    Reglages,
}

const PAGES: [(Page, &str); 3] = [(Page::Messages, "Messages"), (Page::Coffre, "Vault"), (Page::Reglages, "Settings")];

pub enum Sortie {
    Rester,
    Verrouiller(Option<String>),
}

pub struct Conversation {
    pub coffre: Coffre,
    /// Dans le même ordre que les groupes du coffre.
    fils: Vec<Fil>,
    lieu: Lieu,
    pages: Pages,
    page: Page,
    panneau: Option<Panneau>,
    reglages: Reglages,
    /// Reste en vie derrière un autre onglet tant qu'un transfert n'est pas fini.
    coffre_fort: Option<Box<CoffreFort>>,
    derniere_action: Activite,
    annonces: Annonces,
    /// Le rang surligné dans la liste des « @ », et le « @ » dont la liste a été fermée.
    choix_ping: usize,
    ping_ferme: Option<usize>,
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
        let reseaux = coffre.contenu.groupes.iter().map(|groupe| connecter(ctx, &coffre.contenu, groupe)).collect();
        Self::avec_reseaux(ctx, coffre, reseaux)
    }

    pub fn avec_reseaux(ctx: &egui::Context, coffre: Coffre, reseaux: Vec<Reseau>) -> Self {
        reduire_animations(ctx, coffre.contenu.animations_reduites);
        assert_eq!(coffre.contenu.groupes.len(), reseaux.len(), "un lien par groupe");
        // Les fichiers d'une ancienne version n'attendent pas que l'onglet soit ouvert.
        let coffre_fort = coffre.contenu.fichiers_a_convertir.then(|| Box::new(CoffreFort::new(ctx, &coffre)));
        Self {
            reglages: Reglages::new(&coffre),
            fils: coffre.contenu.groupes.iter().zip(reseaux).map(|(groupe, reseau)| Fil::new(reseau, groupe.a_deux())).collect(),
            lieu: Lieu::Accueil,
            pages: Pages::default(),
            coffre,
            page: Page::default(),
            panneau: None,
            coffre_fort,
            derniere_action: Activite::maintenant(),
            annonces: Annonces::default(),
            choix_ping: 0,
            ping_ferme: None,
        }
    }

    /// La discussion à l'écran, s'il y en a une.
    pub fn fil(&self) -> Option<&Fil> {
        self.ouvert().map(|rang| &self.fils[rang])
    }

    pub fn lieu(&self) -> Lieu {
        self.lieu
    }

    fn ouvert(&self) -> Option<usize> {
        if let Lieu::Fil(rang) = self.lieu { Some(rang) } else { None }
    }

    pub fn coffre(&self) -> &Coffre {
        &self.coffre
    }

    pub fn montrer(&mut self, ui: &mut Ui) -> Sortie {
        if let verrouille @ Sortie::Verrouiller(_) = self.veiller(ui.ctx()) {
            return verrouille;
        }
        if ui.input(|i| !i.events.is_empty()) {
            self.derniere_action = Activite::maintenant();
        }

        let large = ui.max_rect().width() >= LARGEUR_DEUX_COLONNES;
        let haut = Panel::top("barre").exact_size(cadre::HAUTEUR_BARRE + barre::HAUTEUR);
        let verrouiller = sans_trait(haut).show(ui, |ui| self.barre(ui, large)).inner;
        match self.page {
            Page::Messages => self.messages(ui, large),
            Page::Coffre => self.coffre_fort(ui, large),
            Page::Reglages => {
                if large { cadre::colonne(ui, |ui| self.reglages.menu(ui)) } else { cadre::bandeau(ui, |ui| self.reglages.rangee(ui)) }
                let suite = self.reglages.montrer(ui, &mut self.coffre);
                self.suivre(ui.ctx(), suite);
            }
        }
        self.recevoir_depot(ui);
        self.ouvrir_panneau(ui);
        if let Some(secret) = self.annonces.montrer(ui.ctx())
            && let Some(rang) = self.coffre.contenu.groupes.iter().position(|g| g.secret == secret)
        {
            self.aller(ui.ctx(), Lieu::Fil(rang));
        }
        if verrouiller { Sortie::Verrouiller(None) } else { Sortie::Rester }
    }

    fn messages(&mut self, ui: &mut Ui, large: bool) {
        // Celui qu'on attendait est venu puis reparti : sa discussion dit la suite mieux que l'invitation.
        if let Lieu::Attente(rang) = self.lieu
            && !self.coffre.contenu.groupes[rang].en_attente()
            && self.fils[rang].presents.is_empty()
        {
            self.aller(ui.ctx(), Lieu::Fil(rang));
        }
        let suite = if large { cadre::colonne(ui, |ui| self.cote(ui)) } else { cadre::bandeau(ui, |ui| self.bandeau(ui)) };
        let attentif = self.attentif(ui);
        let contenu = &self.coffre.contenu;
        let choix = match self.lieu {
            Lieu::Accueil => accueil::accueil(ui, contenu, &self.fils),
            Lieu::Inviter => self.pages.inviter(ui, contenu, None, attentif),
            Lieu::Attente(rang) => match self.fils[rang].presents.first() {
                Some(present) => self.pages.arrivee(ui, contenu, rang, present),
                None => self.pages.inviter(ui, contenu, Some(rang), attentif),
            },
            Lieu::Groupes => accueil::groupes(ui, contenu, &self.fils),
            Lieu::InviterDans { rang, depuis_la_liste } => self.pages.inviter_dans(ui, contenu, &mut self.fils, rang, depuis_la_liste),
            Lieu::Fil(rang) => self.discuter(ui, rang),
        };
        if let Some(suite) = suite.or(choix) {
            self.suivre(ui.ctx(), suite);
        }
    }

    fn discuter(&mut self, ui: &mut Ui, rang: usize) -> Option<Suite> {
        let suite = cadre::entete(ui, |ui, place| self.entete(ui, place, rang));
        sans_trait(Panel::bottom("saisie")).show(ui, |ui| self.composer(ui, rang));
        let attentif = self.attentif(ui);
        let choix = egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| self.fils[rang].montrer(ui, &self.coffre, rang, attentif)).inner;
        suite.or(choix)
    }

    fn coffre_fort(&mut self, ui: &mut Ui, large: bool) {
        let lisible = self.attentif(ui);
        let coffre_fort = self.coffre_fort.get_or_insert_with(|| Box::new(CoffreFort::new(ui.ctx(), &self.coffre)));
        if large { cadre::colonne(ui, |ui| coffre_fort.menu(ui)) } else { cadre::bandeau(ui, |ui| coffre_fort.rangee(ui)) }
        coffre_fort.montrer(ui, lisible);
    }

    /// Tourne aussi quand la fenêtre est cachée : sans ça, le chat resterait ouvert derrière les autres fenêtres.
    pub fn veiller(&mut self, ctx: &egui::Context) -> Sortie {
        self.ecouter(ctx);
        self.annonces.veiller(ctx);
        if let Some(coffre_fort) = &mut self.coffre_fort {
            coffre_fort.veiller(ctx);
            if self.coffre.contenu.fichiers_a_convertir && coffre_fort.est_a_jour() {
                self.coffre.contenu.fichiers_a_convertir = false;
                // En cas d'échec, la prochaine ouverture revérifiera pour rien, sans dommage.
                let _ = self.coffre.enregistrer();
            }
        }
        for fil in &mut self.fils {
            if fil.a_enregistrer.is_some_and(|depuis| depuis.elapsed() >= DELAI_ECRITURE) {
                fil.enregistrer(&self.coffre);
            }
        }
        let inactif = self.derniere_action.depuis();
        if inactif >= VEILLE {
            return Sortie::Verrouiller(Some("Locked after 10 minutes of inactivity.".into()));
        }
        ctx.request_repaint_after(CONTROLE_VEILLE.min(VEILLE - inactif));
        Sortie::Rester
    }

    fn ecouter(&mut self, ctx: &egui::Context) {
        let plusieurs = self.fils.len() > 1;
        let (ouvert, page) = (self.ouvert(), self.page);
        for (rang, fil) in self.fils.iter_mut().enumerate() {
            let (nouvelles, vide) = fil.ecouter(&mut self.coffre, rang);
            if vide {
                if ouvert == Some(rang) && matches!(self.panneau, Some(Panneau::Agrandie(_))) {
                    self.panneau = None;
                }
                liberer_images(ctx);
            }
            for nouvelle in nouvelles {
                if ouvert != Some(rang) || page != Page::Messages {
                    fil.non_lus += 1;
                    fil.pings += usize::from(nouvelle.quoi == Quoi::Ping);
                }
                let groupe = &self.coffre.contenu.groupes[rang];
                let origine = Origine { secret: groupe.secret, nom: (plusieurs && !groupe.a_deux()).then(|| groupe.nom.clone()) };
                self.annonces.recevoir(ctx, &self.coffre.contenu, nouvelle, origine);
            }
            if vide {
                self.annonces.oublier_si(self.coffre.contenu.groupes[rang].secret, |cle, numero| !fil.contient(cle, numero));
            }
        }
    }

    pub fn ouvrir_page(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        self.page = page;
        self.panneau = None;
        // Un code à moitié tapé ne reste pas en mémoire derrière un autre onglet.
        self.reglages.reprendre(&self.coffre);
        // Revenir au coffre-fort retrouve son transfert, et sinon la liste à jour.
        self.coffre_fort.take_if(|coffre_fort| !coffre_fort.quitter());
        if let (Page::Messages, Some(rang)) = (page, self.ouvert()) {
            (self.fils[rang].non_lus, self.fils[rang].pings) = (0, 0);
        }
    }

    pub fn aller(&mut self, ctx: &egui::Context, lieu: Lieu) {
        self.ouvrir_page(Page::Messages);
        let lieu = match lieu {
            Lieu::Fil(rang) if self.coffre.contenu.groupes[rang].en_attente() => Lieu::Attente(rang),
            lieu => lieu,
        };
        if lieu == self.lieu {
            return;
        }
        if let Lieu::Attente(rang) = self.lieu
            && self.fils.get(rang).is_some_and(|fil| fil.a_enregistrer.is_some())
        {
            self.fils[rang].enregistrer(&self.coffre);
        }
        self.lieu = lieu;
        self.pages.ouvrir(lieu, &self.coffre.contenu);
        // Une image prête à partir ou un brûlage à confirmer concernaient l'autre discussion.
        self.panneau = None;
        (self.choix_ping, self.ping_ferme) = (0, None);
        if let Lieu::Fil(rang) = lieu {
            (self.fils[rang].non_lus, self.fils[rang].pings) = (0, 0);
        }
        // L'historique d'annulation d'une discussion ne doit pas resservir dans une autre.
        ctx.data_mut(|memoire| memoire.remove::<TextEditState>(champ_message()));
        ctx.memory_mut(|m| m.stop_text_input());
        ctx.request_repaint();
    }

    fn attentif(&self, ui: &Ui) -> bool {
        a_le_clavier(ui.ctx()) || !self.coffre.contenu.brouiller_en_arriere_plan
    }

    /// La barre du haut : le nom, les trois onglets, le verrou.
    fn barre(&mut self, ui: &mut Ui, large: bool) -> bool {
        const PAS: f32 = 2.5;
        deplacer_fenetre(ui, ui.max_rect());
        let rect = ui.max_rect().with_min_y(ui.max_rect().top() + barre::HAUTEUR);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, trait_net(ui.ctx(), TRAIT));
        if large {
            peindre_nom(ui.painter(), pos2(rect.left() + BORD, rect.center().y - TAILLE_NOM.1 * PAS / 2.0 - 1.0), PAS);
        }

        let attend = self.fils.iter().fold((0, 0), |(n, p), fil| (n + fil.non_lus, p + fil.pings));
        let transfert = self.coffre_fort.as_ref().filter(|_| self.page != Page::Coffre).and_then(|c| c.transfert());
        let liste = PAGES.map(|(page, nom)| Onglet {
            nom: nom.into(),
            icone: Some(match page {
                Page::Messages => icone::message(),
                Page::Coffre => icone::coffre_fort(),
                Page::Reglages => icone::reglages(),
            }),
            attend: if page == Page::Messages { attend } else { (0, 0) },
            droite: if page == Page::Coffre { transfert.map_or_else(String::new, |part| format!("{:.0}%", part * 100.0)) } else { String::new() },
            ..Default::default()
        });
        let ouverte = PAGES.iter().position(|(page, _)| *page == self.page).unwrap_or(0);
        let gauche = rect.left() + if large { LARGEUR_COTE } else { 4.0 };
        let place = Rect::from_min_max(pos2(gauche, rect.top()), pos2(rect.right(), rect.bottom() - 1.0));
        let noms = if large { Noms::Tous } else { Noms::Ouvert };
        let onglets = UiBuilder::new().id_salt("onglets").max_rect(place).layout(egui::Layout::left_to_right(Align::Center));
        if let Some(rang) = ui.scope_builder(onglets, |ui| cadre::onglets(ui, "pages", &liste, ouverte, noms)).inner {
            self.ouvrir_page(PAGES[rang].0);
        }
        let verrou = UiBuilder::new().id_salt("verrou").max_rect(rect.shrink2(vec2(12.0, 0.0))).layout(egui::Layout::right_to_left(Align::Center));
        ui.scope_builder(verrou, |ui| en_tete("Lock", Genre::Discret, icone::cadenas(), large).montrer(ui).clicked()).inner
    }

    /// Les personnes, dans l'ordre où on les lit : celles qu'on attend, celles qui sont là, puis les absentes.
    fn personnes(&self) -> Vec<(usize, Personne)> {
        let contenu = &self.coffre.contenu;
        let a_deux = contenu.groupes.iter().zip(&self.fils).enumerate().filter(|(_, (groupe, _))| groupe.a_deux());
        let mut liste: Vec<_> = a_deux.map(|(rang, (groupe, fil))| (rang, Personne::lire(contenu, groupe, fil))).collect();
        liste.sort_by_key(|(_, personne)| personne.etat as u8);
        liste
    }

    fn choisir(&self, rang: usize) -> Suite {
        Suite::Aller(Lieu::Fil(rang))
    }

    /// En petit, la colonne de gauche n'a pas la place : tout se suit sur une ligne, sauf l'accueil et les groupes, qui restent à gauche.
    fn bandeau(&mut self, ui: &mut Ui) -> Option<Suite> {
        let rect = ui.max_rect();
        let groupes = || self.fils.iter().zip(&self.coffre.contenu.groupes).enumerate().filter(|(_, (_, groupe))| !groupe.a_deux());
        let attend = groupes().fold((0, 0), |(n, p), (_, (fil, _))| (n + fil.non_lus, p + fil.pings));
        let fixes = [
            Onglet { nom: "Home".into(), icone: Some(icone::maison()), ..Default::default() },
            Onglet { nom: "All groups".into(), icone: Some(icone::groupe()), attend, ..Default::default() },
        ];
        let fixe = match self.lieu {
            Lieu::Accueil | Lieu::Inviter => 0,
            Lieu::Groupes => 1,
            _ => usize::MAX,
        };
        let gauche = UiBuilder::new().id_salt("fixes").max_rect(rect.with_max_y(rect.bottom() - 1.0)).layout(egui::Layout::left_to_right(Align::Center));
        let gauche = ui.scope_builder(gauche, |ui| cadre::onglets(ui, "fixes", &fixes, fixe, Noms::Aucun));
        if let Some(rang) = gauche.inner {
            return Some(Suite::Aller([Lieu::Accueil, Lieu::Groupes][rang]));
        }
        let bord = gauche.response.rect.right() + 4.0;
        ui.painter().vline(bord, rect.y_range(), trait_net(ui.ctx(), TRAIT));

        let personnes = self.personnes();
        let separe = !personnes.is_empty();
        let mut rangs = Vec::new();
        let mut liste = Vec::new();
        for (rang, personne) in personnes {
            rangs.push(rang);
            liste.push(Onglet {
                signe: Some(personne.signe()),
                verifie: personne.verifie,
                vif: personne.etat == Presence::La,
                attend: personne.attend,
                droite: String::new(),
                nom: personne.nom,
                ..Default::default()
            });
        }
        for (rang, (fil, groupe)) in groupes() {
            liste.push(Onglet {
                nom: groupe.nom.clone(),
                icone: matches!(fil.lien, Lien::Coupe { .. }).then(icone::alerte),
                attend: (fil.non_lus, fil.pings),
                vif: fil.non_lus > 0,
                separe: separe && rangs.len() == liste.len() && !rangs.iter().any(|rang| !self.fils[*rang].a_deux),
                ..Default::default()
            });
            rangs.push(rang);
        }
        let ouvert = match self.lieu {
            Lieu::Fil(rang) | Lieu::Attente(rang) | Lieu::InviterDans { rang, .. } => rangs.iter().position(|place| *place == rang).unwrap_or(usize::MAX),
            _ => usize::MAX,
        };
        let suite = UiBuilder::new().id_salt("fils").max_rect(rect.with_min_x(bord + 1.0));
        let choisi = ui.scope_builder(suite, |ui| cadre::rangee(ui, "fils", &liste, ouvert)).inner;
        choisi.map(|place| self.choisir(rangs[place]))
    }

    /// La discussion ouverte, qui mène à sa fiche, et ce qu'on peut en faire.
    fn entete(&mut self, ui: &mut Ui, place: Rect, rang: usize) -> Option<Suite> {
        let contenu = &self.coffre.contenu;
        let (groupe, fil) = (&contenu.groupes[rang], &self.fils[rang]);
        let etroit = est_etroit(ui.ctx());
        let verifie = groupe.correspondant().is_some_and(|cle| contenu.verifie(&cle));
        let usurpe = fil.a_deux && fil.presents.iter().any(|p| p.usurpe);
        let (fiche, inviter) = (Suite::Fiche, Suite::Aller(Lieu::InviterDans { rang, depuis_la_liste: false }));
        let mut suite = None;
        let boutons = UiBuilder::new().id_salt("actions").max_rect(place).layout(egui::Layout::right_to_left(Align::Center));
        let droite = ui.scope_builder(boutons, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let nommes = place.width() > LARGEUR_ETROITE;
            if en_tete("Burn", Genre::Danger, icone::bruler(), nommes).en_feu().montrer(ui).clicked() {
                suite = Some(Suite::Ouvrir(Panneau::Bruler));
            }
            if !fil.a_deux && en_tete("Invite", Genre::Discret, icone::inviter(), nommes).montrer(ui).clicked() {
                suite = Some(inviter);
            }
            if fil.a_deux && groupe.correspondant().is_some() && !verifie && en_tete("Verify", Genre::Discret, icone::bouclier(), nommes).montrer(ui).clicked() {
                suite = Some(Suite::Fiche);
            }
            ui.cursor().right()
        }).inner;
        let nom = contenu.titre(groupe);
        let etat = match (fil.a_deux, fil.presents.is_empty()) {
            (false, _) => compter(fil.presents.len()),
            (true, true) => "offline".to_owned(),
            (true, false) if usurpe => "different address".to_owned(),
            (true, false) if verifie || etroit => "online".to_owned(),
            (true, false) => "online, unverified".to_owned(),
        };
        let encre = if usurpe { ROUGE } else { GRIS };
        let galley = ui.painter().layout_no_wrap(etat.clone(), mono(12.5), encre);
        let largeur = (droite - place.left() - galley.size().x - 28.0).max(40.0);
        let texte = ecrire_nom(ui, place.left_center(), &nom, gras(19.0), BLANC, largeur, verifie && !usurpe);
        let sous = Rect::from_min_size(pos2(texte.right() + 12.0, place.center().y - galley.size().y / 2.0 + 1.0), galley.size());
        ui.painter().galley(sous.min, galley, encre);
        ui.interact(sous, ui.scope_id().with("etat"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, &etat));
        let lien = ui.interact(texte.expand2(vec2(6.0, 8.0)), ui.scope_id().with("fiche"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        lien.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Manage {nom}")));
        souligner_lien(ui, texte, &lien, BLANC);
        if lien.clicked() {
            suite = Some(if fil.a_deux { fiche } else { Suite::Ouvrir(Panneau::groupe(&self.coffre, rang)) });
        }
        suite
    }

    fn cote(&mut self, ui: &mut Ui) -> Option<Suite> {
        const BAS: f32 = 60.0;
        const VIDE: f32 = 30.0;
        let rect = ui.max_rect();
        let contenu = &self.coffre.contenu;
        let mut suite = None;
        ui.add_space(14.0);
        if cadre::ligne_menu(ui, icone::maison(), "Home", matches!(self.lieu, Lieu::Accueil | Lieu::Inviter), "") {
            suite = Some(Suite::Aller(Lieu::Accueil));
        }
        let personnes = self.personnes();
        let groupes: Vec<_> = contenu.groupes.iter().zip(&self.fils).enumerate().filter(|(_, (groupe, _))| !groupe.a_deux()).collect();
        // Les deux listes se partagent la place à égalité, la plus courte laisse le reste à l'autre.
        let besoin = |nombre: usize, ligne: f32| if nombre == 0 { VIDE } else { nombre as f32 * ligne };
        let (pour_elles, pour_eux) = (besoin(personnes.len(), 48.0), besoin(groupes.len(), 38.0));
        let libre = (rect.height() - 14.0 - 38.0 - 2.0 * 48.0 - 19.0 - 14.0 - BAS).max(76.0);
        let haut = pour_elles.min((libre / 2.0).max(libre - pour_eux));
        let bas = pour_eux.min(libre - haut);

        if rubrique(ui, "People", "Invite someone", false).1 {
            suite = Some(Suite::Aller(Lieu::Inviter));
        }
        ScrollArea::vertical().id_salt("personnes").max_height(haut).min_scrolled_height(0.0).auto_shrink([false, false]).show(ui, |ui| {
            if personnes.is_empty() {
                rien(ui, "No one yet");
            }
            for (rang, personne) in &personnes {
                let ouverte = matches!(self.lieu, Lieu::Fil(ici) | Lieu::Attente(ici) if ici == *rang);
                if personne.ligne(ui, ouverte) {
                    suite = Some(self.choisir(*rang));
                }
            }
        });
        ui.add_space(14.0);
        ui.painter().hline(rect.left() + BORD..=rect.right() - BORD, ui.cursor().top(), trait_net(ui.ctx(), TRAIT));
        ui.add_space(5.0);
        match rubrique(ui, "Groups", "New group", self.lieu == Lieu::Groupes) {
            (_, true) => suite = Some(Suite::Ouvrir(Panneau::nouveau(contenu))),
            (true, _) => suite = Some(Suite::Aller(Lieu::Groupes)),
            _ => {}
        }
        ScrollArea::vertical().id_salt("groupes").max_height(bas).min_scrolled_height(0.0).auto_shrink([false, false]).show(ui, |ui| {
            if groupes.is_empty() {
                rien(ui, "None yet");
            }
            for (rang, (groupe, fil)) in &groupes {
                let ouvert = matches!(self.lieu, Lieu::Fil(ici) | Lieu::InviterDans { rang: ici, .. } if ici == *rang);
                if ligne_groupe(ui, &groupe.nom, ouvert, fil.non_lus, fil.pings, matches!(fil.lien, Lien::Coupe { .. })) {
                    suite = Some(self.choisir(*rang));
                }
            }
        });

        let pied = Rect::from_min_max(pos2(rect.left(), rect.bottom() - BAS), pos2(rect.right() - 1.0, rect.bottom()));
        ui.painter().rect_filled(pied, 0.0, NOIR);
        ui.painter().hline(pied.x_range(), pied.top(), trait_net(ui.ctx(), TRAIT));
        let moi = Personne {
            nom: "Me".into(),
            cle: Some(contenu.cle_publique),
            etat: Presence::La,
            sous: Adresse::de_cle(&contenu.cle_publique).courte(),
            verifie: false,
            usurpe: false,
            coupe: false,
            attend: (0, 0),
        };
        if ui.scope_builder(UiBuilder::new().id_salt("moi").max_rect(pied.with_min_y(pied.top() + 1.0)), |ui| moi.ligne_de(ui, BAS - 1.0, false)).inner {
            suite = Some(Suite::Ouvrir(Panneau::membre(contenu.cle_publique, &contenu.pseudo, false)));
        }
        suite
    }

    fn etat_lien(&self, ui: &mut Ui, rang: usize) {
        let (message, couleur) = match &self.fils[rang].lien {
            Lien::Connecte => return,
            Lien::Connexion => ("Connecting to the relay.".to_owned(), GRIS),
            Lien::Coupe { raison, reprise } => {
                let reste = reprise.saturating_sub(self.fils[rang].lien_depuis.elapsed()).as_secs() + 1;
                ui.ctx().request_repaint_after_secs(1.0);
                (format!("{raison} Trying again in {reste} s."), ROUGE)
            }
        };
        Frame::NONE.inner_margin(Margin { left: BORD as i8, right: BORD as i8, top: 4, bottom: 10 }).show(ui, |ui| {
            if couleur == ROUGE { avertissement(ui, &message, couleur) } else { paragraphe(ui, &message, couleur) }
        });
    }

    /// Qui écrit. La place est toujours réservée : le fil ne saute pas quand quelqu'un commence.
    fn frappes(&mut self, ui: &mut Ui, marge: &Marge, rang: usize) {
        const PERIODE: f64 = 1.2;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HAUTEUR_FRAPPE), Sense::hover());
        let Some(texte) = self.fils[rang].frappes(ui.ctx()) else { return };
        let anime = ui.style().animation_time > 0.0;
        let temps = ui.input(|i| i.time);
        for point in 0..3 {
            let phase = ((temps / PERIODE - f64::from(point) * 0.16).fract() * std::f64::consts::TAU).sin().max(0.0) as f32;
            let niveau = if anime { phase } else { 0.5 };
            let centre = pos2(rect.left() + BORD + marge.signe / 2.0 + (point as f32 - 1.0) * 7.0, rect.center().y);
            ui.painter().circle_filled(centre, 2.0, TRAIT.lerp_to_gamma(BLANC, niveau));
        }
        if anime {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        let ligne = ecrire_ligne(ui, pos2(rect.left() + marge.texte, rect.center().y), Align2::LEFT_CENTER, &texte, mono(12.5), GRIS, rect.width() - marge.texte - BORD);
        ui.interact(ligne, ui.scope_id().with("frappes"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, texte.as_str()));
    }

    /// À qui on répond, avec de quoi y renoncer.
    fn citer(&mut self, ui: &mut Ui, marge: &Marge, rang: usize, lisible: bool) {
        let fil = &mut self.fils[rang];
        let Some(cite) = fil.reponse.and_then(|reference| fil.trouver(reference, &self.coffre.contenu)).filter(|b| !b.supprime) else {
            fil.reponse = None;
            return;
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        ui.painter().hline(rect.x_range(), rect.top() + 0.5, trait_net(ui.ctx(), TRAIT));
        peindre_icone(ui, icone::repondre(), pos2(rect.left() + BORD + marge.signe / 2.0, rect.center().y), ICONE, GRIS);
        let croix = Rect::from_center_size(pos2(rect.right() - 24.0, rect.center().y), vec2(34.0, 34.0));
        let debut = pos2(rect.left() + marge.texte, rect.center().y);
        let nom = ecrire_ligne(ui, debut, Align2::LEFT_CENTER, &format!("Reply to {}", cite.auteur.nom()), gras(12.5), BLANC, rect.width() * 0.45);
        let extrait = Rect::from_min_max(pos2(nom.right() + 12.0, rect.top()), pos2(croix.left() - 8.0, rect.bottom()));
        peindre_extrait(ui, cite.resume(), extrait, GRIS, f32::from(u8::from(lisible)), &cite.chiffre);
        let renoncer = ui.scope_builder(UiBuilder::new().max_rect(croix), |ui| Bouton::new("Cancel reply", Genre::Discret).icone_seule(icone::fermer()).montrer(ui).clicked()).inner;
        if renoncer || self.panneau.is_none() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.fils[rang].reponse = None;
        }
    }

    /// Ce que la liste des « @ » propose pour le mot en cours, s'il y en a un.
    fn pings_possibles(&self, ctx: &egui::Context, rang: usize) -> Option<(Range<usize>, Vec<String>)> {
        let fil = Some(&self.fils[rang]).filter(|fil| !fil.a_deux)?;
        let saisie = &fil.saisie;
        let curseur = TextEditState::load(ctx, champ_message())?.cursor.char_range()?.primary.index;
        let place = mentions::en_cours(saisie, curseur.into())?;
        let noms: Vec<&str> = fil.presents.iter().map(|p| p.pseudo.as_str()).collect();
        let proposes: Vec<String> = mentions::proposer(&saisie[place.start + 1..place.end], &noms).into_iter().map(str::to_owned).collect();
        (self.ping_ferme != Some(place.start) && !proposes.is_empty()).then_some((place, proposes))
    }

    fn poser_ping(&mut self, ctx: &egui::Context, rang: usize, place: Range<usize>, nom: &str) {
        let ajout = format!("@{nom} ");
        let saisie = &mut self.fils[rang].saisie;
        if saisie.chars().count() + ajout.chars().count() > TEXTE_MAX {
            return;
        }
        let curseur = saisie[..place.start].chars().count() + ajout.chars().count();
        saisie.replace_range(place, &ajout);
        let mut etat = TextEditState::load(ctx, champ_message()).unwrap_or_default();
        etat.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(curseur))));
        etat.store(ctx, champ_message());
        ctx.memory_mut(|m| m.request_focus(champ_message()));
        self.choix_ping = 0;
    }

    /// La liste au-dessus de la saisie. Renvoie le rang choisi à la souris.
    fn lister_pings(&self, ui: &Ui, presents: &[Present], bas: egui::Pos2, noms: &[String]) -> Option<usize> {
        const LIGNE: f32 = 32.0;
        let largeur = (ui.max_rect().right() - bas.x - BORD).min(300.0);
        // La hauteur se calcule : egui garderait celle de la liste précédente, et couperait les noms en plus.
        let hauteur = LIGNE * (noms.len() as f32).min(6.5);
        let zone = egui::Area::new(egui::Id::unique("pings")).order(Order::Foreground).fixed_pos(bas - vec2(0.0, hauteur + 2.0)).fade_in(false);
        let cadre = Frame::NONE.fill(NOIR).stroke(trait_net(ui.ctx(), GRIS));
        zone.show(ui.ctx(), |ui| {
            cadre.show(ui, |ui| {
                ui.set_width(largeur);
                ui.set_height(hauteur);
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut choisi = None;
                ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    for (rang, nom) in noms.iter().enumerate() {
                        let (rect, reponse) = ui.allocate_exact_size(vec2(largeur, LIGNE), Sense::click());
                        let actif = rang == self.choix_ping;
                        let (fond, encre) = if actif { (BLANC, NOIR) } else if reponse.hovered() { (TRAIT, BLANC) } else { (NOIR, BLANC) };
                        ui.painter().rect_filled(rect, 0.0, fond);
                        match presents.iter().find(|p| p.pseudo == *nom) {
                            // Le signe se lit sur fond noir, même sur la ligne choisie.
                            Some(present) => {
                                let signe = Rect::from_min_size(rect.min + vec2(6.0, 5.0), vec2(22.0, 22.0));
                                ui.painter().rect_filled(signe, 0.0, NOIR);
                                peindre_empreinte(ui.painter(), signe.min + vec2(1.0, 1.0), 20.0, &present.cle, if present.usurpe { ROUGE } else { BLANC });
                            }
                            None => peindre_icone(ui, icone::groupe(), pos2(rect.left() + 17.0, rect.center().y), ICONE, encre),
                        }
                        let ecrit = ecrire_ligne(ui, pos2(rect.left() + 38.0, rect.center().y), Align2::LEFT_CENTER, nom, gras(14.0), encre, largeur - 46.0);
                        if nom == TOUS {
                            ecrire_ligne(ui, pos2(ecrit.right() + 10.0, rect.center().y), Align2::LEFT_CENTER, "pings the whole group", mono(12.5), if actif { NOIR } else { GRIS }, largeur - 90.0);
                        }
                        reponse.widget_info(|| WidgetInfo::selected(Role::ListBoxOption, true, actif, format!("Ping {nom}")));
                        if actif {
                            ui.scroll_to_rect(rect, None);
                        }
                        if reponse.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            choisi = Some(rang);
                        }
                    }
                });
                choisi
            })
            .inner
        })
        .inner
    }

    /// L'invite : le signe « # » des sessions root sous ceux des membres, et le message aligné sur ceux du fil.
    fn composer(&mut self, ui: &mut Ui, rang: usize) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let marge = Marge::pour(ui.available_width());
        let attentif = self.attentif(ui);

        let proposes = if self.panneau.is_none() { self.pings_possibles(ui.ctx(), rang) } else { None };
        if let Some((place, noms)) = &proposes {
            let touche = |touche| ui.input_mut(|i| i.consume_key(Modifiers::NONE, touche));
            self.choix_ping = self.choix_ping.min(noms.len() - 1);
            if touche(Key::ArrowDown) {
                self.choix_ping = (self.choix_ping + 1) % noms.len();
            }
            if touche(Key::ArrowUp) {
                self.choix_ping = (self.choix_ping + noms.len() - 1) % noms.len();
            }
            if touche(Key::Enter) || touche(Key::Tab) {
                self.poser_ping(ui.ctx(), rang, place.clone(), &noms[self.choix_ping]);
            } else if touche(Key::Escape) {
                self.ping_ferme = Some(place.start);
            }
        } else {
            self.choix_ping = 0;
            if !self.fils[rang].saisie.contains('@') {
                self.ping_ferme = None;
            }
        }
        let haut = ui.cursor().top();
        self.frappes(ui, &marge, rang);
        self.citer(ui, &marge, rang, attentif);
        self.etat_lien(ui, rang);

        let seul = self.fils[rang].presents.is_empty();
        let pret = !seul && !self.fils[rang].saisie.trim().is_empty() && self.fils[rang].lien == Lien::Connecte;
        let mut envoyer = false;
        const MARGE: Margin = Margin::symmetric(0, 17);
        const HAUTEUR_MIN: f32 = 52.0;
        const HAUTEUR_MAX: f32 = 160.0;
        let etroit = ui.available_width() < LARGEUR_ETROITE;
        let place_bouton = if etroit { 96.0 } else { 162.0 };
        let largeur = ui.available_width() - marge.texte - place_bouton - 8.0;
        // La zone grandit avec le texte, puis défile dans son cadre.
        let contenu = ui.painter().layout(self.fils[rang].saisie.clone(), mono(14.5), BLANC, largeur).size().y;
        let hauteur = (contenu + MARGE.sum().y).clamp(HAUTEUR_MIN, HAUTEUR_MAX);
        let (zone, _) = ui.allocate_exact_size(vec2(ui.available_width(), hauteur), Sense::hover());
        let invite = pos2(zone.left() + BORD + marge.signe / 2.0, zone.top() + HAUTEUR_MIN / 2.0);
        ui.painter().text(invite, Align2::CENTER_CENTER, "#", gras(14.5), if seul { GRIS } else { BLANC });

        let cadre = Rect::from_min_size(zone.min + vec2(marge.texte, 0.0), vec2(largeur, hauteur));
        {
            let ui = &mut ui.new_child(UiBuilder::new().max_rect(cadre));
            let indication = match (seul, largeur > 330.0) {
                (true, true) => "No one can read you yet",
                (true, false) => "No one is here",
                (false, true) if self.fils[rang].a_deux => "Write a message",
                (false, true) => "Write a message, @ to ping someone",
                (false, false) => "Message",
            };
            let fil = &mut self.fils[rang];
            let reponse = ScrollArea::vertical()
                .id_salt("defilement-saisie")
                .auto_shrink(false)
                .show(ui, |ui| {
                    TextEdit::multiline(&mut fil.saisie)
                        .id(champ_message())
                        .hint_text(RichText::new(indication).font(mono(14.5)).color(GRIS))
                        .font(mono(14.5))
                        .char_limit(TEXTE_MAX)
                        .frame(Frame::NONE.inner_margin(MARGE))
                        .desired_rows(1)
                        .desired_width(largeur)
                        // La tabulation choisit un nom dans la liste des « @ » au lieu de passer au bouton suivant.
                        .lock_focus(proposes.is_some())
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
            if reponse.changed() && self.coffre.contenu.frappe {
                fil.dire_frappe();
            }
            envoyer |= reponse.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
            let trait_haut = Rect::from_min_max(pos2(zone.left(), zone.top() - 1.0), pos2(zone.right(), zone.top() + 0.5));
            souligner(ui.ctx(), &ui.ctx().layer_painter(ui.layer_id()).with_clip_rect(zone.expand(1.0)), trait_haut, &reponse, TRAIT);
        }
        if let Some((place, noms)) = proposes
            && let Some(choisi) = self.lister_pings(ui, &self.fils[rang].presents, pos2(zone.left() + marge.texte - 12.0, haut), &noms)
        {
            self.poser_ping(ui.ctx(), rang, place, &noms[choisi]);
        }
        let coin = Rect::from_min_size(pos2(zone.right() - place_bouton - 6.0, zone.bottom() - HAUTEUR_MIN), vec2(place_bouton - 6.0, HAUTEUR_MIN));
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(coin).layout(egui::Layout::right_to_left(Align::Center)));
        envoyer |= en_tete("Send", Genre::Principal, icone::envoyer(), !etroit).actif(pret).montrer(ui).clicked();
        if Bouton::new("Send an image", Genre::Discret).icone_seule(icone::image()).actif(!seul).montrer(ui).clicked() {
            self.choisir_image(ui, None);
        }
        if envoyer && pret {
            self.fils[rang].envoyer(&self.coffre.contenu);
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

    /// Ce qu'on glisse sur la fenêtre va là où on est : dans la discussion, ou dans le coffre-fort.
    fn recevoir_depot(&mut self, ui: &mut Ui) {
        match (self.page, &mut self.coffre_fort) {
            (Page::Messages, _) => {
                if let Some(rang) = self.ouvert() {
                    self.deposer_image(ui, rang);
                }
            }
            (Page::Coffre, Some(coffre_fort)) => coffre_fort.glisser(ui),
            _ => {}
        }
    }

    /// Une image glissée, ou collée.
    fn deposer_image(&mut self, ui: &mut Ui, rang: usize) {
        let (survol, depot) = ui.input(|i| {
            let collee = i.events.iter().find_map(|e| if let Event::PasteImage(pixels) = e { Some(Source::Pixels(pixels.clone())) } else { None });
            (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.first().map(|f| Source::Fichier(f.path().to_owned())).or(collee))
        });
        let seul = self.fils[rang].presents.is_empty();
        if survol {
            let zone = ui.ctx().content_rect();
            let peintre = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("depot")));
            peintre.rect_filled(zone, 0.0, NOIR.gamma_multiply(0.88));
            peintre.rect_stroke(zone.shrink(12.0), 0.0, trait_net(ui.ctx(), if seul { GRIS } else { BLANC }), egui::StrokeKind::Inside);
            let consigne = if seul { "No one is here to receive it" } else { "Drop the image to get it ready" };
            peintre.text(zone.center(), Align2::CENTER_CENTER, consigne, gras(18.0), if seul { GRIS } else { BLANC });
        }
        if !seul && let Some(source) = depot && matches!(self.panneau, None | Some(Panneau::Images(_))) {
            self.choisir_image(ui, Some(source));
        }
    }

    fn ouvrir_panneau(&mut self, ui: &mut Ui) {
        let Some(mut panneau) = self.panneau.take() else { return };
        let lisible = self.attentif(ui);
        let situation = Situation {
            autre: self.ouvert().filter(|rang| self.fils[*rang].a_deux).map(|rang| self.coffre.contenu.titre(&self.coffre.contenu.groupes[rang])),
            presents: self.ouvert().map_or(&[], |rang| &self.fils[rang].presents),
            lisible,
        };
        let suite = panneau.montrer(ui, &mut self.coffre, situation);
        if matches!(suite, Suite::Rester | Suite::Confiance(_) | Suite::Renomme(_)) {
            self.panneau = Some(panneau);
        }
        self.suivre(ui.ctx(), suite);
    }

    fn suivre(&mut self, ctx: &egui::Context, suite: Suite) {
        match suite {
            Suite::Rester | Suite::Fermer => {}
            Suite::Pseudo => {
                for fil in &self.fils {
                    fil.reseau.ordonner(Ordre::Pseudo(self.coffre.contenu.pseudo.clone()));
                }
            }
            Suite::Confiance(cle) => {
                for fil in &mut self.fils {
                    fil.rejuger(&self.coffre.contenu, cle);
                }
            }
            Suite::Image(photo) => {
                if let Some(rang) = self.ouvert() {
                    self.fils[rang].envoyer_image(photo);
                }
            }
            Suite::Ouvrir(suivant) => self.panneau = Some(suivant),
            Suite::Fiche => {
                if let Some(rang) = self.ouvert() {
                    self.panneau = Some(Panneau::personne(&self.coffre.contenu, rang, self.fils[rang].presents.first()));
                }
            }
            Suite::Aller(lieu) => self.aller(ctx, lieu),
            Suite::GroupeAjoute => {
                self.relier(ctx);
                self.aller(ctx, Lieu::Fil(self.fils.len() - 1));
            }
            Suite::GroupeQuitte(rang) => {
                // Sa connexion se ferme avec lui.
                let parti = self.fils.remove(rang);
                let decaler = |ici: usize| ici - usize::from(ici > rang);
                let suivant = match self.lieu {
                    Lieu::Fil(ici) if ici != rang => Lieu::Fil(decaler(ici)),
                    _ if parti.a_deux => Lieu::Accueil,
                    _ => Lieu::Groupes,
                };
                // Le rang d'avant ne désigne plus la même discussion.
                self.lieu = Lieu::Inviter;
                self.aller(ctx, suivant);
                liberer_images(ctx);
            }
            Suite::Renomme(rang) => {
                let contenu = &self.coffre.contenu;
                self.fils[rang].renommer(&contenu.titre(&contenu.groupes[rang]));
            }
            Suite::Donner { groupe, texte } => {
                let resultat = panneaux::ajouter(&mut self.coffre, groupe).map(|_| {
                    self.relier(ctx);
                    self.aller(ctx, Lieu::Attente(self.fils.len() - 1));
                });
                self.pages.donner(&texte, resultat);
            }
            Suite::NommerAttente(nom) => {
                if let Lieu::Attente(rang) = self.lieu {
                    self.coffre.contenu.groupes[rang].nom = nom;
                    self.fils[rang].a_enregistrer.get_or_insert_with(Instant::now);
                }
            }
            Suite::Annuler(rang) => match panneaux::retirer(&mut self.coffre, rang) {
                Ok(suite) => self.suivre(ctx, suite),
                Err(erreur) => self.pages.erreur = Some(erreur),
            },
            Suite::Rejoindre { invitation, sur } => {
                let resultat = if sur { panneaux::rejoindre(&mut self.coffre, &invitation, true).map_err(Some) } else { Err(None) };
                match resultat {
                    Ok(suite) => self.suivre(ctx, suite),
                    Err(erreur) => self.panneau = Some(Panneau::recue(&invitation, erreur)),
                }
            }
            Suite::Bruler => {
                if let Some(rang) = self.ouvert() {
                    self.fils[rang].bruler();
                }
                oublier_historique(ctx, champ_message());
                liberer_images(ctx);
            }
        }
    }

    /// Connecte ce qui vient d'entrer dans le coffre.
    fn relier(&mut self, ctx: &egui::Context) {
        let contenu = &self.coffre.contenu;
        self.fils.extend(contenu.groupes[self.fils.len()..].iter().map(|groupe| Fil::new(connecter(ctx, contenu, groupe), groupe.a_deux())));
    }
}

impl Drop for Conversation {
    fn drop(&mut self) {
        if self.fils.iter().any(|fil| fil.a_enregistrer.is_some()) {
            // La clé a pu être retirée : il n'y a plus d'écran pour le dire, et seuls des pseudos sont perdus.
            let _ = self.coffre.enregistrer();
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Presence {
    Attendue,
    La,
    Absente,
}

/// Quelqu'un avec qui on a une discussion à deux, comme la colonne le montre.
struct Personne {
    nom: String,
    cle: Option<[u8; 32]>,
    etat: Presence,
    sous: String,
    verifie: bool,
    usurpe: bool,
    coupe: bool,
    attend: (usize, usize),
}

const ABSENT: Color32 = Color32::from_rgb(0x5A, 0x5A, 0x58);

impl Personne {
    fn lire(contenu: &Contenu, groupe: &Groupe, fil: &Fil) -> Self {
        let cle = groupe.correspondant();
        let (etat, sous) = match (fil.presents.is_empty(), groupe.en_attente()) {
            (false, _) => (Presence::La, "online"),
            (true, true) => (Presence::Attendue, "waiting to join"),
            (true, false) => (Presence::Absente, "offline"),
        };
        let usurpe = fil.presents.iter().any(|p| p.usurpe);
        Self {
            nom: contenu.titre(groupe),
            cle,
            etat,
            sous: if usurpe { "different address" } else { sous }.to_owned(),
            verifie: !usurpe && cle.is_some_and(|cle| contenu.verifie(&cle)),
            usurpe,
            coupe: matches!(fil.lien, Lien::Coupe { .. }),
            attend: (fil.non_lus, fil.pings),
        }
    }

    fn signe(&self) -> Signe {
        let couleur = match self.etat {
            _ if self.usurpe => ROUGE,
            Presence::La => BLANC,
            _ => ABSENT,
        };
        self.cle.map_or(Signe::Libre, |cle| Signe::De(cle, couleur))
    }

    fn ligne(&self, ui: &mut Ui, ouverte: bool) -> bool {
        self.ligne_de(ui, 48.0, ouverte)
    }

    fn ligne_de(&self, ui: &mut Ui, hauteur: f32, ouverte: bool) -> bool {
        const SIGNE: f32 = 30.0;
        let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), hauteur), Sense::click());
        let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
        cadre::fond_de_ligne(ui, rect, reponse.id, ouverte, survol);
        let attend = self.attend.0 > 0;
        let compte = peindre_compte(ui, pos2(rect.right() - 12.0, rect.center().y), Align2::RIGHT_CENTER, self.attend.0, self.attend.1);
        let mut droite = compte.map_or(rect.right() - 12.0, |place| place.left() - 8.0);
        if self.coupe {
            peindre_icone(ui, icone::alerte(), pos2(droite - ICONE / 2.0, rect.center().y), ICONE, ROUGE);
            droite -= ICONE + 6.0;
        }
        self.signe().peindre(ui, pos2(rect.left() + BORD, rect.center().y - SIGNE / 2.0), SIGNE);
        let encre = match self.etat {
            _ if self.usurpe => ROUGE,
            Presence::La => BLANC,
            _ if ouverte || attend => BLANC,
            _ => GRIS.lerp_to_gamma(BLANC, survol),
        };
        let gauche = rect.left() + BORD + SIGNE + 12.0;
        let police = if ouverte || attend { gras(14.5) } else { mono(14.5) };
        ecrire_nom(ui, pos2(gauche, rect.center().y - 8.5), &self.nom, police, encre, droite - gauche, self.verifie);
        ecrire_ligne(ui, pos2(gauche, rect.center().y + 8.5), Align2::LEFT_CENTER, &self.sous, mono(12.0), if self.usurpe { ROUGE } else { GRIS }, droite - gauche);
        let coupe = if self.coupe { ", not connected" } else { "" };
        reponse.widget_info(|| WidgetInfo::selected(Role::Button, true, ouverte, format!("{}, {}{}{coupe}", self.nom, self.sous, dire_attente(self.attend))));
        reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
    }
}

/// Le titre d'une liste de la colonne, et de quoi l'allonger. « Groups » mène aussi à sa page. Renvoie ce sur quoi on clique.
fn rubrique(ui: &mut Ui, nom: &str, ajouter: &str, ouverte: bool) -> (bool, bool) {
    const HAUTEUR: f32 = 34.0;
    ui.add_space(10.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HAUTEUR), Sense::hover());
    let mut ouvrir = false;
    let mut encre = GRIS;
    if nom == "Groups" {
        let reponse = ui.interact(rect, ui.scope_id().with("tous-les-groupes"), Sense::click());
        let survol = adoucir(ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus()));
        cadre::fond_de_ligne(ui, rect, reponse.id, ouverte, 0.0);
        encre = if ouverte { BLANC } else { GRIS.lerp_to_gamma(BLANC, survol) };
        let largeur = ui.painter().layout_no_wrap(nom.to_owned(), mono(12.5), encre).size().x;
        peindre_icone(ui, icone::avancer(), pos2(rect.left() + BORD + largeur + 5.0 + PETITE_ICONE / 2.0 + 3.0 * survol, rect.center().y), PETITE_ICONE, encre);
        reponse.widget_info(|| WidgetInfo::selected(Role::Button, true, ouverte, "All groups"));
        ouvrir = reponse.on_hover_cursor(CursorIcon::PointingHand).clicked();
    }
    ui.painter().text(pos2(rect.left() + BORD, rect.center().y), Align2::LEFT_CENTER, nom, if ouverte { gras(12.5) } else { mono(12.5) }, encre);
    let bouton = UiBuilder::new().id_salt(nom).max_rect(rect.with_max_x(rect.right() - 8.0)).layout(egui::Layout::right_to_left(Align::Center));
    let fond = if ouverte { ETEINT } else { NOIR };
    let plus = ui.scope_builder(bouton, |ui| Bouton::new(ajouter, Genre::Discret).icone_seule(icone::ajouter()).sur(fond).montrer(ui).clicked()).inner;
    ui.add_space(4.0);
    (ouvrir && !plus, plus)
}

fn rien(ui: &mut Ui, texte: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    ui.painter().text(pos2(rect.left() + BORD, rect.top() + 13.0), Align2::LEFT_CENTER, texte, mono(12.5), Color32::from_gray(0x6F));
}

/// Un groupe dans une liste : son nom, et ce qui y attend. Renvoie vrai quand on le choisit.
fn ligne_groupe(ui: &mut Ui, nom: &str, ouvert: bool, non_lus: usize, pings: usize, coupe: bool) -> bool {
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
    cadre::fond_de_ligne(ui, rect, reponse.id, ouvert, survol);
    let attend = non_lus > 0;
    let compte = peindre_compte(ui, pos2(rect.right() - 12.0, rect.center().y), Align2::RIGHT_CENTER, non_lus, pings);
    let mut droite = compte.map_or(rect.right() - 12.0, |place| place.left() - 8.0);
    if coupe {
        peindre_icone(ui, icone::alerte(), pos2(droite - ICONE / 2.0, rect.center().y), ICONE, ROUGE);
        droite -= ICONE + 6.0;
    }
    let (police, encre) = if ouvert || attend { (gras(14.0), BLANC) } else { (mono(14.0), GRIS.lerp_to_gamma(BLANC, survol)) };
    ecrire_ligne(ui, pos2(rect.left() + BORD, rect.center().y), Align2::LEFT_CENTER, nom, police, encre, droite - rect.left() - BORD);
    let libelle = format!("Group {nom}{}{}", dire_attente((non_lus, pings)), if coupe { ", offline" } else { "" });
    reponse.widget_info(|| WidgetInfo::selected(Role::Button, true, ouvert, &libelle));
    reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// L'utilisateur, puis les présents. Renvoie la fiche de celui sur qui on clique.
pub fn lister_membres(ui: &mut Ui, contenu: &Contenu, presents: &[Present]) -> Option<Panneau> {
    let mut fiche = membre(ui, "Me", &contenu.cle_publique, Confiance::Moi).then(|| Panneau::membre(contenu.cle_publique, &contenu.pseudo, false));
    for present in presents {
        let confiance = match (present.usurpe, contenu.verifie(&present.cle)) {
            (true, _) => Confiance::Usurpe,
            (false, true) => Confiance::Verifie,
            (false, false) => Confiance::AVerifier,
        };
        if membre(ui, &present.pseudo, &present.cle, confiance) {
            fiche = Some(Panneau::membre(present.cle, &present.pseudo, present.usurpe));
        }
    }
    fiche
}

#[derive(Clone, Copy, PartialEq)]
pub enum Confiance {
    Moi,
    Verifie,
    AVerifier,
    Usurpe,
}

/// Un membre : son signe en points, son pseudo, puis son adresse une fois qu'elle est prouvée. Un clic ouvre sa fiche.
pub fn membre(ui: &mut Ui, pseudo: &str, cle: &[u8; 32], confiance: Confiance) -> bool {
    const SIGNE: f32 = 30.0;
    const BADGE: f32 = PETITE_ICONE;
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let adresse = Adresse::de_cle(cle);
    let (couleur, etat) = match confiance {
        Confiance::Moi | Confiance::Verifie => (BLANC, adresse.courte()),
        Confiance::AVerifier => (BLANC, "unverified".to_owned()),
        Confiance::Usurpe => (ROUGE, "different address".to_owned()),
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
