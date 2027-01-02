//! Les fenêtres par-dessus la conversation : groupes, invitations reçues, personnes, images, brûler.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Id, Layout, ScrollArea, Sense, TextFormat, Ui, text::LayoutJob, vec2};
use zeroize::{Zeroize, Zeroizing};

use super::accueil::Lieu;
use super::cadre::fenetre;
use super::conversation::lister_membres;
use super::fil::Present;
use super::images::{Images, Vue, agrandir};
use super::matrice::peindre_empreinte;
use super::theme::*;
use crate::adresse::Adresse;
use crate::coffre::{Coffre, Contenu, Duo, GROUPES_MAX, Groupe, PERSONNES_MAX, hasard};
use crate::photo::Photo;
use crate::pseudo::{PSEUDO_MAX, meme_nom, nettoyer_nom};
use crate::salon::{Invitation, RELAIS_MAX, verifier_relais};

pub enum Suite {
    Rester,
    Fermer,
    Pseudo,
    Bruler,
    Image(Photo),
    Ouvrir(Panneau),
    /// La fiche de la personne à qui on parle.
    Fiche,
    Aller(Lieu),
    /// Le dernier groupe du coffre vient d'y entrer.
    GroupeAjoute,
    /// Ce groupe vient de sortir du coffre.
    GroupeQuitte(usize),
    /// Le nom donné à cette personne vient de changer.
    Renomme(usize),
    /// Une invitation à deux vient d'être copiée : elle entre dans le coffre.
    Donner { groupe: Groupe, texte: Zeroizing<String> },
    /// Le nom donné à celui qu'on attend.
    NommerAttente(String),
    /// Cette invitation ne mènera plus à personne.
    Annuler(usize),
    /// Une invitation reçue dans une discussion. `sur` : son relais est déjà connu, rien de plus à lire avant d'entrer.
    Rejoindre { invitation: Zeroizing<String>, sur: bool },
    /// La confiance accordée à cette clé vient de changer.
    Confiance([u8; 32]),
}

pub enum Panneau {
    Bruler,
    Nouveau(Box<Nouveau>),
    Rejoindre(Box<Rejoindre>),
    Groupe(FicheGroupe),
    Personne(Box<Personne>),
    Membre(Membre),
    Images(Box<Images>),
    Agrandie(Vue),
}

/// Ce qu'un panneau doit savoir de la conversation.
pub struct Situation<'a> {
    /// Le nom de l'autre, dans une discussion à deux.
    pub autre: Option<String>,
    pub presents: &'a [Present],
    pub lisible: bool,
}

/// Créer un groupe.
pub struct Nouveau {
    nom: String,
    relais: String,
    erreur: Option<String>,
}

/// Une invitation à coller, de groupe ou à deux.
pub struct Rejoindre {
    invitation: String,
    /// Arrivée par un message, et pas collée à la main.
    recue: bool,
    erreur: Option<String>,
}

impl Drop for Rejoindre {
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

/// La personne d'une discussion à deux : son adresse, le nom qu'on lui donne, et de quoi la retirer.
pub struct Personne {
    rang: usize,
    nom: String,
    /// Rien tant qu'elle n'est jamais venue.
    membre: Option<Membre>,
    retirer: bool,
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

impl Panneau {
    pub fn nouveau(contenu: &Contenu) -> Self {
        Self::Nouveau(Box::new(Nouveau { nom: String::new(), relais: contenu.relais.clone(), erreur: None }))
    }

    /// Un champ vide où coller une invitation.
    pub fn coller() -> Self {
        Self::rejoindre("", false, None)
    }

    /// Une invitation reçue dans un message. `erreur` : pourquoi elle n'a pas pu servir d'un seul clic.
    pub fn recue(invitation: &str, erreur: Option<String>) -> Self {
        Self::rejoindre(invitation, true, erreur)
    }

    fn rejoindre(invitation: &str, recue: bool, erreur: Option<String>) -> Self {
        // Un champ qui grandit laisserait des bouts de l'invitation derrière lui.
        let mut place = String::with_capacity(4 * INVITATION_MAX);
        place.push_str(invitation);
        Self::Rejoindre(Box::new(Rejoindre { invitation: place, recue, erreur }))
    }

    pub fn personne(contenu: &Contenu, rang: usize, present: Option<&Present>) -> Self {
        let groupe = &contenu.groupes[rang];
        let membre = groupe.correspondant().map(|cle| {
            // La confiance va au nom que la personne annonce, pas à celui que l'utilisateur lui donne.
            let connu = contenu.connus.iter().find(|c| c.cle == cle).map(|c| &c.pseudo);
            let annonce = present.map(|p| &p.annonce).or(connu).cloned().unwrap_or_else(|| contenu.titre(groupe));
            Membre { cle, usurpe: present.is_some_and(|p| p.usurpe), pseudo: annonce, recue: String::new(), erreur: None, copie_a: None }
        });
        Self::Personne(Box::new(Personne { rang, nom: groupe.nom.clone(), membre, retirer: false, note: None }))
    }

    pub fn groupe(coffre: &Coffre, rang: usize) -> Self {
        Self::Groupe(FicheGroupe { rang, nom: coffre.contenu.groupes[rang].nom.clone(), quitter: false, note: None })
    }

    pub fn membre(cle: [u8; 32], pseudo: &str, usurpe: bool) -> Self {
        Self::Membre(Membre { cle, pseudo: pseudo.to_owned(), usurpe, recue: String::new(), erreur: None, copie_a: None })
    }

    pub fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre, situation: Situation<'_>) -> Suite {
        if let Self::Agrandie(vue) = self {
            return agrandir(ui, vue, situation.lisible);
        }
        let id = Id::unique("panneau").with(std::mem::discriminant(self));
        let largeur = if matches!(self, Self::Images(_)) { 560.0 } else { 460.0 };
        let nom = self.nom(coffre);
        let (suite, fermer) = fenetre(ui.ctx(), id, &nom, largeur, |ui| match self {
            Self::Bruler => bruler(ui, situation.autre.as_deref()),
            Self::Nouveau(nouveau) => nouveau.montrer(ui, coffre),
            Self::Rejoindre(rejoindre) => rejoindre.montrer(ui, coffre),
            Self::Personne(personne) => personne.montrer(ui, coffre),
            Self::Groupe(fiche) => fiche.montrer(ui, coffre, situation.presents),
            Self::Membre(membre) => membre.montrer(ui, coffre),
            Self::Images(images) => images.montrer(ui, situation.presents.len(), situation.lisible),
            Self::Agrandie(_) => Suite::Rester,
        });
        // Échap et un clic peuvent tomber dans la même image : ce que le clic vient de faire passe d'abord.
        match suite {
            Suite::Rester if fermer => Suite::Fermer,
            suite => suite,
        }
    }

    fn nom(&self, coffre: &Coffre) -> String {
        let contenu = &coffre.contenu;
        match self {
            Self::Bruler => "Burn the conversation".into(),
            Self::Nouveau(_) => "New group".into(),
            Self::Rejoindre(_) => "Join with an invite".into(),
            Self::Groupe(FicheGroupe { rang, .. }) => contenu.groupes[*rang].nom.clone(),
            Self::Personne(personne) => contenu.titre(&contenu.groupes[personne.rang]),
            Self::Images(_) | Self::Agrandie(_) => "Send an image".into(),
            Self::Membre(membre) if membre.cle == contenu.cle_publique => "Your address".into(),
            Self::Membre(membre) => membre.pseudo.clone(),
        }
    }
}

const INVITATION_MAX: usize = 1200;

/// Pourquoi on ne peut plus en ajouter.
pub fn complet(contenu: &Contenu, a_deux: bool) -> Option<String> {
    let nombre = contenu.compter(a_deux);
    match a_deux {
        true if nombre >= PERSONNES_MAX => Some(format!("You have {PERSONNES_MAX} people, the most aparte can keep open. Remove one to add another.")),
        false if nombre >= GROUPES_MAX => Some(format!("You're in {GROUPES_MAX} groups, the most aparte can keep open. Leave one to add another.")),
        _ => None,
    }
}

/// Rien ne reste en mémoire si la clé USB refuse d'écrire.
pub fn ajouter(coffre: &mut Coffre, groupe: Groupe) -> Result<Suite, String> {
    if let Some(complet) = complet(&coffre.contenu, groupe.a_deux()) {
        return Err(complet);
    }
    coffre.contenu.groupes.push(groupe);
    coffre.enregistrer().map_err(|erreur| {
        coffre.contenu.groupes.pop();
        erreur.to_string()
    })?;
    Ok(Suite::GroupeAjoute)
}

/// Ce qu'une invitation ouvre, avant de s'en servir.
enum Entree {
    Deja(usize),
    /// Elle vient de cette clé USB.
    Sienne,
    Neuve(Invitation),
}

fn lire_entree(contenu: &Contenu, texte: &str) -> Result<Entree, &'static str> {
    let invitation = Invitation::lire(texte)?;
    let deja = contenu.groupes.iter().position(|g| g.secret == invitation.secret);
    let sienne = invitation.a_deux && invitation.inviteur == Adresse::de_cle(&contenu.cle_publique);
    Ok(match deja {
        // Deux fois le même groupe, ce serait deux connexions avec la même identité.
        Some(rang) if !contenu.groupes[rang].en_attente() => Entree::Deja(rang),
        _ if deja.is_some() || sienne => Entree::Sienne,
        _ => Entree::Neuve(invitation),
    })
}

/// `recue` : elle vient d'un message. Celui qui l'écrit y met l'adresse qu'il veut, souvent la sienne : elle ne prouve rien.
pub fn rejoindre(coffre: &mut Coffre, texte: &str, recue: bool) -> Result<Suite, String> {
    let contenu = &coffre.contenu;
    let invitation = match lire_entree(contenu, texte)? {
        Entree::Deja(rang) => return Ok(Suite::Aller(Lieu::Fil(rang))),
        Entree::Sienne => return Err(SIENNE.into()),
        Entree::Neuve(invitation) => invitation,
    };
    // À deux, cette adresse est la seule admise : sans elle, la place serait au premier venu.
    let inviteur = Some(invitation.inviteur).filter(|adresse| *adresse != Adresse::de_cle(&contenu.cle_publique) && (invitation.a_deux || !recue));
    let (nom, duo) = if invitation.a_deux {
        (String::new(), Some(Duo::default()))
    } else {
        let nom = invitation.nom.as_deref().and_then(nettoyer_nom).unwrap_or_else(|| "Group".into());
        (contenu.nom_libre(&nom), None)
    };
    ajouter(coffre, Groupe { nom, secret: invitation.secret, relais: invitation.relais.clone(), inviteur, duo })
}

const SIENNE: &str = "That's your own invite. Hand it over to the person you want to talk to.";

/// Le signe et l'adresse entière, par groupes : un groupe sur deux est gris pour ne pas perdre sa ligne.
pub fn carte_adresse(ui: &mut Ui, cle: &[u8; 32], couleur: Color32) {
    ecrire_adresse(ui, &Adresse::de_cle(cle), Some(cle), couleur);
}

/// Sans la clé, le signe ne peut pas être dessiné.
fn ecrire_adresse(ui: &mut Ui, adresse: &Adresse, cle: Option<&[u8; 32]>, couleur: Color32) {
    const SIGNE: f32 = 78.0;
    const ECART: f32 = 20.0;
    let retrait = if cle.is_some() { SIGNE + ECART } else { 0.0 };
    let police = mono(16.0);
    let chasse = ui.fonts_mut(|f| f.glyph_width(&police, '0'));
    let place = ui.available_width() - retrait;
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
    let hauteur = if cle.is_some() { SIGNE.max(galley.size().y) } else { galley.size().y };
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), hauteur), Sense::hover());
    if let Some(cle) = cle {
        peindre_empreinte(ui.painter(), rect.min, SIGNE, cle, couleur);
    }
    ui.painter().galley(rect.min + vec2(retrait, (rect.height() - galley.size().y) / 2.0), galley, couleur);
    reponse.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, adresse.to_string()));
}

/// L'adresse est publique : elle reste dans le presse-papiers, contrairement à une invitation.
pub fn bouton_copier_adresse(ui: &mut Ui, cle: &[u8; 32], genre: Genre, copie_a: &mut Option<Instant>) {
    let copiee = copie_a.is_some_and(|quand| quand.elapsed() < Duration::from_secs(2));
    if copiee {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    if Bouton::new(if copiee { "Address copied" } else { "Copy my address" }, genre).avec(if copiee { icone::valider() } else { icone::copier() }).encadre().montrer(ui).clicked() {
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
                let (rect, _) = ui.allocate_exact_size(vec2(ICONE, 20.0), Sense::hover());
                peindre_icone(ui, icone::verifie(), rect.center(), ICONE, BLANC);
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

fn bruler(ui: &mut Ui, autre: Option<&str>) -> Suite {
    let chez = autre.map_or_else(|| "in this group disappears right away, from your screen and from everyone who's connected".into(), |nom| format!("in this chat disappears right away, from your screen and from {nom}'s"));
    paragraphe(ui, &format!("Every message {chez}. You can't undo it."), GRIS);
    ui.add_space(2.0);
    paragraphe(ui, "It doesn't erase what someone already photographed or wrote down.", GRIS);
    ui.add_space(8.0);
    if Bouton::new(if autre.is_some() { "Burn for both" } else { "Burn for everyone" }, Genre::Danger).avec(icone::bruler()).encadre().en_feu().montrer(ui).clicked() { Suite::Bruler } else { Suite::Rester }
}

impl Nouveau {
    fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        if let Some(complet) = complet(&coffre.contenu, false) {
            paragraphe(ui, &complet, GRIS);
            return Suite::Rester;
        }
        paragraphe(ui, "Starts empty, with its own secret. Invite people once it's created.", GRIS);
        let nom = Champ { libelle: "Group name", max: PSEUDO_MAX, ..Default::default() }.montrer(ui, &mut self.nom);
        let relais = Champ { libelle: "Relay server", max: RELAIS_MAX, ..Default::default() }.montrer(ui, &mut self.relais);
        prendre_le_clavier(ui, &nom);
        if nom.changed() || relais.changed() {
            self.erreur = None;
        }
        if let Some(erreur) = &self.erreur {
            avertissement(ui, erreur, ROUGE);
        }
        let pret = !self.nom.trim().is_empty();
        let clic = Bouton::new("Create group", Genre::Principal).actif(pret).montrer(ui).clicked();
        if pret && (clic || entree_pressee(ui, &nom) || entree_pressee(ui, &relais)) {
            return self.creer(coffre).unwrap_or_else(|erreur| {
                self.erreur = Some(erreur);
                Suite::Rester
            });
        }
        Suite::Rester
    }

    fn creer(&self, coffre: &mut Coffre) -> Result<Suite, String> {
        let nom = nettoyer_nom(&self.nom).ok_or("The name needs at least one letter or number.")?;
        let groupe = Groupe {
            nom: coffre.contenu.nom_libre(&nom),
            secret: hasard().map_err(|e| e.to_string())?,
            relais: verifier_relais(&self.relais)?,
            inviteur: None,
            duo: None,
        };
        ajouter(coffre, groupe)
    }
}

impl Rejoindre {
    fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        let champ = Champ { libelle: "Invite", indication: "aparte-", lignes: 3, max: INVITATION_MAX, ..Default::default() }.montrer(ui, &mut self.invitation);
        prendre_le_clavier(ui, &champ);
        if champ.changed() {
            self.erreur = None;
        }
        let contenu = &coffre.contenu;
        let lue = lire_entree(contenu, &self.invitation);
        let explication = match &lue {
            Ok(Entree::Deja(rang)) if contenu.groupes[*rang].a_deux() => format!("You already have this chat, with {}.", contenu.titre(&contenu.groupes[*rang])),
            Ok(Entree::Deja(rang)) => format!("“{}”. You're already in this group.", contenu.groupes[*rang].nom),
            Ok(Entree::Sienne) => SIENNE.into(),
            Ok(Entree::Neuve(invitation)) => {
                let quoi = match invitation.nom.as_deref().and_then(nettoyer_nom) {
                    _ if invitation.a_deux => format!("A private chat with {}. It", invitation.inviteur.courte()),
                    Some(nom) => format!("“{nom}”. This group"),
                    None => "This group".into(),
                };
                format!("{quoi} goes through {}, picked by whoever invited you. That server will see your IP address, not your messages.", invitation.relais)
            }
            Err(_) => "Paste the text you were given. It can be for a private chat or for a group.".into(),
        };
        paragraphe(ui, &explication, GRIS);
        if let Some(erreur) = &self.erreur {
            avertissement(ui, erreur, ROUGE);
        }
        let pret = !self.invitation.trim().is_empty() && !matches!(lue, Ok(Entree::Sienne));
        let libelle = if matches!(lue, Ok(Entree::Deja(_))) { "Open" } else { "Join" };
        if Bouton::new(libelle, Genre::Principal).actif(pret).montrer(ui).clicked() {
            return rejoindre(coffre, &self.invitation, self.recue).unwrap_or_else(|erreur| {
                self.erreur = Some(erreur);
                Suite::Rester
            });
        }
        Suite::Rester
    }
}

/// Le champ principal d'une fenêtre est prêt à écrire dès qu'elle s'ouvre.
fn prendre_le_clavier(ui: &Ui, champ: &egui::Response) {
    if ui.memory(|m| m.focused().is_none()) {
        champ.request_focus();
    }
}

impl Personne {
    fn montrer(&mut self, ui: &mut Ui, coffre: &mut Coffre) -> Suite {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        let mut suite = Suite::Rester;
        match &mut self.membre {
            Some(membre) => {
                if !self.nom.is_empty() && !meme_nom(&membre.pseudo, &self.nom) {
                    paragraphe(ui, &format!("They go by {}.", membre.pseudo), GRIS);
                }
                suite = membre.montrer(ui, coffre);
            }
            None => {
                if let Some(adresse) = coffre.contenu.groupes[self.rang].attendu() {
                    ecrire_adresse(ui, &adresse, None, BLANC);
                }
                paragraphe(ui, "They haven't been online since you joined. This is the address from the invite: no one else can take their place.", GRIS);
            }
        }
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);

        rubrique(ui, "Name");
        let champ = Champ { libelle: "Only on your side. Empty: the name they picked", max: PSEUDO_MAX, ..Default::default() }.montrer(ui, &mut self.nom);
        let nouveau = nettoyer_nom(&self.nom).unwrap_or_default();
        let change = nouveau != coffre.contenu.groupes[self.rang].nom;
        let renommer = Bouton::new("Rename", Genre::Discret).encadre().actif(change).montrer(ui).clicked() || entree_pressee(ui, &champ);
        if change && renommer {
            let ancien = std::mem::replace(&mut coffre.contenu.groupes[self.rang].nom, nouveau.clone());
            self.nom = nouveau;
            self.note = Some(match coffre.enregistrer() {
                Ok(()) => {
                    suite = Suite::Renomme(self.rang);
                    Ok("Renamed.")
                }
                Err(erreur) => {
                    coffre.contenu.groupes[self.rang].nom = ancien;
                    Err(erreur.to_string())
                }
            });
        }
        noter(ui, &self.note);

        rubrique(ui, "Delete");
        paragraphe(ui, "aparte forgets this chat's secret: you'll need a new invite to talk again. What you wrote stays on their screen, burn it first if you need to.", GRIS);
        let libelle = if self.retirer { "Delete for good" } else { "Delete chat" };
        if Bouton::new(libelle, Genre::Danger).avec(icone::supprimer()).encadre().montrer(ui).clicked() && std::mem::replace(&mut self.retirer, true) {
            match retirer(coffre, self.rang) {
                Ok(fait) => suite = fait,
                Err(erreur) => self.note = Some(Err(erreur)),
            }
        }
        suite
    }
}

fn noter(ui: &mut Ui, note: &Option<Result<&'static str, String>>) {
    match note {
        Some(Ok(message)) => paragraphe(ui, message, BLANC),
        Some(Err(message)) => avertissement(ui, message, ROUGE),
        None => {}
    }
}

/// Oublie un groupe ou une discussion. Il reste là si la clé USB refuse d'écrire.
pub fn retirer(coffre: &mut Coffre, rang: usize) -> Result<Suite, String> {
    let quitte = coffre.contenu.groupes.remove(rang);
    coffre.enregistrer().map_err(|erreur| {
        coffre.contenu.groupes.insert(rang, quitte);
        erreur.to_string()
    })?;
    Ok(Suite::GroupeQuitte(rang))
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
        noter(ui, &self.note);

        rubrique(ui, "People here");
        let mut suite = Suite::Rester;
        let fiche = ScrollArea::vertical().id_salt("membres-du-groupe").max_height(240.0).auto_shrink([false, true]).show(ui, |ui| lister_membres(ui, &coffre.contenu, presents)).inner;
        if let Some(fiche) = fiche {
            suite = Suite::Ouvrir(fiche);
        }
        if Bouton::new("Invite someone", Genre::Principal).avec(icone::inviter()).montrer(ui).clicked() {
            suite = Suite::Aller(Lieu::InviterDans { rang: self.rang, depuis_la_liste: false });
        }

        rubrique(ui, "Leave");
        paragraphe(ui, "aparte forgets this group's secret: you'll need a new invite to come back. Your messages stay on other people's screens, burn them first if you need to.", GRIS);
        let libelle = if self.quitter { "Leave for good" } else { "Leave group" };
        if Bouton::new(libelle, Genre::Danger).avec(icone::sortir()).encadre().montrer(ui).clicked() && std::mem::replace(&mut self.quitter, true) {
            match retirer(coffre, self.rang) {
                Ok(fait) => suite = fait,
                Err(erreur) => self.note = Some(Err(erreur)),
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
