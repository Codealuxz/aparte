//! Les fenêtres par-dessus la conversation : inviter, réglages, images, brûler.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Frame, Id, Layout, Margin, Modal, RichText, ScrollArea, Sense, Stroke, TextFormat, Ui, text::LayoutJob, vec2};
use zeroize::{Zeroize, Zeroizing};

use super::entree::{CHOIX, CODE_FACILE};
use super::images::{Images, Vue, agrandir};
use super::matrice::peindre_empreinte;
use super::presse::copier_un_moment;
use super::theme::*;
use crate::adresse::Adresse;
use crate::coffre::{CODE_MIN, Coffre, code_trop_facile, hasard};
use crate::photo::Photo;
use crate::pseudo::{choisir_pseudo, nettoyer_pseudo};
use crate::salon::{Invitation, verifier_relais};

const AIDE_CAPTURES: &str = if cfg!(windows) {
    "Windows affiche du noir à la place, y compris dans son historique d'écran."
} else if cfg!(target_os = "macos") {
    "Demandé à macOS, mais les versions récentes laissent certaines applis passer outre."
} else {
    "Sans effet sur la plupart des Linux."
};

pub enum Suite {
    Rester,
    Fermer,
    Pseudo,
    Reconnecter,
    Bruler,
    Image(Photo),
    /// La confiance accordée à cette clé vient de changer.
    Confiance([u8; 32]),
}

pub enum Panneau {
    Inviter { texte: Zeroizing<String>, copie_a: Option<Instant> },
    Reglages(Box<Reglages>),
    Bruler,
    Membre(Membre),
    Images(Box<Images>),
    Agrandie(Vue),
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
    relais: String,
    ancien: String,
    nouveau: String,
    confirmation: String,
    mode: usize,
    invitation: String,
    adresse_copiee_a: Option<Instant>,
    note: Option<(Rubrique, Result<&'static str, String>)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Rubrique {
    Pseudo,
    Code,
    Salon,
    Affichage,
}

impl Drop for Reglages {
    fn drop(&mut self) {
        for secret in [&mut self.ancien, &mut self.nouveau, &mut self.confirmation, &mut self.invitation] {
            secret.zeroize();
        }
    }
}

impl Panneau {
    pub fn inviter(coffre: &Coffre) -> Self {
        let invitation = Invitation { secret: coffre.contenu.secret_salon, inviteur: Adresse::de_cle(&coffre.contenu.cle_publique), relais: coffre.contenu.relais.clone() };
        Self::Inviter { texte: Zeroizing::new(invitation.ecrire()), copie_a: None }
    }

    pub fn reglages(coffre: &Coffre) -> Self {
        let mut reglages = Box::new(Reglages::default());
        reglages.pseudo.clone_from(&coffre.contenu.pseudo);
        reglages.relais.clone_from(&coffre.contenu.relais);
        Self::Reglages(reglages)
    }

    pub fn membre(cle: [u8; 32], pseudo: &str, usurpe: bool) -> Self {
        Self::Membre(Membre { cle, pseudo: pseudo.to_owned(), usurpe, recue: String::new(), erreur: None, copie_a: None })
    }

    /// `destinataires` et `lisible` ne servent qu'aux images : à qui elles iront, et si la fenêtre est au premier plan.
    pub fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre, destinataires: usize, lisible: bool) -> Suite {
        if let Self::Agrandie(vue) = self {
            return agrandir(ui, vue, lisible);
        }
        let ecran = ui.ctx().content_rect().size();
        let largeur = (ecran.x - 72.0).min(if matches!(self, Self::Images(_)) { 560.0 } else { 460.0 });
        let ouverture = ui.ctx().animate_bool_with_time(Id::unique("panneau").with(std::mem::discriminant(self)), true, ui.style().animation_time);
        let hauteur_max = ecran.y - 180.0;
        let fenetre = Modal::new(Id::unique("panneau"))
            .backdrop_color(Color32::from_black_alpha(190))
            .frame(Frame::NONE.fill(NOIR).stroke(Stroke::new(1.0, GRIS)).inner_margin(Margin::same(24)))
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
                        if Bouton::new("Fermer", Genre::Discret).icone_seule(icone::fermer()).montrer(ui).clicked() {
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
                        Self::Membre(membre) => membre.montrer(ui, coffre),
                        Self::Images(images) => images.montrer(ui, destinataires, lisible),
                        Self::Agrandie(_) => Suite::Rester,
                    };
                    if !matches!(demande, Suite::Rester) {
                        suite = demande;
                    }
                });
                suite
            });
        if fenetre.should_close() { Suite::Fermer } else { fenetre.inner }
    }

    fn nom<'a>(&'a self, coffre: &Coffre) -> &'a str {
        match self {
            Self::Inviter { .. } => "Inviter",
            Self::Reglages(_) => "Réglages",
            Self::Bruler => "Brûler la conversation",
            Self::Images(_) | Self::Agrandie(_) => "Envoyer une image",
            Self::Membre(membre) if membre.cle == coffre.contenu.cle_publique => "Ton adresse",
            Self::Membre(membre) => &membre.pseudo,
        }
    }
}

fn inviter(ui: &mut Ui, texte: &str, copie_a: &mut Option<Instant>) -> Suite {
    paragraphe(ui, "L'autre lance aparte sur sa propre clé, choisit «\u{a0}J'ai une invitation\u{a0}» et colle ce texte. Ton adresse est dedans : il saura que c'est bien toi.", GRIS);
    ui.add_space(4.0);
    Frame::NONE.stroke(Stroke::new(1.0, TRAIT)).inner_margin(Margin::same(14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut job = LayoutJob::simple_format(texte.to_owned(), TextFormat { font_id: mono(13.0), color: BLANC, line_height: Some(20.0), ..Default::default() });
        // Sans ça, le texte casse sur les tirets de l'invitation et laisse des lignes presque vides.
        job.wrap = egui::text::TextWrapping { max_width: ui.available_width(), break_anywhere: true, ..Default::default() };
        ui.label(job);
    });
    ui.add_space(4.0);
    avertissement(ui, "Celui qui a ce texte peut entrer dans le salon. Donne-le de la main à la main ou par Signal, jamais sur un réseau public.", BLANC);
    ui.add_space(6.0);
    let copie = copie_a.is_some_and(|quand| quand.elapsed() < Duration::from_secs(3));
    if copie {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
    if copie_a.is_some() {
        paragraphe(ui, "Elle s'efface du presse-papiers dans une minute, ou quand tu verrouilles. Si tu retires la clé avant, elle y reste.", GRIS);
    }
    let libelle = if copie { "Invitation copiée" } else { "Copier l'invitation" };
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
    if Bouton::new(if copiee { "Adresse copiée" } else { "Copier mon adresse" }, genre).encadre().montrer(ui).clicked() {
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
            paragraphe(ui, "Ton adresse est publique, comme une adresse Bitcoin : mets-la sur ton profil, donne-la à qui tu veux. La clé privée qui va avec reste dans ton coffre, donc personne d'autre ne peut se connecter avec cette adresse.", GRIS);
            bouton_copier_adresse(ui, &self.cle, Genre::Principal, &mut self.copie_a);
            return Suite::Rester;
        }
        if verifie {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                peindre_icone(ui, icone::verifie(), rect.center(), 20.0, BLANC);
                ui.with_layout(Layout::top_down(Align::Min), |ui| paragraphe(ui, "Adresse vérifiée. Si quelqu'un d'autre prend ce pseudo, aparte te préviendra.", BLANC));
            });
            if Bouton::new("Retirer la vérification", Genre::Discret).encadre().montrer(ui).clicked() {
                return self.accorder(coffre, false);
            }
            return Suite::Rester;
        }
        if self.usurpe {
            avertissement(ui, "Tu connais déjà quelqu'un sous ce pseudo, avec une autre adresse. Ne lui dis rien avant d'avoir vérifié.", ROUGE);
        }
        paragraphe(ui, "Demande-lui son adresse par un autre moyen, de vive voix ou par Signal. Si c'est la même, c'est bien la bonne personne.", GRIS);
        let champ = Champ { libelle: "Adresse reçue", ..Default::default() }.montrer(ui, &mut self.recue);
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
            let demande = Bouton::new("Vérifier", Genre::Principal).actif(rempli).montrer(ui).clicked();
            if rempli && (demande || entree_pressee(ui, &champ)) {
                match Adresse::lire(&self.recue) {
                    Ok(recue) if recue == Adresse::de_cle(&self.cle) => suite = self.accorder(coffre, true),
                    Ok(_) => self.erreur = Some("Ce n'est pas la même adresse. La personne connectée n'est pas celle que tu crois.".into()),
                    Err(erreur) => self.erreur = Some(erreur.into()),
                }
            }
            // Jamais à côté d'une adresse collée : on ne valide pas à l'œil ce que la comparaison vient de refuser.
            if !rempli && Bouton::new("Comparée à l'œil, c'est la même", Genre::Discret).encadre().montrer(ui).clicked() {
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
    paragraphe(ui, "Les messages disparaissent tout de suite de ton écran et de celui de chaque membre connecté. C'est définitif.", GRIS);
    ui.add_space(2.0);
    paragraphe(ui, "Ça n'efface pas ce que quelqu'un aurait déjà photographié ou recopié.", GRIS);
    ui.add_space(8.0);
    if Bouton::new("Brûler pour tout le monde", Genre::Danger).encadre().montrer(ui).clicked() { Suite::Bruler } else { Suite::Rester }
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

        let pseudo = Champ { libelle: "Pseudo", max: 24, ..Default::default() }.montrer(ui, &mut self.pseudo);
        let change = nettoyer_pseudo(&self.pseudo).filter(|p| *p != coffre.contenu.pseudo);
        let reserve = change.as_deref().and_then(|p| choisir_pseudo(p).err());
        let demande = Bouton::new("Changer le pseudo", Genre::Discret).encadre().actif(change.is_some()).montrer(ui).clicked();
        let demande = demande || entree_pressee(ui, &pseudo);
        if let (Some(erreur), true) = (reserve, demande) {
            self.note = Some((Rubrique::Pseudo, Err(erreur.into())));
        } else if let (Some(nouveau), true) = (change, demande) {
            let ancien = std::mem::replace(&mut coffre.contenu.pseudo, nouveau);
            match coffre.enregistrer() {
                Ok(()) => {
                    self.pseudo = coffre.contenu.pseudo.clone();
                    self.note = Some((Rubrique::Pseudo, Ok("Pseudo changé.")));
                    suite = Suite::Pseudo;
                }
                Err(erreur) => {
                    coffre.contenu.pseudo = ancien;
                    self.note = Some((Rubrique::Pseudo, Err(erreur.to_string())));
                }
            }
        }
        self.note(ui, Rubrique::Pseudo);

        rubrique(ui, "Ton adresse");
        carte_adresse(ui, &coffre.contenu.cle_publique, BLANC);
        bouton_copier_adresse(ui, &coffre.contenu.cle_publique, Genre::Discret, &mut self.adresse_copiee_a);

        rubrique(ui, "Affichage");
        let avant = (coffre.contenu.brouiller_en_arriere_plan, coffre.contenu.captures_permises, coffre.contenu.animations_reduites);
        let mut refuser = !coffre.contenu.captures_permises;
        bascule(ui, &mut refuser, "Bloquer les captures d'écran", AIDE_CAPTURES);
        coffre.contenu.captures_permises = !refuser;
        bascule(ui, &mut coffre.contenu.brouiller_en_arriere_plan, "Brouiller les messages en arrière-plan", "Ils redeviennent illisibles dès que tu passes sur une autre fenêtre.");
        bascule(ui, &mut coffre.contenu.animations_reduites, "Réduire les animations", "Les messages s'affichent directement en clair.");
        if avant != (coffre.contenu.brouiller_en_arriere_plan, coffre.contenu.captures_permises, coffre.contenu.animations_reduites) {
            refuser_captures(ui.ctx(), refuser);
            reduire_animations(ui.ctx(), coffre.contenu.animations_reduites);
            self.note = coffre.enregistrer().err().map(|e| (Rubrique::Affichage, Err(e.to_string())));
        }
        self.note(ui, Rubrique::Affichage);

        rubrique(ui, "Code d'accès");
        for (libelle, valeur) in [("Code actuel", &mut self.ancien), ("Nouveau code", &mut self.nouveau), ("Le nouveau code, encore une fois", &mut self.confirmation)] {
            Champ { libelle, secret: true, ..Default::default() }.montrer(ui, valeur);
        }
        let rempli = ![&self.ancien, &self.nouveau, &self.confirmation].iter().any(|c| c.is_empty());
        if Bouton::new("Changer le code", Genre::Discret).encadre().actif(rempli).montrer(ui).clicked() {
            self.note = Some((Rubrique::Code, self.changer_code(coffre)));
        }
        self.note(ui, Rubrique::Code);

        rubrique(ui, "Salon");
        alternative(ui, CHOIX, &mut self.mode);
        if self.mode == 0 {
            paragraphe(ui, "Crée un salon vide avec un nouveau secret. Les anciennes invitations ne mènent plus à toi.", GRIS);
            Champ { libelle: "Serveur relais", ..Default::default() }.montrer(ui, &mut self.relais);
        } else {
            Champ { libelle: "Invitation", lignes: 3, max: 1200, ..Default::default() }.montrer(ui, &mut self.invitation);
        }
        if Bouton::new("Changer de salon", Genre::Danger).encadre().actif(self.mode == 0 || !self.invitation.is_empty()).montrer(ui).clicked() {
            match self.changer_salon(coffre) {
                Ok(()) => suite = Suite::Reconnecter,
                Err(erreur) => self.note = Some((Rubrique::Salon, Err(erreur))),
            }
        }
        self.note(ui, Rubrique::Salon);
        suite
    }

    fn changer_code(&mut self, coffre: &mut Coffre) -> Result<&'static str, String> {
        if self.nouveau.chars().count() < CODE_MIN {
            return Err(format!("Le nouveau code doit faire au moins {CODE_MIN} caractères."));
        }
        if code_trop_facile(&self.nouveau) {
            return Err(CODE_FACILE.into());
        }
        if self.nouveau != self.confirmation {
            return Err("Les deux nouveaux codes sont différents.".into());
        }
        if !coffre.code_correct(&self.ancien) {
            return Err("Le code actuel n'est pas le bon.".into());
        }
        coffre.changer_code(&self.nouveau).map_err(|e| e.to_string())?;
        for champ in [&mut self.ancien, &mut self.nouveau, &mut self.confirmation] {
            champ.zeroize();
        }
        Ok("Code changé.")
    }

    fn changer_salon(&self, coffre: &mut Coffre) -> Result<(), String> {
        let contenu = &mut coffre.contenu;
        let ancien = (contenu.secret_salon, contenu.relais.clone(), contenu.inviteur);
        (contenu.secret_salon, contenu.relais, contenu.inviteur) = if self.mode == 0 {
            (hasard().map_err(|e| e.to_string())?, verifier_relais(&self.relais)?, None)
        } else {
            let invitation = Invitation::lire(&self.invitation)?;
            (invitation.secret, invitation.relais, Some(invitation.inviteur))
        };
        coffre.enregistrer().map_err(|erreur| {
            (coffre.contenu.secret_salon, coffre.contenu.relais, coffre.contenu.inviteur) = ancien;
            erreur.to_string()
        })
    }
}

fn rubrique(ui: &mut Ui, nom: &str) {
    ui.add_space(14.0);
    titre(ui, nom, 16.0);
}
