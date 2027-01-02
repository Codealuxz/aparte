//! Les fenêtres par-dessus la conversation : inviter, groupes, réglages, images, brûler.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Frame, Id, Layout, Margin, Modal, RichText, ScrollArea, Sense, TextFormat, Ui, text::LayoutJob, vec2};
use zeroize::{Zeroize, Zeroizing};

use super::annonce::fenetre_possible;
use super::conversation::{ligne_groupe, lister_membres};
use super::coffre_fort::CoffreFort;
use super::entree::{CODE_FACILE, RELAIS_PAR_DEFAUT};
use super::fil::Present;
use super::images::{Images, Vue, agrandir};
use super::matrice::peindre_empreinte;
use super::presse::copier_un_moment;
use super::theme::*;
use crate::adresse::Adresse;
use crate::coffre::{CODE_MIN, Coffre, GROUPES_MAX, Groupe, code_trop_facile, hasard};
use crate::photo::Photo;
use crate::pseudo::{PSEUDO_MAX, choisir_pseudo, nettoyer_nom, nettoyer_pseudo};
use crate::salon::{Invitation, verifier_relais};

const AIDE_NOTIFICATION: &str = "Drawn by aparte, only while you're in another window. The message stays scrambled, move your mouse over it to read it bit by bit.";
const AIDE_WAYLAND: &str = "Your desktop doesn't let an app place a window in a corner, so aparte's icon asks for your attention instead.";
const AIDE_CAPTURES: &str = if cfg!(windows) {
    "Windows shows black instead, including in its screen history."
} else if cfg!(target_os = "macos") {
    "aparte asks macOS to, but recent versions let some apps get around it."
} else {
    "Has no effect on most Linux desktops."
};

pub enum Suite {
    Rester,
    Fermer,
    Pseudo,
    Bruler,
    Image(Photo),
    Ouvrir(Panneau),
    ChangerGroupe(usize),
    /// Le dernier groupe du coffre vient d'y entrer.
    GroupeAjoute,
    /// Ce groupe vient de sortir du coffre.
    GroupeQuitte(usize),
    /// La confiance accordée à cette clé vient de changer.
    Confiance([u8; 32]),
}

pub enum Panneau {
    Inviter { texte: Zeroizing<String>, copie_a: Option<Instant> },
    Reglages(Box<Reglages>),
    Bruler,
    Groupes(Box<Groupes>),
    Groupe(FicheGroupe),
    Membre(Membre),
    Images(Box<Images>),
    Agrandie(Vue),
    CoffreFort(Box<CoffreFort>),
}

/// Ce qu'un panneau doit savoir de la conversation.
pub struct Situation<'a> {
    /// Le groupe à l'écran.
    pub rang: usize,
    pub presents: &'a [Present],
    /// Pour chaque groupe : non lus, pings, lien coupé.
    pub groupes: &'a [(usize, usize, bool)],
    pub lisible: bool,
}

/// En créer un, en rejoindre un, et passer de l'un à l'autre quand la fenêtre n'a pas la place de les lister.
pub struct Groupes {
    liste: bool,
    mode: usize,
    nom: String,
    relais: String,
    invitation: String,
    erreur: Option<String>,
}

impl Drop for Groupes {
    fn drop(&mut self) {
        self.invitation.zeroize();
    }
}

/// Un groupe : son nom sur cette clé, qui est là, et la sortie.
pub struct FicheGroupe {
    rang: usize,
    nom: String,
    quitter: bool,
    note: Option<Result<&'static str, String>>,
}

/// La fiche d'un membre : son adresse, et de quoi la vérifier.
pub struct Membre {
    cle: [u8; 32],
    pseudo: String,
    usurpe: bool,
    recue: String,
    erreur: Option<String>,
    copie_a: Option<Instant>,
}

#[derive(Default)]
pub struct Reglages {
    pseudo: String,
    ancien: String,
    nouveau: String,
    confirmation: String,
    adresse_copiee_a: Option<Instant>,
    note: Option<(Rubrique, Result<&'static str, String>)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Rubrique {
    Pseudo,
    Code,
    Affichage,
    Notifications,
}

impl Drop for Reglages {
    fn drop(&mut self) {
        for secret in [&mut self.ancien, &mut self.nouveau, &mut self.confirmation] {
            secret.zeroize();
        }
    }
}

impl Panneau {
    pub fn inviter(coffre: &Coffre, rang: usize) -> Self {
        let groupe = &coffre.contenu.groupes[rang];
        let invitation = Invitation {
            secret: groupe.secret,
            inviteur: Adresse::de_cle(&coffre.contenu.cle_publique),
            relais: groupe.relais.clone(),
            nom: Some(groupe.nom.clone()),
        };
        Self::Inviter { texte: Zeroizing::new(invitation.ecrire()), copie_a: None }
    }

    pub fn groupes(coffre: &Coffre, actif: usize, liste: bool) -> Self {
        Self::Groupes(Box::new(Groupes {
            liste,
            mode: 0,
            nom: String::new(),
            // Le relais du groupe ouvert est celui auquel l'utilisateur fait déjà confiance.
            relais: coffre.contenu.groupes.get(actif).map_or_else(|| RELAIS_PAR_DEFAUT.into(), |g| g.relais.clone()),
            invitation: String::new(),
            erreur: None,
        }))
    }

    pub fn groupe(coffre: &Coffre, rang: usize) -> Self {
        Self::Groupe(FicheGroupe { rang, nom: coffre.contenu.groupes[rang].nom.clone(), quitter: false, note: None })
    }

    pub fn reglages(coffre: &Coffre) -> Self {
        let mut reglages = Box::new(Reglages::default());
        reglages.pseudo.clone_from(&coffre.contenu.pseudo);
        Self::Reglages(reglages)
    }

    pub fn membre(cle: [u8; 32], pseudo: &str, usurpe: bool) -> Self {
        Self::Membre(Membre { cle, pseudo: pseudo.to_owned(), usurpe, recue: String::new(), erreur: None, copie_a: None })
    }

    pub fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre, situation: Situation<'_>) -> Suite {
        if let Self::Agrandie(vue) = self {
            return agrandir(ui, vue, situation.lisible);
        }
        let ecran = ui.ctx().content_rect().size();
        let largeur = (ecran.x - 72.0).min(if matches!(self, Self::Images(_) | Self::CoffreFort(_)) { 560.0 } else { 460.0 });
        let ouverture = ui.ctx().animate_bool_with_time(Id::unique("panneau").with(std::mem::discriminant(self)), true, ui.style().animation_time);
        let hauteur_max = ecran.y - 180.0;
        let fenetre = Modal::new(Id::unique("panneau"))
            .backdrop_color(Color32::from_black_alpha(190))
            .frame(Frame::NONE.fill(NOIR).stroke(trait_net(ui.ctx(), GRIS)).inner_margin(Margin::same(24)))
            .show(ui.ctx(), |ui| {
                ui.set_width(largeur);
                ui.multiply_opacity(ouverture);
                let mut suite = Suite::Rester;
                ui.allocate_ui_with_layout(vec2(largeur, 36.0), Layout::left_to_right(Align::Center), |ui| {
                    // La place du bouton est réservée : un pseudo trop long se coupe au lieu de le pousser dehors.
                    let place = vec2(largeur - 42.0, 36.0);
                    ui.allocate_ui_with_layout(place, Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(self.nom(coffre)).font(gras(20.0))).truncate());
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Bouton::new("Close", Genre::Discret).icone_seule(icone::fermer()).montrer(ui).clicked() {
                            suite = Suite::Fermer;
                        }
                    });
                });
                ui.add_space(6.0);
                // Sans ce minimum, la zone garderait la hauteur de l'image précédente et cacherait ce qui vient de s'ajouter.
                ScrollArea::vertical().max_height(hauteur_max).min_scrolled_height(hauteur_max).auto_shrink([false, true]).show(ui, |ui| {
                    let demande = match self {
                        Self::Inviter { texte, copie_a } => inviter(ui, texte, copie_a),
                        Self::Reglages(reglages) => reglages.montrer(ui, coffre),
                        Self::Bruler => bruler(ui),
                        Self::Groupes(groupes) => groupes.montrer(ui, coffre, &situation),
                        Self::Groupe(fiche) => fiche.montrer(ui, coffre, situation.presents),
                        Self::Membre(membre) => membre.montrer(ui, coffre),
                        Self::Images(images) => images.montrer(ui, situation.presents.len(), situation.lisible),
                        Self::CoffreFort(coffre_fort) => coffre_fort.montrer(ui, situation.lisible),
                        Self::Agrandie(_) => Suite::Rester,
                    };
                    if !matches!(demande, Suite::Rester) {
                        suite = demande;
                    }
                });
                suite
            });
        let suite = if fenetre.should_close() { Suite::Fermer } else { fenetre.inner };
        match self {
            Self::CoffreFort(coffre_fort) if matches!(suite, Suite::Fermer) => coffre_fort.fermer(),
            _ => suite,
        }
    }

    fn nom<'a>(&'a self, coffre: &'a Coffre) -> &'a str {
        match self {
            Self::Inviter { .. } => "Invite",
            Self::Reglages(_) => "Settings",
            Self::Bruler => "Burn the conversation",
            Self::CoffreFort(_) => "Vault",
            Self::Groupes(groupes) => if groupes.liste { "Groups" } else { "New group" },
            Self::Groupe(fiche) => &coffre.contenu.groupes[fiche.rang].nom,
            Self::Images(_) | Self::Agrandie(_) => "Send an image",
            Self::Membre(membre) if membre.cle == coffre.contenu.cle_publique => "Your address",
            Self::Membre(membre) => &membre.pseudo,
        }
    }
}

fn inviter(ui: &mut Ui, texte: &str, copie_a: &mut Option<Instant>) -> Suite {
    paragraphe(ui, "They open aparte on their own drive, pick “Join with an invite” and paste this text. Your address is in it, so they'll know it's really you.", GRIS);
    ui.add_space(4.0);
    Frame::NONE.stroke(trait_net(ui.ctx(), TRAIT)).inner_margin(Margin::same(14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut job = LayoutJob::simple_format(texte.to_owned(), TextFormat { font_id: mono(13.0), color: BLANC, line_height: Some(20.0), ..Default::default() });
        // Sans ça, le texte casse sur les tirets de l'invitation et laisse des lignes presque vides.
        job.wrap = egui::text::TextWrapping { max_width: ui.available_width(), break_anywhere: true, ..Default::default() };
        ui.label(job);
    });
    ui.add_space(4.0);
    avertissement(ui, "Anyone with this text can join the group. Hand it over in person or through Signal, never in public.", BLANC);
    ui.add_space(6.0);
    let copie = copie_a.is_some_and(|quand| quand.elapsed() < Duration::from_secs(3));
    if copie {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
    if copie_a.is_some() {
        paragraphe(ui, "It's cleared from your clipboard in a minute, or when you lock aparte. If you unplug the drive before that, it stays there.", GRIS);
    }
    let libelle = if copie { "Invite copied" } else { "Copy invite" };
    if Bouton::new(libelle, Genre::Principal).montrer(ui).clicked() && copier_un_moment(texte.to_owned()) {
        *copie_a = Some(Instant::now());
    }
    Suite::Rester
}

/// Le signe et l'adresse entière, par groupes : un groupe sur deux est gris pour ne pas perdre sa ligne.
fn carte_adresse(ui: &mut Ui, cle: &[u8; 32], couleur: Color32) {
    const SIGNE: f32 = 78.0;
    const ECART: f32 = 20.0;
    let adresse = Adresse::de_cle(cle);
    let police = mono(16.0);
    let chasse = ui.fonts_mut(|f| f.glyph_width(&police, '0'));
    let place = ui.available_width() - SIGNE - ECART;
    let par_ligne = (place / chasse) as usize;
    let mut texte = LayoutJob::default();
    let mut occupe = 0;
    for (i, groupe) in adresse.groupes().into_iter().enumerate() {
        let a_la_ligne = occupe + 1 + groupe.len() > par_ligne;
        let separateur = if i == 0 { "" } else if a_la_ligne { "\n" } else { " " };
        occupe = if i == 0 || a_la_ligne { groupe.len() } else { occupe + 1 + groupe.len() };
        let format = TextFormat { font_id: police.clone(), color: if i % 2 == 0 { couleur } else { GRIS }, line_height: Some(26.0), ..Default::default() };
        texte.append(&format!("{separateur}{groupe}"), 0.0, format);
    }
    let galley = ui.painter().layout_job(texte);
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), SIGNE.max(galley.size().y)), Sense::hover());
    peindre_empreinte(ui.painter(), rect.min, SIGNE, cle, couleur);
    ui.painter().galley(rect.min + vec2(SIGNE + ECART, (rect.height() - galley.size().y) / 2.0), galley, couleur);
    reponse.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, adresse.to_string()));
}

/// L'adresse est publique : elle reste dans le presse-papiers, contrairement à une invitation.
fn bouton_copier_adresse(ui: &mut Ui, cle: &[u8; 32], genre: Genre, copie_a: &mut Option<Instant>) {
    let copiee = copie_a.is_some_and(|quand| quand.elapsed() < Duration::from_secs(2));
    if copiee {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    if Bouton::new(if copiee { "Address copied" } else { "Copy my address" }, genre).encadre().montrer(ui).clicked() {
        ui.ctx().copy_text(Adresse::de_cle(cle).to_string());
        *copie_a = Some(Instant::now());
    }
}

impl Membre {
    fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        ui.spacing_mut().item_spacing.y = 14.0;
        let moi = self.cle == coffre.contenu.cle_publique;
        let verifie = coffre.contenu.verifie(&self.cle);
        carte_adresse(ui, &self.cle, if self.usurpe && !verifie { ROUGE } else { BLANC });
        if moi {
            paragraphe(ui, "Your address is public, like a Bitcoin address: put it on your profile, give it to anyone. Its private key never leaves your drive, so no one else can connect with this address.", GRIS);
            bouton_copier_adresse(ui, &self.cle, Genre::Principal, &mut self.copie_a);
            return Suite::Rester;
        }
        if verifie {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                peindre_icone(ui, icone::verifie(), rect.center(), 20.0, BLANC);
                ui.with_layout(Layout::top_down(Align::Min), |ui| paragraphe(ui, "Address verified. If someone else takes this name, aparte will warn you.", BLANC));
            });
            if Bouton::new("Remove verification", Genre::Discret).encadre().montrer(ui).clicked() {
                return self.accorder(coffre, false);
            }
            return Suite::Rester;
        }
        if self.usurpe {
            avertissement(ui, "You already know someone by this name, with a different address. Don't tell them anything until you've checked.", ROUGE);
        }
        paragraphe(ui, "Ask for their address some other way, face to face or through Signal. If it matches, it's really them.", GRIS);
        let champ = Champ { libelle: "Address they gave you", ..Default::default() }.montrer(ui, &mut self.recue);
        if champ.changed() {
            self.erreur = None;
        }
        if let Some(erreur) = &self.erreur {
            avertissement(ui, erreur, ROUGE);
        }
        let rempli = !self.recue.trim().is_empty();
        let mut suite = Suite::Rester;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            let demande = Bouton::new("Verify", Genre::Principal).actif(rempli).montrer(ui).clicked();
            if rempli && (demande || entree_pressee(ui, &champ)) {
                match Adresse::lire(&self.recue) {
                    Ok(recue) if recue == Adresse::de_cle(&self.cle) => suite = self.accorder(coffre, true),
                    Ok(_) => self.erreur = Some("That's not the same address. The person connected isn't who you think.".into()),
                    Err(erreur) => self.erreur = Some(erreur.into()),
                }
            }
            // Jamais à côté d'une adresse collée : on ne valide pas à l'œil ce que la comparaison vient de refuser.
            if !rempli && Bouton::new("I compared them, they match", Genre::Discret).encadre().montrer(ui).clicked() {
                suite = self.accorder(coffre, true);
            }
        });
        suite
    }

    fn accorder(&mut self, coffre: &mut Coffre, verifie: bool) -> Suite {
        let avant = coffre.contenu.connus.clone();
        if verifie {
            coffre.contenu.retenir(self.cle, &self.pseudo, Some(true));
        } else {
            coffre.contenu.douter(&self.cle);
        }
        if let Err(erreur) = coffre.enregistrer() {
            coffre.contenu.connus = avant;
            self.erreur = Some(erreur.to_string());
            return Suite::Rester;
        }
        self.usurpe = coffre.contenu.usurpe(&self.cle, &self.pseudo);
        self.recue.clear();
        self.erreur = None;
        Suite::Confiance(self.cle)
    }
}

fn bruler(ui: &mut Ui) -> Suite {
    paragraphe(ui, "Every message in this group disappears right away, from your screen and from everyone who's connected. You can't undo it.", GRIS);
    ui.add_space(2.0);
    paragraphe(ui, "It doesn't erase what someone already photographed or wrote down.", GRIS);
    ui.add_space(8.0);
    if Bouton::new("Burn for everyone", Genre::Danger).encadre().montrer(ui).clicked() { Suite::Bruler } else { Suite::Rester }
}

impl Reglages {
    fn note(&self, ui: &mut Ui, rubrique: Rubrique) {
        match &self.note {
            Some((ici, Ok(message))) if *ici == rubrique => paragraphe(ui, message, BLANC),
            Some((ici, Err(message))) if *ici == rubrique => avertissement(ui, message, ROUGE),
            _ => {}
        }
    }

    fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        let mut suite = Suite::Rester;
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);

        let pseudo = Champ { libelle: "Name", max: PSEUDO_MAX, ..Default::default() }.montrer(ui, &mut self.pseudo);
        let change = nettoyer_pseudo(&self.pseudo).filter(|p| *p != coffre.contenu.pseudo);
        let reserve = change.as_deref().and_then(|p| choisir_pseudo(p).err());
        let demande = Bouton::new("Change name", Genre::Discret).encadre().actif(change.is_some()).montrer(ui).clicked();
        let demande = demande || entree_pressee(ui, &pseudo);
        if let (Some(erreur), true) = (reserve, demande) {
            self.note = Some((Rubrique::Pseudo, Err(erreur.into())));
        } else if let (Some(nouveau), true) = (change, demande) {
            let ancien = std::mem::replace(&mut coffre.contenu.pseudo, nouveau);
            match coffre.enregistrer() {
                Ok(()) => {
                    self.pseudo = coffre.contenu.pseudo.clone();
                    self.note = Some((Rubrique::Pseudo, Ok("Name changed.")));
                    suite = Suite::Pseudo;
                }
                Err(erreur) => {
                    coffre.contenu.pseudo = ancien;
                    self.note = Some((Rubrique::Pseudo, Err(erreur.to_string())));
                }
            }
        }
        self.note(ui, Rubrique::Pseudo);

        rubrique(ui, "Your address");
        carte_adresse(ui, &coffre.contenu.cle_publique, BLANC);
        bouton_copier_adresse(ui, &coffre.contenu.cle_publique, Genre::Discret, &mut self.adresse_copiee_a);

        rubrique(ui, "Privacy and display");
        let regles = |coffre: &Coffre| {
            let c = &coffre.contenu;
            (c.brouiller_en_arriere_plan, c.captures_permises, c.animations_reduites, c.frappe)
        };
        let avant = regles(coffre);
        let mut refuser = !coffre.contenu.captures_permises;
        bascule(ui, &mut refuser, "Block screenshots", AIDE_CAPTURES);
        coffre.contenu.captures_permises = !refuser;
        bascule(ui, &mut coffre.contenu.brouiller_en_arriere_plan, "Scramble messages in the background", "They become unreadable as soon as you switch to another window.");
        bascule(ui, &mut coffre.contenu.frappe, "Show when I'm typing", "Others see “is typing” next to your name, never what you write.");
        bascule(ui, &mut coffre.contenu.animations_reduites, "Reduce motion", "Messages show up readable right away.");
        if avant != regles(coffre) {
            refuser_captures(ui.ctx(), refuser);
            reduire_animations(ui.ctx(), coffre.contenu.animations_reduites);
            self.note = coffre.enregistrer().err().map(|e| (Rubrique::Affichage, Err(e.to_string())));
        }
        self.note(ui, Rubrique::Affichage);

        rubrique(ui, "Notifications");
        let avant = (coffre.contenu.son, coffre.contenu.notification);
        bascule(ui, &mut coffre.contenu.son, "Play a sound", "Two short notes when a message or an image comes in.");
        bascule(ui, &mut coffre.contenu.notification, "Notify in the top right corner", if fenetre_possible() { AIDE_NOTIFICATION } else { AIDE_WAYLAND });
        if avant != (coffre.contenu.son, coffre.contenu.notification) {
            if coffre.contenu.son && !avant.0 {
                crate::son::jouer();
            }
            self.note = coffre.enregistrer().err().map(|e| (Rubrique::Notifications, Err(e.to_string())));
        }
        self.note(ui, Rubrique::Notifications);

        rubrique(ui, "Passcode");
        for (libelle, valeur) in [("Current passcode", &mut self.ancien), ("New passcode", &mut self.nouveau), ("New passcode again", &mut self.confirmation)] {
            Champ { libelle, secret: true, ..Default::default() }.montrer(ui, valeur);
        }
        let rempli = ![&self.ancien, &self.nouveau, &self.confirmation].iter().any(|c| c.is_empty());
        if Bouton::new("Change passcode", Genre::Discret).encadre().actif(rempli).montrer(ui).clicked() {
            self.note = Some((Rubrique::Code, self.changer_code(coffre)));
        }
        self.note(ui, Rubrique::Code);
        suite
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
        Ok("Passcode changed.")
    }
}

const CHOIX_GROUPE: [&str; 2] = ["Create", "Join with an invite"];

impl Groupes {
    fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre, situation: &Situation<'_>) -> Suite {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        let mut suite = Suite::Rester;
        if self.liste {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (rang, (groupe, (non_lus, pings, coupe))) in coffre.contenu.groupes.iter().zip(situation.groupes).enumerate() {
                    if ligne_groupe(ui, &groupe.nom, rang == situation.rang, *non_lus, *pings, *coupe) {
                        suite = Suite::ChangerGroupe(rang);
                    }
                }
            });
            rubrique(ui, "New group");
        }
        if coffre.contenu.groupes.len() >= GROUPES_MAX {
            paragraphe(ui, &format!("You're in {GROUPES_MAX} groups, the most aparte can keep open. Leave one to add another."), GRIS);
            return suite;
        }
        let avant = self.mode;
        alternative(ui, CHOIX_GROUPE, &mut self.mode);
        let valider = if self.mode == 0 {
            paragraphe(ui, "Starts empty, with its own secret. Invite people once it's created.", GRIS);
            let nom = Champ { libelle: "Group name", max: PSEUDO_MAX, ..Default::default() }.montrer(ui, &mut self.nom);
            let relais = Champ { libelle: "Relay server", max: 200, ..Default::default() }.montrer(ui, &mut self.relais);
            if nom.changed() || relais.changed() {
                self.erreur = None;
            }
            entree_pressee(ui, &nom) || entree_pressee(ui, &relais)
        } else {
            let invitation = Champ { libelle: "Invite", lignes: 3, max: 1200, ..Default::default() }.montrer(ui, &mut self.invitation);
            if invitation.changed() {
                self.erreur = None;
            }
            if let Ok(lue) = Invitation::lire(&self.invitation) {
                let nom = lue.nom.as_deref().and_then(nettoyer_nom);
                let presentation = nom.map_or_else(String::new, |nom| format!("“{nom}”. "));
                paragraphe(ui, &format!("{presentation}This group goes through {}, picked by whoever invited you. That server will see your IP address, not your messages.", lue.relais), GRIS);
            }
            false
        };
        if self.mode != avant {
            self.erreur = None;
        }
        if let Some(erreur) = &self.erreur {
            avertissement(ui, erreur, ROUGE);
        }
        let pret = if self.mode == 0 { !self.nom.trim().is_empty() } else { !self.invitation.trim().is_empty() };
        let clic = Bouton::new(if self.mode == 0 { "Create group" } else { "Join group" }, Genre::Principal).actif(pret).montrer(ui).clicked();
        if pret && (clic || valider) {
            match self.ajouter(coffre) {
                Ok(fait) => suite = fait,
                Err(erreur) => self.erreur = Some(erreur),
            }
        }
        suite
    }

    fn ajouter(&self, coffre: &mut Coffre) -> Result<Suite, String> {
        let contenu = &coffre.contenu;
        let groupe = if self.mode == 0 {
            let nom = nettoyer_nom(&self.nom).ok_or("The name needs at least one letter or number.")?;
            Groupe { nom: contenu.nom_libre(&nom), secret: hasard().map_err(|e| e.to_string())?, relais: verifier_relais(&self.relais)?, inviteur: None }
        } else {
            let invitation = Invitation::lire(&self.invitation)?;
            // Deux fois le même groupe, ce serait deux connexions avec la même identité.
            if let Some(rang) = contenu.groupes.iter().position(|g| g.secret == invitation.secret) {
                return Ok(Suite::ChangerGroupe(rang));
            }
            let nom = invitation.nom.as_deref().and_then(nettoyer_nom).unwrap_or_else(|| "Group".into());
            let inviteur = Some(invitation.inviteur).filter(|adresse| *adresse != Adresse::de_cle(&contenu.cle_publique));
            Groupe { nom: contenu.nom_libre(&nom), secret: invitation.secret, relais: invitation.relais.clone(), inviteur }
        };
        coffre.contenu.groupes.push(groupe);
        coffre.enregistrer().map_err(|erreur| {
            coffre.contenu.groupes.pop();
            erreur.to_string()
        })?;
        Ok(Suite::GroupeAjoute)
    }
}

impl FicheGroupe {
    fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre, presents: &[Present]) -> Suite {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        let champ = Champ { libelle: "Group name, only on your side", max: PSEUDO_MAX, ..Default::default() }.montrer(ui, &mut self.nom);
        let change = nettoyer_nom(&self.nom).filter(|nom| *nom != coffre.contenu.groupes[self.rang].nom);
        let renommer = Bouton::new("Rename", Genre::Discret).encadre().actif(change.is_some()).montrer(ui).clicked() || entree_pressee(ui, &champ);
        if let (Some(nouveau), true) = (change, renommer) {
            self.note = Some(self.renommer(coffre, &nouveau));
        }
        match &self.note {
            Some(Ok(message)) => paragraphe(ui, message, BLANC),
            Some(Err(message)) => avertissement(ui, message, ROUGE),
            None => {}
        }

        rubrique(ui, "People here");
        let mut suite = Suite::Rester;
        let fiche = ScrollArea::vertical().id_salt("membres-du-groupe").max_height(240.0).auto_shrink([false, true]).show(ui, |ui| lister_membres(ui, &coffre.contenu, presents)).inner;
        if let Some(fiche) = fiche {
            suite = Suite::Ouvrir(fiche);
        }
        if Bouton::new("Invite someone", Genre::Principal).montrer(ui).clicked() {
            suite = Suite::Ouvrir(Panneau::inviter(coffre, self.rang));
        }

        rubrique(ui, "Leave");
        if coffre.contenu.groupes.len() == 1 {
            paragraphe(ui, "This is your only group. Create or join another one before leaving it.", GRIS);
            return suite;
        }
        paragraphe(ui, "aparte forgets this group's secret: you'll need a new invite to come back. Your messages stay on other people's screens, burn them first if you need to.", GRIS);
        let libelle = if self.quitter { "Leave for good" } else { "Leave group" };
        if Bouton::new(libelle, Genre::Danger).encadre().montrer(ui).clicked() {
            if !std::mem::replace(&mut self.quitter, true) {
                return suite;
            }
            let quitte = coffre.contenu.groupes.remove(self.rang);
            match coffre.enregistrer() {
                Ok(()) => return Suite::GroupeQuitte(self.rang),
                Err(erreur) => {
                    coffre.contenu.groupes.insert(self.rang, quitte);
                    self.note = Some(Err(erreur.to_string()));
                }
            }
        }
        suite
    }

    fn renommer(&mut self, coffre: &mut Coffre, nouveau: &str) -> Result<&'static str, String> {
        // Le nom actuel ne compte pas comme déjà pris : changer seulement sa casse doit marcher.
        let ancien = std::mem::take(&mut coffre.contenu.groupes[self.rang].nom);
        coffre.contenu.groupes[self.rang].nom = coffre.contenu.nom_libre(nouveau);
        if let Err(erreur) = coffre.enregistrer() {
            coffre.contenu.groupes[self.rang].nom = ancien;
            return Err(erreur.to_string());
        }
        self.nom.clone_from(&coffre.contenu.groupes[self.rang].nom);
        Ok("Group renamed.")
    }
}

fn rubrique(ui: &mut Ui, nom: &str) {
    ui.add_space(14.0);
    titre(ui, nom, 16.0);
}
