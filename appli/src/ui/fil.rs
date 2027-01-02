//! Un groupe ouvert : son lien avec le relais, ses présents, ses messages. Il vit aussi quand un autre groupe est à l'écran.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, ColorImage, Frame, Margin, Rect, ScrollArea, Ui, UiBuilder, pos2, vec2};
use zeroize::{Zeroize, Zeroizing};

use super::annonce::{Apercu, Expediteur, Nouvelle, Quoi};
use super::billet::{Auteur, BORD, Billet, Citation, Clic, Contexte, Marge};
use super::conversation::HAUTEUR_FRAPPE;
use super::feu::{Brasier, Trace};
use super::images::Vue;
use super::matrice::peindre_attente;
use super::panneaux::Panneau;
use super::theme::*;
use crate::adresse::Adresse;
use crate::coffre::{Coffre, Contenu, Groupe, hasard};
use crate::mentions;
use crate::photo::Photo;
use crate::pseudo::meme_nom;
use crate::reseau::{Acces, Evenement, IdMembre, Lien, Ordre, Reseau};
use crate::session::{Reference, TEXTE_MAX};

const BILLETS_MAX: usize = 500;
const LETTRES_MAX: usize = 300_000;
/// Les alertes partent du fil en dernier, sauf si quelqu'un en provoque sans fin.
const ALERTES_MAX: usize = 50;
/// Une grande image prend une dizaine de mégaoctets une fois ouverte.
const IMAGES_MAX: usize = 16;
/// Le billet qui dit chez qui la conversation est effacée.
const NUMERO_BRULAGE: u64 = u64::MAX;
const SUITE: Duration = Duration::from_secs(120);
const LECTEURS_MAX: usize = 256;
const DUREE_ECLAT: f32 = 1.4;
/// Plus long que `FRAPPE` : un écrit qui continue ne fait pas clignoter la ligne.
const FRAPPE_MAX: Duration = Duration::from_secs(5);
const FRAPPE: Duration = Duration::from_secs(3);

pub struct Present {
    pub id: IdMembre,
    pub cle: [u8; 32],
    pub pseudo: String,
    pub usurpe: bool,
}

pub struct Fil {
    pub presents: Vec<Present>,
    pub reseau: Reseau,
    pub lien: Lien,
    pub lien_depuis: Instant,
    pub saisie: String,
    pub reponse: Option<Reference>,
    /// Arrivés pendant qu'un autre groupe était à l'écran.
    pub non_lus: usize,
    pub pings: usize,
    /// La dernière fois que les autres ont su que l'utilisateur écrivait.
    pub frappe_dite: Option<Instant>,
    /// Depuis quand un pseudo attend d'être écrit sur la clé.
    pub a_enregistrer: Option<Instant>,
    /// Ceux qui sont en train d'écrire, et quand ils l'ont dit.
    ecrivent: Vec<(IdMembre, Instant)>,
    billets: Vec<Billet>,
    /// Tous ceux qui ont pu lire depuis le dernier brûlage, même repartis.
    lecteurs: Vec<([u8; 32], String)>,
    /// Ceux qui n'ont pas encore confirmé avoir tout effacé.
    a_bruler: Vec<([u8; 32], String)>,
    /// Trop d'inconnus sont passés, et l'utilisateur le sait.
    foule_signalee: bool,
    /// Le message cité qu'on vient de chercher : depuis quand, et s'il faut encore y défiler.
    retrouve: Option<(Reference, Instant, bool)>,
    /// Où sont les lignes à l'écran : de quoi y mettre le feu une fois les messages effacés.
    traces: Vec<Trace>,
    brasier: Option<Brasier>,
}

impl Fil {
    pub fn new(reseau: Reseau) -> Self {
        Self {
            presents: Vec::new(),
            reseau,
            lien: Lien::Connexion,
            lien_depuis: Instant::now(),
            saisie: String::new(),
            reponse: None,
            non_lus: 0,
            pings: 0,
            frappe_dite: None,
            a_enregistrer: None,
            ecrivent: Vec::new(),
            billets: Vec::new(),
            lecteurs: Vec::new(),
            a_bruler: Vec::new(),
            foule_signalee: false,
            retrouve: None,
            traces: Vec::new(),
            brasier: None,
        }
    }

    /// Traite ce que le réseau a envoyé. Renvoie ce qui mérite de prévenir l'utilisateur, et si tout vient d'être effacé.
    pub fn ecouter(&mut self, coffre: &mut Coffre) -> (Vec<Nouvelle>, bool) {
        let evenements: Vec<_> = self.reseau.evenements.try_iter().collect();
        let (mut nouvelles, mut vide) = (Vec::new(), false);
        for evenement in evenements {
            match evenement {
                Evenement::Lien(lien) => {
                    if matches!(lien, Lien::Coupe { .. }) {
                        self.interrompre(None);
                    }
                    self.lien = lien;
                    self.lien_depuis = Instant::now();
                }
                Evenement::Arrivee { id, cle, pseudo } => self.accueillir(coffre, id, cle, pseudo),
                Evenement::Depart { id } => {
                    if let Some(parti) = self.retirer(id) {
                        self.noter(format!("{} left the group", parti.pseudo));
                    }
                }
                Evenement::Rompu { id } => {
                    if let Some(parti) = self.retirer(id) {
                        self.alerter(format!("{} is cut off from you: an unreadable frame came in under their name. They need to reconnect", parti.pseudo));
                    }
                }
                Evenement::TropBavard { id } => {
                    if let Some(present) = self.presents.iter().find(|p| p.id == id) {
                        self.alerter(format!("{} is sending too fast, some of their messages are being ignored", present.pseudo));
                    }
                }
                Evenement::Message { de, id, texte, reponse, chiffre } => {
                    let Some(auteur) = self.auteur(de) else { continue };
                    let mut billet = Billet { numero: id, chiffre, reponse, ..Billet::new(auteur, texte.chars().take(TEXTE_MAX).collect()) };
                    self.chercher_mentions(&mut billet, &coffre.contenu);
                    // Répondre à quelqu'un, c'est s'adresser à lui.
                    billet.me_vise |= reponse.is_some_and(|r| r.auteur == coffre.contenu.cle_publique && self.trouver(r, &coffre.contenu).is_some());
                    self.ecrivent.retain(|(id, _)| *id != de);
                    nouvelles.extend(nouvelle(&billet, if billet.me_vise { Quoi::Ping } else { Quoi::Message }));
                    self.ajouter(billet);
                }
                Evenement::Parti { id, chiffre, destinataires } => {
                    let restes = self.presents.iter().filter(|p| destinataires.contains(&p.id)).map(|p| p.cle).collect();
                    if let Some(billet) = self.billet(&Auteur::Moi, id).filter(|b| b.destinataires.is_none()) {
                        if !billet.supprime {
                            billet.chiffre = chiffre;
                        }
                        (billet.destinataires, billet.restes) = (Some(destinataires), restes);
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
                        Some(billet) if billet.supprime => {}
                        Some(billet) => billet.transfert = transfert,
                        None if de.is_some() => self.ajouter(Billet { numero: id, est_image: true, transfert, ..Billet::new(auteur, "Image".into()) }),
                        None => {}
                    }
                }
                Evenement::Image { de, id, pixels, chiffre } => {
                    let Some(auteur) = self.auteur(de) else { continue };
                    self.ecrivent.retain(|(id, _)| *id != de);
                    self.recevoir_image(auteur.clone(), id, pixels, chiffre);
                    nouvelles.extend(self.billet_image(&auteur, id).and_then(|billet| nouvelle(billet, Quoi::Image)));
                }
                Evenement::Efface { par } => {
                    let qui = self.presents.iter().find(|p| p.id == par).map_or_else(|| "Someone".to_owned(), |p| p.pseudo.clone());
                    self.vider();
                    vide = true;
                    self.noter(format!("{qui} burned the conversation"));
                }
                Evenement::EffaceChez { cle } => {
                    self.a_bruler.retain(|(sienne, _)| *sienne != cle);
                    self.ecrire_brulage();
                }
                Evenement::Supprime { par, ids } => {
                    let (Some(auteur), ids) = (self.auteur(par), ids.into_iter().collect::<HashSet<_>>()) else { continue };
                    for billet in self.billets.iter_mut().filter(|b| ids.contains(&b.numero) && !b.supprime && b.auteur.meme_personne(&auteur)) {
                        billet.supprimer();
                        vide = true;
                    }
                }
                Evenement::Ecrit { par } => {
                    self.ecrivent.retain(|(id, _)| *id != par);
                    self.ecrivent.push((par, Instant::now()));
                }
                Evenement::SupprimeChez { cle, ids } => {
                    let ids: HashSet<_> = ids.into_iter().collect();
                    for billet in self.billets.iter_mut().filter(|b| b.supprime && b.auteur == Auteur::Moi && ids.contains(&b.numero)) {
                        billet.restes.retain(|sienne| *sienne != cle);
                    }
                }
            }
        }
        (nouvelles, vide)
    }

    /// Dit aux autres que l'utilisateur écrit, de temps en temps seulement.
    pub fn dire_frappe(&mut self) {
        if self.presents.is_empty() || self.saisie.trim().is_empty() || self.frappe_dite.is_some_and(|quand| quand.elapsed() < FRAPPE) {
            return;
        }
        self.frappe_dite = Some(Instant::now());
        self.reseau.ordonner(Ordre::Ecrit);
    }

    /// « Zina is typing », tant que quelqu'un écrit.
    pub fn frappes(&mut self, ctx: &egui::Context) -> Option<String> {
        self.ecrivent.retain(|(_, quand)| quand.elapsed() < FRAPPE_MAX);
        let (_, premier) = self.ecrivent.first()?;
        ctx.request_repaint_after(FRAPPE_MAX.saturating_sub(premier.elapsed()));
        let noms: Vec<&str> = self.presents.iter().filter(|p| self.ecrivent.iter().any(|(id, _)| *id == p.id)).map(|p| p.pseudo.as_str()).collect();
        match noms[..] {
            [] => None,
            [seul] => Some(format!("{seul} is typing")),
            [un, autre] => Some(format!("{un} and {autre} are typing")),
            _ => Some(format!("{} people are typing", noms.len())),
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

    /// Vrai si ce message reçu est encore lisible ici.
    pub fn contient(&self, cle: &[u8; 32], numero: u64) -> bool {
        self.billets.iter().rev().any(|b| b.numero == numero && !b.supprime && matches!(&b.auteur, Auteur::Membre { cle: sienne, .. } if sienne == cle))
    }

    /// Le message désigné par une réponse, s'il est encore ici.
    pub fn trouver(&self, reference: Reference, contenu: &Contenu) -> Option<&Billet> {
        self.billets.iter().rev().find(|b| designe(b, reference, contenu))
    }

    fn chercher_mentions(&self, billet: &mut Billet, contenu: &Contenu) {
        if !billet.texte.contains('@') {
            return;
        }
        let noms: Vec<&str> = [contenu.pseudo.as_str()].into_iter().chain(self.presents.iter().map(|p| p.pseudo.as_str())).collect();
        let trouvees = mentions::trouver(&billet.texte, &noms);
        billet.me_vise = billet.auteur != Auteur::Moi && trouvees.iter().any(|m| matches!(m.rang, None | Some(0)));
        billet.mentions = trouvees.into_iter().map(|m| m.place).collect();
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
                    billet.texte = Zeroizing::new("Image interrupted".into());
                    billet.transfert = None;
                }
                Auteur::Moi if de.is_none() => billet.transfert = None,
                _ => {}
            }
        }
    }

    fn recevoir_image(&mut self, auteur: Auteur, numero: u64, pixels: Option<Arc<ColorImage>>, chiffre: Vec<u8>) {
        let vue = pixels.map(Vue::new);
        let texte = if vue.is_some() { "Image" } else { "Unreadable image, rejected" };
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
            billet.texte = Zeroizing::new(format!("Image dropped, only the last {IMAGES_MAX} stay open"));
        }
    }

    /// Efface les messages. Les alertes restent : sinon, un imposteur effacerait la sienne en brûlant tout. La liste de ceux
    /// qui n'ont pas confirmé ton brûlage reste aussi.
    fn vider(&mut self) {
        let en_attente = !self.a_bruler.is_empty();
        self.billets.retain(|b| b.est_alerte() || en_attente && b.numero == NUMERO_BRULAGE && b.auteur == Auteur::Systeme { alerte: false });
        self.lecteurs = self.presents.iter().map(|p| (p.cle, p.pseudo.clone())).collect();
        (self.reponse, self.retrouve, self.non_lus, self.pings) = (None, None, 0, 0);
        if !self.traces.is_empty() {
            self.brasier = Some(Brasier::new(std::mem::take(&mut self.traces)));
        }
    }

    pub fn bruler(&mut self) {
        let mut chez = std::mem::take(&mut self.lecteurs);
        for (cle, pseudo) in std::mem::take(&mut self.a_bruler) {
            if !chez.iter().any(|(sienne, _)| *sienne == cle) {
                chez.push((cle, pseudo));
            }
        }
        self.reseau.ordonner(Ordre::Effacer { chez: chez.iter().map(|(cle, _)| *cle).collect() });
        self.billets.clear();
        self.vider();
        if chez.is_empty() {
            return self.noter("You burned the conversation".into());
        }
        self.ajouter(Billet { numero: NUMERO_BRULAGE, ..Billet::new(Auteur::Systeme { alerte: false }, String::new()) });
        self.a_bruler = chez;
        self.ecrire_brulage();
    }

    /// Dire « c'est brûlé » ne suffit pas : un membre coupé du relais garde tout à l'écran jusqu'à son retour.
    fn ecrire_brulage(&mut self) {
        let texte = if self.a_bruler.is_empty() {
            "You burned the conversation, for everyone".to_owned()
        } else {
            let noms: Vec<_> = self.a_bruler.iter().map(|(_, pseudo)| pseudo.as_str()).collect();
            format!("You burned the conversation. Not confirmed yet by {}", noms.join(", "))
        };
        if let Some(billet) = self.billet(&Auteur::Systeme { alerte: false }, NUMERO_BRULAGE) {
            billet.texte = Zeroizing::new(texte);
        }
    }

    fn accueillir(&mut self, coffre: &mut Coffre, id: IdMembre, cle: [u8; 32], pseudo: String) {
        let connu = self.presents.iter().position(|p| p.id == id && p.cle == cle);
        if connu.is_some_and(|place| self.presents[place].pseudo == pseudo) {
            return;
        }
        let usurpe = self.suspect(&coffre.contenu, &cle, &pseudo);
        self.lecteurs.retain(|(sienne, _)| *sienne != cle);
        let complet = self.lecteurs.len() >= LECTEURS_MAX;
        if cle != coffre.contenu.cle_publique && (!complet || coffre.contenu.verifie(&cle)) {
            self.lecteurs.push((cle, pseudo.clone()));
        }
        if (complet || coffre.contenu.carnet_plein(&cle)) && !std::mem::replace(&mut self.foule_signalee, true) {
            self.alerter("Too many strangers came through this group for aparte to remember them all. Check the addresses, or create another group".into());
        }
        if let Some(place) = connu {
            let present = &mut self.presents[place];
            let ancien = std::mem::replace(&mut present.pseudo, pseudo.clone());
            present.usurpe = usurpe;
            if usurpe {
                return self.alerter(format!("{ancien} is now using the name {pseudo}, which you know with a different address. Check it before you talk to them"));
            }
            self.noter(format!("{ancien} is now called {pseudo}"));
            return self.retenir(coffre, cle, &pseudo);
        }
        if cle == coffre.contenu.cle_publique {
            self.alerter("Your own address just joined the group: a copy of your drive is out there, or the relay is sending your messages back to you".into());
        }
        // Après une coupure, l'ancienne connexion traîne un instant : la nouvelle la remplace.
        self.presents.retain(|p| p.id != id && p.cle != cle);
        if usurpe {
            self.alerter(format!("{pseudo} joined with a name you know, but a different address. Check it before you talk to them"));
        } else {
            let adresse = Some(Adresse::de_cle(&cle));
            let invitations: Vec<&mut Groupe> = coffre.contenu.groupes.iter_mut().filter(|g| g.inviteur == adresse).collect();
            if invitations.is_empty() {
                self.retenir(coffre, cle, &pseudo);
            } else {
                invitations.into_iter().for_each(|groupe| groupe.inviteur = None);
                coffre.contenu.retenir(cle, &pseudo, Some(true));
                self.enregistrer(coffre);
            }
            let preuve = if coffre.contenu.verifie(&cle) { ", address verified" } else { "" };
            self.noter(format!("{pseudo} joined the group{preuve}"));
        }
        self.presents.push(Present { id, cle, pseudo, usurpe });
    }

    fn suspect(&self, contenu: &Contenu, cle: &[u8; 32], pseudo: &str) -> bool {
        let deja_vu = contenu.connus.iter().any(|c| c.cle == *cle && meme_nom(&c.pseudo, pseudo));
        // Un présent peut manquer au carnet quand celui-ci est plein.
        contenu.usurpe(cle, pseudo) || *cle != contenu.cle_publique && !deja_vu && self.presents.iter().any(|p| !p.usurpe && p.cle != *cle && meme_nom(&p.pseudo, pseudo))
    }

    /// Vérifier quelqu'un peut aussi démasquer un autre présent qui porte le même nom.
    pub fn rejuger(&mut self, contenu: &Contenu, cle: [u8; 32]) {
        for present in &mut self.presents {
            present.usurpe = contenu.usurpe(&present.cle, &present.pseudo);
        }
        for billet in &mut self.billets {
            if let Auteur::Membre { cle: sienne, pseudo, usurpe } = &mut billet.auteur && *sienne == cle {
                *usurpe = contenu.usurpe(&cle, pseudo);
            }
        }
    }

    fn retenir(&mut self, coffre: &mut Coffre, cle: [u8; 32], pseudo: &str) {
        if coffre.contenu.retenir(cle, pseudo, None) {
            self.a_enregistrer.get_or_insert_with(Instant::now);
        }
    }

    pub fn enregistrer(&mut self, coffre: &Coffre) {
        self.a_enregistrer = None;
        if let Err(erreur) = coffre.enregistrer() {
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

    pub fn alerter(&mut self, texte: String) {
        self.ajouter(Billet::new(Auteur::Systeme { alerte: true }, texte));
    }

    fn numeroter(&mut self) -> Option<u64> {
        let octets = hasard::<8>().ok();
        if octets.is_none() {
            self.alerter("Your system's random generator isn't responding".into());
        }
        octets.map(u64::from_le_bytes)
    }

    pub fn envoyer(&mut self, contenu: &Contenu) {
        let Some(numero) = self.numeroter() else { return };
        let message = self.saisie.trim().to_owned();
        self.saisie.zeroize();
        self.frappe_dite = None;
        let reponse = self.reponse.take();
        self.reseau.ordonner(Ordre::Envoyer { id: numero, texte: message.clone(), reponse });
        let mut billet = Billet { numero, reponse, ..Billet::new(Auteur::Moi, message) };
        self.chercher_mentions(&mut billet, contenu);
        self.ajouter(billet);
    }

    pub fn envoyer_image(&mut self, photo: Photo) {
        let Some(numero) = self.numeroter() else { return };
        self.reseau.ordonner(Ordre::Image { id: numero, jpeg: photo.jpeg });
        let image = Some(Vue::new(photo.pixels));
        self.ajouter(Billet { numero, est_image: true, image, transfert: Some(0.0), ..Billet::new(Auteur::Moi, "Image".into()) });
        self.limiter_images();
    }

    pub fn montrer(&mut self, ui: &mut Ui, coffre: &Coffre, rang: usize, attentif: bool) -> Option<Panneau> {
        self.bruler_a_l_ecran(ui);
        let contenu = &coffre.contenu;
        let duree = if ui.style().animation_time > 0.0 { 0.35 } else { 0.0 };
        let lisible = ui.ctx().animate_bool_with_time(egui::Id::unique("lisible"), attentif, duree);
        if self.billets.iter().all(|b| matches!(b.auteur, Auteur::Systeme { alerte: false })) && self.presents.is_empty() {
            return accueil(ui, coffre, rang);
        }

        let (retrouve, vers_lui) = self.retrouve.map_or((None, false), |(reference, _, defiler)| (Some(reference), defiler));
        let eclat = self.retrouve.map_or(0.0, |(_, debut, _)| 1.0 - debut.elapsed().as_secs_f32() / DUREE_ECLAT);
        if eclat > 0.0 {
            ui.ctx().request_repaint();
        } else {
            self.retrouve = None;
        }
        let (mut clic, mut traces) = (None, Vec::new());
        // Chaque groupe garde sa place dans son fil.
        ScrollArea::vertical().id_salt(("fil", contenu.groupes[rang].secret[0], rang)).auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            Frame::NONE.inner_margin(Margin { left: 0, right: BORD as i8, top: 14, bottom: 14 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut place = 0;
                while place < self.billets.len() {
                    let billet = &self.billets[place];
                    // Dix messages supprimés d'affilée ne méritent pas dix lignes.
                    let serie = if billet.supprime { self.billets[place..].iter().take_while(|b| b.supprime && b.auteur.meme_personne(&billet.auteur)).count() } else { 1 };
                    let restes: HashSet<_> = self.billets[place..place + serie].iter().filter(|b| b.supprime).flat_map(|b| &b.restes).collect();
                    let suite = place > 0 && {
                        let precedent = &self.billets[place - 1];
                        precedent.auteur == billet.auteur && billet.arrive.duration_since(precedent.arrive) < SUITE
                    };
                    let (cle, verifie) = match &billet.auteur {
                        Auteur::Membre { cle, usurpe, .. } => (cle, !usurpe && contenu.verifie(cle)),
                        _ => (&contenu.cle_publique, false),
                    };
                    let vise = retrouve.is_some_and(|r| designe(billet, r, contenu));
                    let citation = billet.reponse.map(|reference| match self.trouver(reference, contenu) {
                        Some(cite) => Citation { nom: cite.auteur.nom(), texte: cite.resume() },
                        None => Citation { nom: self.nommer(&reference.auteur, contenu), texte: "a message you don't have" },
                    });
                    let haut = ui.cursor().top();
                    let contexte = Contexte { cle, verifie, suite, lisible, citation, supprimes: (serie, restes.len()), eclat: if vise { eclat } else { 0.0 } };
                    let fait = billet.peindre(ui, contexte);
                    if !matches!(fait, Clic::Aucun) {
                        clic = Some((place, fait));
                    }
                    let bas = ui.cursor().top();
                    if ui.clip_rect().y_range().intersects(egui::Rangef::new(haut, bas)) {
                        tracer(ui, billet, haut..bas, &mut traces);
                    }
                    if vise && vers_lui {
                        ui.scroll_to_rect(Rect::from_x_y_ranges(ui.max_rect().x_range(), haut..=bas), Some(Align::Center));
                    }
                    place += serie;
                }
            });
        });
        self.traces = traces;
        if let Some((_, _, defiler)) = &mut self.retrouve {
            *defiler = false;
        }
        let (place, fait) = clic?;
        self.obeir(ui, contenu, place, fait)
    }

    /// La conversation brûlée part en fumée sous ce qui reste, qui n'apparaît qu'une fois le feu passé.
    fn bruler_a_l_ecran(&mut self, ui: &mut Ui) {
        let Some(mut brasier) = self.brasier.take().filter(|_| ui.style().animation_time > 0.0) else { return };
        // Les flammes partent du trait de la saisie.
        let zone = ui.max_rect().with_max_y(ui.max_rect().bottom() + HAUTEUR_FRAPPE);
        if let Some(visible) = brasier.peindre(ui, zone) {
            ui.multiply_opacity(visible);
            self.brasier = Some(brasier);
        }
    }

    fn obeir(&mut self, ui: &Ui, contenu: &Contenu, place: usize, clic: Clic) -> Option<Panneau> {
        let billet = &self.billets[place];
        match clic {
            Clic::Aucun => None,
            Clic::Image(vue) => Some(Panneau::Agrandie(vue)),
            Clic::Auteur => Some(match &billet.auteur {
                Auteur::Membre { cle, pseudo, usurpe } => Panneau::membre(*cle, pseudo, *usurpe),
                _ => Panneau::membre(contenu.cle_publique, &contenu.pseudo, false),
            }),
            Clic::Citation => {
                self.retrouve = billet.reponse.map(|reference| (reference, Instant::now(), true));
                None
            }
            Clic::Repondre => {
                let auteur = if let Auteur::Membre { cle, .. } = &billet.auteur { *cle } else { contenu.cle_publique };
                self.reponse = Some(Reference { auteur, id: billet.numero });
                // Sans focus, la saisie le reprend d'elle-même.
                ui.memory_mut(|m| m.stop_text_input());
                if let Some(focus) = ui.memory(|m| m.focused()) {
                    ui.memory_mut(|m| m.surrender_focus(focus));
                }
                None
            }
            Clic::Supprimer => {
                let (numero, moi) = (billet.numero, billet.auteur == Auteur::Moi);
                self.billets[place].supprimer();
                if moi {
                    self.reseau.ordonner(Ordre::Supprimer { id: numero });
                }
                liberer_images(ui.ctx());
                None
            }
        }
    }

    fn nommer<'a>(&'a self, cle: &[u8; 32], contenu: &'a Contenu) -> &'a str {
        if *cle == contenu.cle_publique {
            return "Me";
        }
        self.presents.iter().find(|p| p.cle == *cle).map_or("Someone", |p| &p.pseudo)
    }
}

impl Drop for Fil {
    fn drop(&mut self) {
        self.saisie.zeroize();
    }
}

/// Retient la place et la longueur des lignes d'un message, jamais ses mots.
fn tracer(ui: &Ui, billet: &Billet, hauteurs: std::ops::Range<f32>, traces: &mut Vec<Trace>) {
    const LIGNE: f32 = 22.0;
    const CHASSE: f32 = 8.7;
    let gauche = ui.max_rect().left() + Marge::pour(ui.max_rect().width() + BORD).texte;
    let pleine = (ui.max_rect().right() - gauche).clamp(CHASSE, 560.0);
    let lignes = ((hauteurs.end - hauteurs.start) / LIGNE) as usize;
    let lettres = billet.texte.chars().count() as f32 * CHASSE;
    for rang in 0..lignes.min(64) {
        let largeur = match rang {
            0 => lettres % pleine,
            _ if rang + 1 == lignes => billet.auteur.nom().chars().count() as f32 * CHASSE,
            _ => pleine * 0.94,
        };
        traces.push(Trace { place: pos2(gauche, hauteurs.end - LIGNE * (rang as f32 + 0.5)), largeur });
    }
}

/// Un numéro est choisi par celui qui écrit : seul, il pourrait désigner le message d'un autre.
fn designe(billet: &Billet, reference: Reference, contenu: &Contenu) -> bool {
    billet.numero == reference.id
        && match &billet.auteur {
            Auteur::Moi => reference.auteur == contenu.cle_publique,
            Auteur::Membre { cle, .. } => reference.auteur == *cle,
            Auteur::Systeme { .. } => false,
        }
}

fn nouvelle(billet: &Billet, quoi: Quoi) -> Option<Nouvelle> {
    let Auteur::Membre { cle, pseudo, usurpe } = &billet.auteur else { return None };
    let apercu = Apercu { numero: billet.numero, texte: billet.texte.clone(), chiffre: billet.chiffre.clone() };
    Some(Nouvelle { de: Expediteur { cle: *cle, pseudo: pseudo.clone(), usurpe: *usurpe }, quoi, apercu })
}

fn accueil(ui: &mut Ui, coffre: &Coffre, rang: usize) -> Option<Panneau> {
    const TEXTE: f32 = 176.0;
    let rect = ui.max_rect();
    let ecran = Rect::from_min_max(rect.min, pos2(rect.right(), (rect.bottom() - TEXTE).max(rect.top() + 90.0)));
    peindre_attente(ui, ecran, &coffre.contenu.cle_publique);
    let largeur = (rect.width() - 2.0 * BORD).min(560.0);
    let zone = Rect::from_min_size(pos2(rect.left() + BORD, ecran.bottom() + 14.0), vec2(largeur, TEXTE - 14.0));
    ui.scope_builder(UiBuilder::new().max_rect(zone), |ui| {
        titre(ui, "No one else is here", 18.0);
        paragraphe(ui, "Messages go through live and aren't stored anywhere, so you both need to be online at the same time.", GRIS);
        ui.add_space(6.0);
        Bouton::new("Invite someone", Genre::Principal).avec(icone::inviter()).montrer(ui).clicked().then(|| Panneau::inviter(coffre, rang))
    })
    .inner
}

pub fn connecter(ctx: &egui::Context, contenu: &Contenu, groupe: &Groupe) -> Reseau {
    let acces = Acces {
        relais: groupe.relais.clone(),
        secret: groupe.secret.into(),
        cle_privee: contenu.cle_privee.into(),
        pseudo: contenu.pseudo.clone(),
    };
    let ctx = ctx.clone();
    Reseau::demarrer(acces, move || ctx.request_repaint())
}
