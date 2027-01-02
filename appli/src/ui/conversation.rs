//! L'écran de discussion : les groupes, les présents, les messages, la saisie.

use std::ops::Range;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    self, Align, Align2, CursorIcon, Event, Frame, Key, KeyboardShortcut, Margin, Modifiers, Order, Panel, Rect, RichText, ScrollArea, Sense, TextEdit,
    Ui, UiBuilder, WidgetInfo, Role, pos2, vec2,
};

use super::annonce::{Annonces, Origine, Quoi, a_le_clavier};
use super::barre::{self, deplacer_fenetre};
use super::coffre_fort::CoffreFort;
use super::billet::{BORD, Marge, peindre_extrait};
use super::fil::{Fil, Present, connecter};
use super::images::Images;
use super::matrice::{TAILLE_NOM, peindre_empreinte, peindre_nom};
use super::panneaux::{Panneau, Situation, Suite};
use super::theme::*;
use crate::adresse::Adresse;
use crate::coffre::{Coffre, Contenu};
use crate::mentions;
use crate::photo::Source;
use crate::pseudo::TOUS;
use crate::reseau::{Lien, Ordre, Reseau};
use crate::session::TEXTE_MAX;

/// Une rafale de changements de pseudo ne doit ni user la clé USB, ni figer la fenêtre à chaque écriture.
const DELAI_ECRITURE: Duration = Duration::from_secs(30);
const LARGEUR_COTE: f32 = 224.0;
const LARGEUR_DEUX_COLONNES: f32 = 760.0;
const HAUTEUR_BARRE: f32 = 52.0;
const HAUTEUR_BANDEAU: f32 = 42.0;
const VEILLE: Duration = Duration::from_secs(10 * 60);
const CONTROLE_VEILLE: Duration = Duration::from_secs(5);

fn champ_message() -> egui::Id {
    egui::Id::unique("saisie-message")
}

pub enum Sortie {
    Rester,
    Verrouiller(Option<String>),
}

pub struct Conversation {
    pub coffre: Coffre,
    /// Dans le même ordre que les groupes du coffre.
    fils: Vec<Fil>,
    actif: usize,
    panneau: Option<Panneau>,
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
        Self {
            coffre,
            fils: reseaux.into_iter().map(Fil::new).collect(),
            actif: 0,
            panneau: None,
            derniere_action: Activite::maintenant(),
            annonces: Annonces::default(),
            choix_ping: 0,
            ping_ferme: None,
        }
    }

    /// Le groupe à l'écran.
    pub fn fil(&self) -> &Fil {
        &self.fils[self.actif]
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
        let verrouiller = sans_trait(Panel::top("barre").exact_size(HAUTEUR_BARRE + barre::HAUTEUR)).show(ui, |ui| self.barre(ui, large)).inner;
        if large {
            sans_trait(Panel::left("presents").exact_size(LARGEUR_COTE)).show(ui, |ui| self.cote(ui));
        } else {
            sans_trait(Panel::top("bandeau").exact_size(HAUTEUR_BANDEAU)).show(ui, |ui| self.bandeau(ui));
        }
        sans_trait(Panel::bottom("saisie")).show(ui, |ui| self.composer(ui));
        egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
            let attentif = self.attentif(ui);
            if let Some(panneau) = self.fils[self.actif].montrer(ui, &self.coffre, self.actif, attentif) {
                self.panneau = Some(panneau);
            }
        });
        self.deposer_image(ui);
        self.ouvrir_panneau(ui);
        if let Some(secret) = self.annonces.montrer(ui.ctx())
            && let Some(rang) = self.coffre.contenu.groupes.iter().position(|g| g.secret == secret)
        {
            self.changer_groupe(ui.ctx(), rang);
        }
        if verrouiller { Sortie::Verrouiller(None) } else { Sortie::Rester }
    }

    /// Tourne aussi quand la fenêtre est cachée : sans ça, le chat resterait ouvert derrière les autres fenêtres.
    pub fn veiller(&mut self, ctx: &egui::Context) -> Sortie {
        self.ecouter(ctx);
        self.annonces.veiller(ctx);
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
        for (rang, fil) in self.fils.iter_mut().enumerate() {
            let (nouvelles, vide) = fil.ecouter(&mut self.coffre);
            if vide {
                if rang == self.actif && matches!(self.panneau, Some(Panneau::Agrandie(_))) {
                    self.panneau = None;
                }
                liberer_images(ctx);
            }
            for nouvelle in nouvelles {
                if rang != self.actif {
                    fil.non_lus += 1;
                    fil.pings += usize::from(nouvelle.quoi == Quoi::Ping);
                }
                let groupe = &self.coffre.contenu.groupes[rang];
                let origine = Origine { secret: groupe.secret, nom: plusieurs.then(|| groupe.nom.clone()) };
                self.annonces.recevoir(ctx, &self.coffre.contenu, nouvelle, origine);
            }
            if vide {
                self.annonces.oublier_si(self.coffre.contenu.groupes[rang].secret, |cle, numero| !fil.contient(cle, numero));
            }
        }
    }

    fn changer_groupe(&mut self, ctx: &egui::Context, rang: usize) {
        if rang == self.actif {
            return;
        }
        self.actif = rang;
        // Une image prête à partir ou un brûlage à confirmer concernaient l'autre groupe.
        self.panneau = None;
        (self.choix_ping, self.ping_ferme) = (0, None);
        (self.fils[rang].non_lus, self.fils[rang].pings) = (0, 0);
        // L'historique d'annulation d'un groupe ne doit pas resservir dans un autre.
        ctx.data_mut(|memoire| memoire.remove::<TextEditState>(champ_message()));
        ctx.request_repaint();
    }

    fn attentif(&self, ui: &Ui) -> bool {
        a_le_clavier(ui.ctx()) || !self.coffre.contenu.brouiller_en_arriere_plan
    }

    /// La barre du haut : le nom, le groupe ouvert, les actions.
    fn barre(&mut self, ui: &mut Ui, large: bool) -> bool {
        const PAS: f32 = 2.5;
        deplacer_fenetre(ui, ui.max_rect());
        let rect = ui.max_rect().with_min_y(ui.max_rect().top() + barre::HAUTEUR);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, trait_net(ui.ctx(), TRAIT));
        let haut = rect.center().y - TAILLE_NOM.1 * PAS / 2.0 - 1.0;
        peindre_nom(ui.painter(), pos2(rect.left() + BORD, haut), PAS);

        let boutons = [
            ("Invite", icone::inviter(), Genre::Discret),
            ("Vault", icone::coffre_fort(), Genre::Discret),
            ("Settings", icone::reglages(), Genre::Discret),
            ("Burn", icone::bruler(), Genre::Danger),
            ("Lock", icone::cadenas(), Genre::Discret),
        ];
        let mut verrouiller = false;
        let zone = rect.shrink2(vec2(if large { 10.0 } else { 8.0 }, 0.0));
        let libre = ui.scope_builder(UiBuilder::new().max_rect(zone).layout(egui::Layout::right_to_left(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (libelle, source, genre) in boutons.into_iter().rev() {
                let bouton = Bouton::new(libelle, genre);
                let bouton = if large { bouton } else { bouton.icone_seule(source) };
                if bouton.montrer(ui).clicked() {
                    match libelle {
                        "Invite" => self.panneau = Some(Panneau::inviter(&self.coffre, self.actif)),
                        "Vault" => self.panneau = Some(Panneau::CoffreFort(Box::new(CoffreFort::new(ui.ctx(), &self.coffre)))),
                        "Settings" => self.panneau = Some(Panneau::reglages(&self.coffre)),
                        "Burn" => self.panneau = Some(Panneau::Bruler),
                        _ => verrouiller = true,
                    }
                }
            }
            ui.cursor().right()
        });
        if large {
            let nom = &self.coffre.contenu.groupes[self.actif].nom;
            let gauche = rect.left() + LARGEUR_COTE + BORD;
            let texte = ecrire_ligne(ui, pos2(gauche, rect.center().y), Align2::LEFT_CENTER, nom, gras(15.0), BLANC, (libre.inner - gauche - 16.0).max(40.0));
            let lien = ui.interact(texte.expand2(vec2(6.0, 8.0)), ui.scope_id().with("groupe"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            lien.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Manage {nom}")));
            souligner_lien(ui, texte, &lien, BLANC);
            if lien.clicked() {
                self.panneau = Some(Panneau::groupe(&self.coffre, self.actif));
            }
        }
        verrouiller
    }

    /// En petit, la colonne de gauche n'a pas la place : le groupe ouvert et ses présents tiennent sur une ligne.
    fn bandeau(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, trait_net(ui.ctx(), TRAIT));
        let presents = compter(self.fil().presents.len());
        let compte = ui.painter().layout_no_wrap(presents.clone(), mono(12.5), BLANC);
        let droite = Rect::from_min_max(pos2(rect.right() - BORD - compte.size().x, rect.top()), pos2(rect.right() - BORD, rect.bottom() - 1.0));
        let gauche = Rect::from_min_max(pos2(rect.left() + BORD, rect.top()), pos2(droite.left() - 16.0, rect.bottom() - 1.0));

        let (non_lus, pings) = self.fils.iter().fold((0, 0), |(n, p), fil| (n + fil.non_lus, p + fil.pings));
        let nom = &self.coffre.contenu.groupes[self.actif].nom;
        let groupes = ui.interact(gauche, ui.scope_id().with("groupes"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        groupes.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Groups, {nom}")));
        let texte = ecrire_ligne(ui, gauche.left_center(), Align2::LEFT_CENTER, nom, gras(14.5), BLANC, gauche.width() - 64.0);
        souligner_lien(ui, texte, &groupes, BLANC);
        peindre_icone(ui, icone::derouler(), pos2(texte.right() + 14.0, gauche.center().y), 14.0, GRIS);
        peindre_compte(ui, pos2(texte.right() + 28.0, gauche.center().y), Align2::LEFT_CENTER, non_lus, pings);

        let membres = ui.interact(droite, ui.scope_id().with("membres"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        membres.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Manage {nom}, {presents}")));
        let teinte = GRIS.lerp_to_gamma(BLANC, ui.ctx().animate_bool(membres.id.with("teinte"), membres.hovered() || membres.has_focus()));
        ui.painter().galley_with_override_text_color(pos2(droite.left(), droite.center().y - compte.size().y / 2.0), compte, teinte);

        if groupes.clicked() {
            self.panneau = Some(Panneau::groupes(&self.coffre, self.actif, true));
        } else if membres.clicked() {
            self.panneau = Some(Panneau::groupe(&self.coffre, self.actif));
        }
    }

    fn cote(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        ui.painter().vline(rect.right() - 0.5, rect.y_range(), trait_net(ui.ctx(), TRAIT));
        let (mut ouvrir, mut choisi) = (None, None);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(10.0);
        ui.allocate_ui_with_layout(vec2(rect.width() - 8.0, 34.0), egui::Layout::right_to_left(Align::Center), |ui| {
            if Bouton::new("New group", Genre::Discret).icone_seule(icone::ajouter()).montrer(ui).clicked() {
                ouvrir = Some(Panneau::groupes(&self.coffre, self.actif, false));
            }
            ui.painter().text(pos2(rect.left() + BORD, ui.max_rect().center().y), Align2::LEFT_CENTER, "Groups", mono(12.5), GRIS);
        });
        ui.add_space(4.0);
        ScrollArea::vertical().id_salt("liste-groupes").max_height((rect.height() * 0.42).max(72.0)).auto_shrink([false, true]).show(ui, |ui| {
            for (rang, (fil, groupe)) in self.fils.iter().zip(&self.coffre.contenu.groupes).enumerate() {
                if ligne_groupe(ui, &groupe.nom, rang == self.actif, fil.non_lus, fil.pings, matches!(fil.lien, Lien::Coupe { .. })) {
                    choisi = Some(rang);
                }
            }
        });
        ui.add_space(14.0);
        ui.painter().hline(rect.left() + BORD..=rect.right() - BORD, ui.cursor().top(), trait_net(ui.ctx(), TRAIT));
        Frame::NONE.inner_margin(Margin { left: BORD as i8, right: 12, top: 16, bottom: 12 }).show(ui, |ui| {
            let contenu = &self.coffre.contenu;
            ui.label(RichText::new(compter(self.fil().presents.len())).font(mono(12.5)).color(GRIS));
            ui.add_space(12.0);
            ScrollArea::vertical().id_salt("liste-presents").auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                ouvrir = lister_membres(ui, contenu, &self.fil().presents).or(ouvrir.take());
            });
        });
        if ouvrir.is_some() {
            self.panneau = ouvrir;
        }
        if let Some(rang) = choisi {
            self.changer_groupe(ui.ctx(), rang);
        }
    }

    fn etat_lien(&self, ui: &mut Ui) {
        let (message, couleur) = match &self.fil().lien {
            Lien::Connecte => return,
            Lien::Connexion => ("Connecting to the relay.".to_owned(), GRIS),
            Lien::Coupe { raison, reprise } => {
                let reste = reprise.saturating_sub(self.fil().lien_depuis.elapsed()).as_secs() + 1;
                ui.ctx().request_repaint_after_secs(1.0);
                (format!("{raison} Trying again in {reste} s."), ROUGE)
            }
        };
        Frame::NONE.inner_margin(Margin { left: BORD as i8, right: BORD as i8, top: 4, bottom: 10 }).show(ui, |ui| {
            if couleur == ROUGE { avertissement(ui, &message, couleur) } else { paragraphe(ui, &message, couleur) }
        });
    }

    /// Qui écrit. La place est toujours réservée : le fil ne saute pas quand quelqu'un commence.
    fn frappes(&mut self, ui: &mut Ui, marge: &Marge) {
        const PERIODE: f64 = 1.2;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
        let Some(texte) = self.fils[self.actif].frappes(ui.ctx()) else { return };
        let anime = ui.style().animation_time > 0.0;
        let temps = ui.input(|i| i.time);
        for rang in 0..3 {
            let phase = ((temps / PERIODE - f64::from(rang) * 0.16).fract() * std::f64::consts::TAU).sin().max(0.0) as f32;
            let niveau = if anime { phase } else { 0.5 };
            let centre = pos2(rect.left() + BORD + marge.signe / 2.0 + (rang as f32 - 1.0) * 7.0, rect.center().y);
            ui.painter().circle_filled(centre, 2.0, TRAIT.lerp_to_gamma(BLANC, niveau));
        }
        if anime {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        let ligne = ecrire_ligne(ui, pos2(rect.left() + marge.texte, rect.center().y), Align2::LEFT_CENTER, &texte, mono(12.5), GRIS, rect.width() - marge.texte - BORD);
        ui.interact(ligne, ui.scope_id().with("frappes"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, texte.as_str()));
    }

    /// À qui on répond, avec de quoi y renoncer.
    fn citer(&mut self, ui: &mut Ui, marge: &Marge, lisible: bool) {
        let fil = &mut self.fils[self.actif];
        let Some(cite) = fil.reponse.and_then(|reference| fil.trouver(reference, &self.coffre.contenu)).filter(|b| !b.supprime) else {
            fil.reponse = None;
            return;
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        ui.painter().hline(rect.x_range(), rect.top() + 0.5, trait_net(ui.ctx(), TRAIT));
        peindre_icone(ui, icone::repondre(), pos2(rect.left() + BORD + marge.signe / 2.0, rect.center().y), 14.0, GRIS);
        let croix = Rect::from_center_size(pos2(rect.right() - 24.0, rect.center().y), vec2(34.0, 34.0));
        let debut = pos2(rect.left() + marge.texte, rect.center().y);
        let nom = ecrire_ligne(ui, debut, Align2::LEFT_CENTER, &format!("Reply to {}", cite.auteur.nom()), gras(12.5), BLANC, rect.width() * 0.45);
        let extrait = Rect::from_min_max(pos2(nom.right() + 12.0, rect.top()), pos2(croix.left() - 8.0, rect.bottom()));
        peindre_extrait(ui, cite.resume(), extrait, GRIS, f32::from(u8::from(lisible)), &cite.chiffre);
        let renoncer = ui.scope_builder(UiBuilder::new().max_rect(croix), |ui| Bouton::new("Cancel reply", Genre::Discret).icone_seule(icone::fermer()).montrer(ui).clicked()).inner;
        if renoncer || self.panneau.is_none() && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.fils[self.actif].reponse = None;
        }
    }

    /// Ce que la liste des « @ » propose pour le mot en cours, s'il y en a un.
    fn pings_possibles(&self, ctx: &egui::Context) -> Option<(Range<usize>, Vec<String>)> {
        let saisie = &self.fil().saisie;
        let curseur = TextEditState::load(ctx, champ_message())?.cursor.char_range()?.primary.index;
        let place = mentions::en_cours(saisie, curseur.into())?;
        let noms: Vec<&str> = self.fil().presents.iter().map(|p| p.pseudo.as_str()).collect();
        let proposes: Vec<String> = mentions::proposer(&saisie[place.start + 1..place.end], &noms).into_iter().map(str::to_owned).collect();
        (self.ping_ferme != Some(place.start) && !proposes.is_empty()).then_some((place, proposes))
    }

    fn poser_ping(&mut self, ctx: &egui::Context, place: Range<usize>, nom: &str) {
        let ajout = format!("@{nom} ");
        let saisie = &mut self.fils[self.actif].saisie;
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
    fn lister_pings(&self, ui: &Ui, bas: egui::Pos2, noms: &[String]) -> Option<usize> {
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
                        match self.fil().presents.iter().find(|p| p.pseudo == *nom) {
                            // Le signe se lit sur fond noir, même sur la ligne choisie.
                            Some(present) => {
                                let signe = Rect::from_min_size(rect.min + vec2(6.0, 5.0), vec2(22.0, 22.0));
                                ui.painter().rect_filled(signe, 0.0, NOIR);
                                peindre_empreinte(ui.painter(), signe.min + vec2(1.0, 1.0), 20.0, &present.cle, if present.usurpe { ROUGE } else { BLANC });
                            }
                            None => peindre_icone(ui, icone::groupe(), pos2(rect.left() + 17.0, rect.center().y), 16.0, encre),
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
    fn composer(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let marge = Marge::pour(ui.available_width());
        let attentif = self.attentif(ui);

        let proposes = if self.panneau.is_none() { self.pings_possibles(ui.ctx()) } else { None };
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
                self.poser_ping(ui.ctx(), place.clone(), &noms[self.choix_ping]);
            } else if touche(Key::Escape) {
                self.ping_ferme = Some(place.start);
            }
        } else {
            self.choix_ping = 0;
            if !self.fil().saisie.contains('@') {
                self.ping_ferme = None;
            }
        }
        let haut = ui.cursor().top();
        self.frappes(ui, &marge);
        self.citer(ui, &marge, attentif);
        self.etat_lien(ui);

        let seul = self.fil().presents.is_empty();
        let pret = !seul && !self.fil().saisie.trim().is_empty() && self.fil().lien == Lien::Connecte;
        let mut envoyer = false;
        const MARGE: Margin = Margin::symmetric(0, 17);
        const HAUTEUR_MIN: f32 = 52.0;
        const HAUTEUR_MAX: f32 = 160.0;
        let place_bouton = if ui.available_width() < 520.0 { 128.0 } else { 136.0 };
        let largeur = ui.available_width() - marge.texte - place_bouton - 8.0;
        // La zone grandit avec le texte, puis défile dans son cadre.
        let contenu = ui.painter().layout(self.fil().saisie.clone(), mono(14.5), BLANC, largeur).size().y;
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
                (false, true) => "Write a message, @ to ping someone",
                (false, false) => "Message",
            };
            let fil = &mut self.fils[self.actif];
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
            && let Some(rang) = self.lister_pings(ui, pos2(zone.left() + marge.texte - 12.0, haut), &noms)
        {
            self.poser_ping(ui.ctx(), place, &noms[rang]);
        }
        let coin = Rect::from_min_size(pos2(zone.right() - place_bouton - 6.0, zone.bottom() - HAUTEUR_MIN), vec2(place_bouton - 6.0, HAUTEUR_MIN));
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(coin).layout(egui::Layout::right_to_left(Align::Center)));
        envoyer |= Bouton::new("Send", Genre::Principal).actif(pret).montrer(ui).clicked();
        if Bouton::new("Send an image", Genre::Discret).icone_seule(icone::image()).actif(!seul).montrer(ui).clicked() {
            self.choisir_image(ui, None);
        }
        if envoyer && pret {
            self.fils[self.actif].envoyer(&self.coffre.contenu);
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
        if let Some(Panneau::CoffreFort(coffre_fort)) = &mut self.panneau {
            return coffre_fort.glisser(ui);
        }
        let (survol, depot) = ui.input(|i| {
            let collee = i.events.iter().find_map(|e| if let Event::PasteImage(pixels) = e { Some(Source::Pixels(pixels.clone())) } else { None });
            (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.first().map(|f| Source::Fichier(f.path().to_owned())).or(collee))
        });
        let seul = self.fil().presents.is_empty();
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
        let etats: Vec<_> = self.fils.iter().map(|fil| (fil.non_lus, fil.pings, matches!(fil.lien, Lien::Coupe { .. }))).collect();
        let situation = Situation { rang: self.actif, presents: &self.fils[self.actif].presents, groupes: &etats, lisible: self.attentif(ui) };
        match panneau.montrer(ui, &mut self.coffre, situation) {
            Suite::Rester => self.panneau = Some(panneau),
            Suite::Fermer => {}
            Suite::Pseudo => {
                for fil in &self.fils {
                    fil.reseau.ordonner(Ordre::Pseudo(self.coffre.contenu.pseudo.clone()));
                }
                self.panneau = Some(panneau);
            }
            Suite::Confiance(cle) => {
                for fil in &mut self.fils {
                    fil.rejuger(&self.coffre.contenu, cle);
                }
                self.panneau = Some(panneau);
            }
            Suite::Image(photo) => self.fils[self.actif].envoyer_image(photo),
            Suite::Ouvrir(suivant) => self.panneau = Some(suivant),
            Suite::ChangerGroupe(rang) => self.changer_groupe(ui.ctx(), rang),
            Suite::GroupeAjoute => {
                let contenu = &self.coffre.contenu;
                self.fils.extend(contenu.groupes[self.fils.len()..].iter().map(|groupe| Fil::new(connecter(ui.ctx(), contenu, groupe))));
                self.changer_groupe(ui.ctx(), self.fils.len() - 1);
            }
            Suite::GroupeQuitte(rang) => {
                // Sa connexion se ferme avec lui.
                self.fils.remove(rang);
                let suivant = rang.saturating_sub(1);
                self.actif = usize::MAX;
                self.changer_groupe(ui.ctx(), suivant);
                liberer_images(ui.ctx());
            }
            Suite::Bruler => {
                self.fils[self.actif].bruler();
                oublier_historique(ui.ctx(), champ_message());
                liberer_images(ui.ctx());
            }
        }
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

fn compter(autres: usize) -> String {
    match autres {
        0 => "No one else here".to_owned(),
        n => format!("{} people here", n + 1),
    }
}

/// Un groupe dans une liste : son nom, et ce qui y attend. Renvoie vrai quand on le choisit.
pub fn ligne_groupe(ui: &mut Ui, nom: &str, ouvert: bool, non_lus: usize, pings: usize, coupe: bool) -> bool {
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
    // Le dernier point à droite est le filet de la colonne.
    ui.painter().rect_filled(rect.with_max_x(rect.right() - 1.0), 0.0, NOIR.lerp_to_gamma(ETEINT, if ouvert { 1.0 } else { survol }));
    if ouvert {
        ui.painter().rect_filled(rect.with_max_x(rect.left() + 3.0), 0.0, BLANC);
    }
    let attend = non_lus > 0;
    let compte = peindre_compte(ui, pos2(rect.right() - 12.0, rect.center().y), Align2::RIGHT_CENTER, non_lus, pings);
    let mut droite = compte.map_or(rect.right() - 12.0, |place| place.left() - 8.0);
    if coupe {
        peindre_icone(ui, icone::alerte(), pos2(droite - 8.0, rect.center().y), 15.0, ROUGE);
        droite -= 24.0;
    }
    let (police, encre) = if ouvert || attend { (gras(14.0), BLANC) } else { (mono(14.0), GRIS.lerp_to_gamma(BLANC, survol)) };
    ecrire_ligne(ui, pos2(rect.left() + BORD, rect.center().y), Align2::LEFT_CENTER, nom, police, encre, droite - rect.left() - BORD);
    let etat = [
        attend.then(|| format!(", {non_lus} unread")),
        (pings > 0).then(|| format!(", {pings} ping{}", if pings > 1 { "s" } else { "" })),
        coupe.then(|| ", offline".to_owned()),
    ];
    let libelle = format!("Group {nom}{}", etat.into_iter().flatten().collect::<String>());
    reponse.widget_info(|| WidgetInfo::selected(Role::Button, true, ouvert, &libelle));
    reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Les messages en attente. Un ping inverse les couleurs, pour se voir sans compter.
fn peindre_compte(ui: &Ui, place: egui::Pos2, ancrage: Align2, non_lus: usize, pings: usize) -> Option<Rect> {
    if non_lus == 0 {
        return None;
    }
    let ecrire = |n: usize| if n > 99 { "99+".to_owned() } else { n.to_string() };
    let texte = if pings > 0 { format!("@{}", ecrire(pings)) } else { ecrire(non_lus) };
    let galley = ui.painter().layout_no_wrap(texte, gras(11.5), BLANC);
    let rect = ancrage.anchor_size(place, vec2((galley.size().x + 10.0).max(20.0), 18.0));
    let (fond, encre) = if pings > 0 { (BLANC, NOIR) } else { (TRAIT, BLANC) };
    ui.painter().rect_filled(rect, 0.0, fond);
    ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, encre);
    Some(rect)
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
    const BADGE: f32 = 16.0;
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
