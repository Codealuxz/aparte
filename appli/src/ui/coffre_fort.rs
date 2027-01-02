//! Le panneau du coffre-fort : déposer, regarder, ressortir, supprimer. Le chiffrement est dans `fichiers.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CursorIcon, FontId, Galley, Layout, Rect, Role, ScrollArea, Sense, StrokeKind, Ui, WidgetInfo, pos2, text::LayoutJob, vec2,
};
use zeroize::Zeroizing;

use super::explorateur::{Cherche, Explorateur};
use super::images::{Vue, agrandir};
use super::matrice::{brasser, peindre_message, peindre_octet};
use super::panneaux::Suite;
use super::theme::*;
use crate::coffre::Coffre;
use crate::fichiers::{self, Erreur, Fichier, Inventaire, Reserve, Suivi, couper_extension};
use crate::photo::{TAILLE_MAX_SOURCE, apercu, est_une_image};

/// Un petit fichier est chiffré avant que l'œil ne voie une barre : l'afficher ne ferait que secouer la fenêtre.
const DELAI_AVANCEMENT: Duration = Duration::from_millis(200);
/// Le second clic d'un double-clic ne doit pas confirmer une suppression.
const DELAI_CONFIRMATION: Duration = Duration::from_millis(500);
/// Au-delà, un transfert vers une clé lente peut dépasser les dix minutes du verrouillage automatique.
const LONG_TRANSFERT: u64 = 1024 * 1024 * 1024;
const ECHECS_MONTRES: usize = 3;
const LARGEUR_ETROITE: f32 = 420.0;

enum Etape {
    Liste,
    Choisir(Explorateur),
    Fiche { id: [u8; 16], confirmation: Option<Instant> },
    Ressortir { id: [u8; 16], vers: Explorateur },
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Lister,
    Deposer,
    Ressortir,
    Supprimer,
    Voir,
}

enum Retour {
    Liste(Result<Inventaire, Erreur>),
    Commence(String),
    Depose(Result<Fichier, Erreur>),
    Ressorti(Result<PathBuf, Erreur>),
    Supprime([u8; 16], Result<(), Erreur>),
    Image(Result<ColorImage, String>),
}

/// Ce qui tourne dans un fil à part. Une seule chose à la fois : deux copies en même temps sur une clé se ralentissent.
struct Tache {
    action: Action,
    suivi: Arc<Suivi>,
    retours: Receiver<Retour>,
    debut: Instant,
    nom: Zeroizing<String>,
    rang: usize,
    nombre: usize,
}

#[derive(Default)]
struct Bilan {
    deposes: usize,
    echecs: Vec<String>,
}

#[derive(Default)]
struct Note {
    texte: String,
    echecs: Vec<String>,
}

pub struct CoffreFort {
    reserve: Reserve,
    cle: PathBuf,
    fichiers: Vec<Fichier>,
    illisibles: usize,
    etape: Etape,
    tache: Option<Tache>,
    /// Déposés pendant qu'autre chose tournait : ils partent juste après.
    a_deposer: Vec<PathBuf>,
    bilan: Bilan,
    note: Note,
    image: Option<Vue>,
    fermeture_demandee: bool,
}

impl CoffreFort {
    pub fn new(ctx: &egui::Context, coffre: &Coffre) -> Self {
        let mut coffre_fort = Self {
            reserve: Reserve::ouvrir(coffre),
            cle: coffre.dossier().to_owned(),
            fichiers: Vec::new(),
            illisibles: 0,
            etape: Etape::Liste,
            tache: None,
            a_deposer: Vec::new(),
            bilan: Bilan::default(),
            note: Note::default(),
            image: None,
            fermeture_demandee: false,
        };
        coffre_fort.lancer(ctx, Action::Lister, 1, |reserve, _, dire| {
            reserve.nettoyer();
            dire(Retour::Liste(reserve.lister()));
        });
        coffre_fort
    }

    /// Un geste de trop ne doit pas perdre un long transfert : la première demande prévient, la seconde annule et ferme.
    pub fn fermer(&mut self) -> Suite {
        let transfert = self.tache.as_ref().is_some_and(|t| matches!(t.action, Action::Deposer | Action::Ressortir));
        if transfert && !std::mem::replace(&mut self.fermeture_demandee, true) { Suite::Rester } else { Suite::Fermer }
    }

    /// Les fichiers glissés sur la fenêtre pendant que le panneau est ouvert.
    pub fn glisser(&mut self, ui: &Ui) {
        let (survol, deposes) = ui.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect::<Vec<_>>()));
        if survol {
            let zone = ui.ctx().content_rect();
            let peintre = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("depot-coffre-fort")));
            peintre.rect_filled(zone, 0.0, NOIR.gamma_multiply(0.94));
            peintre.rect_stroke(zone.shrink(12.0), 0.0, trait_net(ui.ctx(), BLANC), StrokeKind::Inside);
            peintre.text(zone.center(), Align2::CENTER_CENTER, "Drop to encrypt", gras(18.0), BLANC);
        }
        if !deposes.is_empty() {
            self.deposer(ui.ctx(), deposes);
        }
    }

    fn deposer(&mut self, ctx: &egui::Context, chemins: Vec<PathBuf>) {
        self.etape = Etape::Liste;
        self.image = None;
        self.note = Note::default();
        if self.tache.as_ref().is_none_or(|t| t.action != Action::Deposer) {
            self.bilan = Bilan::default();
        }
        self.a_deposer.extend(chemins);
        self.enchainer(ctx);
    }

    fn enchainer(&mut self, ctx: &egui::Context) {
        if self.tache.is_some() || self.a_deposer.is_empty() {
            return;
        }
        let chemins = std::mem::take(&mut self.a_deposer);
        self.lancer(ctx, Action::Deposer, chemins.len(), move |reserve, suivi, dire| {
            suivi.prevoir(chemins.iter().filter_map(|c| std::fs::symlink_metadata(c).ok()).filter(|i| i.is_file()).map(|i| i.len()).sum());
            for chemin in &chemins {
                dire(Retour::Commence(nom_de(chemin)));
                dire(Retour::Depose(reserve.deposer(chemin, suivi)));
                if suivi.est_annule() {
                    break;
                }
            }
        });
    }

    fn lancer(&mut self, ctx: &egui::Context, action: Action, nombre: usize, travail: impl FnOnce(&Reserve, &Suivi, &dyn Fn(Retour)) + Send + 'static) {
        let (emetteur, retours) = mpsc::channel();
        let suivi = Arc::new(Suivi::default());
        let (reserve, ctx) = (self.reserve.clone(), ctx.clone());
        fichiers::lancer(&suivi, move |suivi| {
            travail(&reserve, suivi, &|retour| {
                // Le panneau a pu être fermé entre-temps : le retour est alors simplement jeté.
                let _ = emetteur.send(retour);
                ctx.request_repaint();
            });
        });
        self.fermeture_demandee = false;
        self.tache = Some(Tache { action, suivi, retours, debut: Instant::now(), nom: Zeroizing::default(), rang: 0, nombre });
    }

    fn relever(&mut self, ctx: &egui::Context) {
        while let Some(tache) = &mut self.tache {
            match tache.retours.try_recv() {
                Ok(Retour::Commence(nom)) => {
                    tache.nom = nom.into();
                    tache.rang += 1;
                }
                Ok(Retour::Depose(Ok(fichier))) => {
                    self.bilan.deposes += 1;
                    self.fichiers.insert(0, fichier);
                }
                Ok(Retour::Depose(Err(Erreur::Annule)) | Retour::Ressorti(Err(Erreur::Annule))) => {}
                Ok(Retour::Depose(Err(erreur))) => self.bilan.echecs.push(format!("{}: {erreur}", tache.nom.as_str())),
                Ok(Retour::Liste(Ok(inventaire))) => (self.fichiers, self.illisibles) = (inventaire.fichiers, inventaire.illisibles),
                Ok(Retour::Ressorti(Ok(chemin))) => {
                    let dossier = chemin.parent().map(nom_de).unwrap_or_default();
                    self.note.texte = format!("Saved as {} in {dossier}. That copy is not encrypted.", nom_de(&chemin));
                }
                Ok(Retour::Supprime(id, Ok(()))) => {
                    self.fichiers.retain(|f| f.id != id);
                    self.note.texte = "File deleted from the vault.".into();
                }
                Ok(Retour::Image(Ok(pixels))) => self.image = Some(Vue::new(pixels)),
                Ok(Retour::Image(Err(erreur))) => self.note.echecs = vec![erreur],
                Ok(Retour::Liste(Err(erreur)) | Retour::Ressorti(Err(erreur)) | Retour::Supprime(_, Err(erreur))) => self.note.echecs = vec![erreur.to_string()],
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(80));
                    return;
                }
                Err(TryRecvError::Disconnected) => self.terminer(ctx),
            }
        }
    }

    fn terminer(&mut self, ctx: &egui::Context) {
        let Some(tache) = self.tache.take() else { return };
        self.fermeture_demandee = false;
        let annule = tache.suivi.est_annule();
        if tache.action == Action::Ressortir && annule && self.note.texte.is_empty() {
            self.note.texte = "Cancelled. Nothing was saved.".into();
        }
        if tache.action == Action::Deposer && self.a_deposer.is_empty() {
            self.note = std::mem::take(&mut self.bilan).conclure(annule);
        }
        self.enchainer(ctx);
    }

    fn annuler(&mut self) {
        self.a_deposer.clear();
        if let Some(tache) = &self.tache {
            tache.suivi.annuler();
        }
    }

    pub fn montrer(&mut self, ui: &mut Ui, lisible: bool) -> Suite {
        self.relever(ui.ctx());
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        let duree = if ui.style().animation_time > 0.0 { 0.35 } else { 0.0 };
        let part = ui.ctx().animate_bool_with_time(egui::Id::unique("coffre-fort-lisible"), lisible, duree);
        if let Some(vue) = &self.image
            && matches!(agrandir(ui, vue, lisible), Suite::Fermer)
        {
            self.image = None;
        }
        self.etape = match std::mem::replace(&mut self.etape, Etape::Liste) {
            Etape::Liste => self.liste(ui, part),
            Etape::Choisir(explorateur) => self.choisir(ui, explorateur),
            Etape::Fiche { id, confirmation } => self.fiche(ui, id, confirmation, part),
            Etape::Ressortir { id, vers } => self.ressortir(ui, id, vers),
        };
        Suite::Rester
    }

    fn liste(&mut self, ui: &mut Ui, part: f32) -> Etape {
        let mut suite = Etape::Liste;
        let lecture = self.tache.as_ref().is_some_and(|t| t.action == Action::Lister);
        if lecture {
            paragraphe(ui, "Opening your vault.", GRIS);
            return suite;
        }
        if self.fichiers.is_empty() && self.tache.is_none() {
            vide(ui);
        } else {
            paragraphe(ui, "Drop files anywhere in this window, or choose them. They open with your passcode, like the rest of aparte.", GRIS);
        }
        if !self.avancement(ui, part) && Bouton::new("Choose files", Genre::Principal).actif(self.tache.is_none()).montrer(ui).clicked() {
            self.note = Note::default();
            suite = Etape::Choisir(Explorateur::new(ui, &self.cle, Cherche::Fichiers));
        }
        self.note.montrer(ui, part);
        if self.illisibles > 0 {
            let texte = match self.illisibles {
                1 => "1 file can't be read: it is damaged, or belongs to another vault. It stays on the drive.".to_owned(),
                n => format!("{n} files can't be read: they are damaged, or belong to another vault. They stay on the drive."),
            };
            avertissement(ui, &texte, GRIS);
        }
        if self.fichiers.is_empty() {
            return suite;
        }
        ui.add_space(4.0);
        let total = self.fichiers.iter().map(|f| f.taille).sum();
        let compte = if self.fichiers.len() == 1 { "1 file".to_owned() } else { format!("{} files", self.fichiers.len()) };
        ui.label(egui::RichText::new(format!("{compte}, {}", taille_lisible(total))).font(mono(12.5)).color(GRIS));

        let etroit = ui.available_width() < LARGEUR_ETROITE;
        let ligne = if etroit { 52.0 } else { 36.0 };
        let hauteur = (ui.ctx().content_rect().height() - 440.0).clamp(ligne * 3.0, 324.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical().id_salt("fichiers-du-coffre-fort").auto_shrink([false, true]).max_height(hauteur).show_rows(ui, ligne, self.fichiers.len(), |ui, visibles| {
            for fichier in &self.fichiers[visibles] {
                if peindre_ligne(ui, fichier, ligne, etroit, part) {
                    suite = Etape::Fiche { id: fichier.id, confirmation: None };
                }
            }
        });
        if matches!(suite, Etape::Fiche { .. }) {
            self.note = Note::default();
        }
        suite
    }

    fn choisir(&mut self, ui: &mut Ui, mut explorateur: Explorateur) -> Etape {
        paragraphe(ui, "Pick one or more files. aparte encrypts a copy, the originals stay where they are.", GRIS);
        // Les choix survivent à un changement de dossier : on peut en prendre dans plusieurs.
        explorateur.montrer(ui, 470.0);
        let nombre = explorateur.choisis.len();
        let libelle = match nombre {
            0 => "Encrypt".to_owned(),
            1 => "Encrypt 1 file".to_owned(),
            n => format!("Encrypt {n} files"),
        };
        let (mut valider, mut annuler) = (false, false);
        rangee(ui, |ui| {
            valider = Bouton::new(&libelle, Genre::Principal).actif(nombre > 0).montrer(ui).clicked();
            annuler = Bouton::new("Cancel", Genre::Discret).encadre().montrer(ui).clicked();
        });
        if valider {
            self.deposer(ui.ctx(), explorateur.choisis);
            return Etape::Liste;
        }
        if annuler { Etape::Liste } else { Etape::Choisir(explorateur) }
    }

    fn fiche(&mut self, ui: &mut Ui, id: [u8; 16], confirmation: Option<Instant>, part: f32) -> Etape {
        let Some(fichier) = self.fichiers.iter().find(|f| f.id == id).cloned() else { return Etape::Liste };
        let mut suite = Etape::Fiche { id, confirmation };
        let mut job = LayoutJob::simple(fichier.nom.to_string(), gras(16.0), BLANC, ui.available_width());
        job.wrap.max_rows = 3;
        let galley = ui.painter().layout_job(job);
        texte_discret(ui, galley, &fichier.nom, BLANC, part, &id);
        paragraphe(ui, &format!("{}, added {}", taille_lisible(fichier.taille), jour(fichier.date, "%-d %b %Y at %H:%M")), GRIS);
        if !fichier.entier {
            avertissement(ui, "This file is damaged or incomplete: it can't be opened anymore.", ROUGE);
        }
        let occupe = self.avancement(ui, part);
        self.note.montrer(ui, part);
        if occupe {
            return suite;
        }
        let libre = self.tache.is_none();
        if let Some(depuis) = confirmation {
            avertissement(ui, "Delete this file from the vault? There is no trash and no undo.", ROUGE);
            let pret = depuis.elapsed() >= DELAI_CONFIRMATION;
            if !pret {
                ui.ctx().request_repaint_after(DELAI_CONFIRMATION - depuis.elapsed());
            }
            let (mut supprimer, mut garder) = (false, false);
            rangee(ui, |ui| {
                garder = Bouton::new("Keep it", Genre::Principal).montrer(ui).clicked();
                supprimer = Bouton::new("Delete for good", Genre::Danger).encadre().actif(libre && pret).montrer(ui).clicked();
            });
            if supprimer {
                self.lancer(ui.ctx(), Action::Supprimer, 1, move |reserve, _, dire| dire(Retour::Supprime(id, reserve.supprimer(&id))));
            }
            return if supprimer || garder { Etape::Fiche { id, confirmation: None } } else { suite };
        }
        if fichier.entier {
            paragraphe(ui, "Saving a copy puts an unencrypted version in the folder you pick. The encrypted one stays here.", GRIS);
        }
        rangee(ui, |ui| {
            if fichier.entier && est_une_image(Path::new(fichier.nom.as_str())) && Bouton::new("View image", Genre::Principal).actif(libre).montrer(ui).clicked() {
                self.note = Note::default();
                self.lancer(ui.ctx(), Action::Voir, 1, move |reserve, suivi, dire| {
                    dire(Retour::Image(reserve.lire(&id, TAILLE_MAX_SOURCE, suivi).map_err(|e| e.to_string()).and_then(|octets| apercu(&octets))));
                });
            }
            if fichier.entier && Bouton::new("Save a copy", Genre::Discret).encadre().actif(libre).montrer(ui).clicked() {
                self.note = Note::default();
                suite = Etape::Ressortir { id, vers: Explorateur::new(ui, &self.cle, Cherche::Dossier) };
            }
            if Bouton::new("Delete", Genre::Danger).encadre().actif(libre).montrer(ui).clicked() {
                self.note = Note::default();
                suite = Etape::Fiche { id, confirmation: Some(Instant::now()) };
            }
            if Bouton::new("Back", Genre::Discret).encadre().montrer(ui).clicked() {
                self.note = Note::default();
                suite = Etape::Liste;
            }
        });
        suite
    }

    fn ressortir(&mut self, ui: &mut Ui, id: [u8; 16], mut vers: Explorateur) -> Etape {
        paragraphe(ui, "Pick a folder for the copy. It won't be encrypted: anyone who finds it can open it.", GRIS);
        vers.montrer(ui, 500.0);
        let ici = if vers.dossier == self.cle { "the USB drive".to_owned() } else { nom_de(&vers.dossier) };
        let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        ecrire_ligne(ui, rect.left_center(), Align2::LEFT_CENTER, &format!("Save in {ici}"), mono(14.0), BLANC, rect.width());
        reponse.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("Save in {ici}")));
        let (mut valider, mut annuler) = (false, false);
        rangee(ui, |ui| {
            valider = Bouton::new("Save here", Genre::Principal).actif(self.tache.is_none()).montrer(ui).clicked();
            annuler = Bouton::new("Cancel", Genre::Discret).encadre().montrer(ui).clicked();
        });
        if valider {
            let (dossier, fichier) = (vers.dossier.clone(), self.fichiers.iter().find(|f| f.id == id));
            let (nom, taille) = fichier.map(|f| (f.nom.to_string(), f.taille)).unwrap_or_default();
            self.lancer(ui.ctx(), Action::Ressortir, 1, move |reserve, suivi, dire| {
                suivi.prevoir(taille);
                dire(Retour::Commence(nom));
                dire(Retour::Ressorti(reserve.sortir(&id, &dossier, suivi)));
            });
        }
        if valider || annuler { Etape::Fiche { id, confirmation: None } } else { Etape::Ressortir { id, vers } }
    }

    /// La progression d'un transfert. Faux s'il n'y a rien à montrer.
    fn avancement(&mut self, ui: &mut Ui, part: f32) -> bool {
        let Some(tache) = &self.tache else { return false };
        let verbe = match tache.action {
            Action::Deposer => "Encrypting",
            Action::Ressortir => "Saving",
            _ => return false,
        };
        if tache.debut.elapsed() < DELAI_AVANCEMENT && !self.fermeture_demandee {
            return false;
        }
        let (fait, total) = tache.suivi.avancement();
        let avance = if total == 0 { 1.0 } else { (fait as f64 / total as f64) as f32 };
        let rang = if tache.nombre > 1 { format!(" {} of {}", tache.rang, tache.nombre) } else { String::new() };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            paragraphe(ui, &format!("{verbe}{rang}, {} of {}", taille_lisible(fait), taille_lisible(total)), BLANC);
            let galley = ligne_coupee(ui, &tache.nom, mono(13.0), GRIS, ui.available_width());
            texte_discret(ui, galley, &tache.nom, GRIS, part, &[]);
            jauge(ui, avance);
        });
        if self.fermeture_demandee {
            avertissement(ui, "Closing now cancels this transfer. Close again to confirm.", ROUGE);
        } else if total >= LONG_TRANSFERT {
            paragraphe(ui, "Keep the drive plugged in. After 10 minutes without activity aparte locks, and that cancels the transfer.", GRIS);
        }
        let annule = tache.suivi.est_annule();
        if Bouton::new(if annule { "Cancelling" } else { "Cancel transfer" }, Genre::Discret).encadre().actif(!annule).montrer(ui).clicked() {
            self.annuler();
        }
        true
    }
}

impl Drop for CoffreFort {
    fn drop(&mut self) {
        self.annuler();
    }
}

impl Bilan {
    fn conclure(self, annule: bool) -> Note {
        let texte = match (self.deposes, annule) {
            (0, true) => "Cancelled. Nothing was added.".to_owned(),
            (0, false) => String::new(),
            (1, _) => "1 file encrypted. The original is still where it was, not encrypted. Deleting it is up to you.".to_owned(),
            (n, _) => format!("{n} files encrypted. The originals are still where they were, not encrypted. Deleting them is up to you."),
        };
        let texte = if annule && self.deposes > 0 { format!("Cancelled. {texte}") } else { texte };
        let caches = self.echecs.len().saturating_sub(ECHECS_MONTRES);
        let mut echecs: Vec<_> = self.echecs.into_iter().take(ECHECS_MONTRES).collect();
        if caches > 0 {
            echecs.push(if caches == 1 { "1 more file was refused.".to_owned() } else { format!("{caches} more files were refused.") });
        }
        Note { texte, echecs }
    }
}

impl Note {
    /// Une note peut contenir des noms de fichiers : elle se brouille avec eux.
    fn montrer(&self, ui: &mut Ui, part: f32) {
        if !self.texte.is_empty() {
            let galley = composer_texte(ui, &self.texte, BLANC, ui.available_width());
            texte_discret(ui, galley, &self.texte, BLANC, part, &[]);
        }
        for echec in &self.echecs {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(18.0, 22.0), Sense::hover());
                peindre_icone(ui, icone::alerte(), rect.center(), 18.0, ROUGE);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    let galley = composer_texte(ui, echec, ROUGE, ui.available_width());
                    texte_discret(ui, galley, echec, ROUGE, part, &[]);
                });
            });
        }
    }
}

fn nom_de(chemin: &Path) -> String {
    use unicode_normalization::UnicodeNormalization;
    chemin.file_name().unwrap_or(chemin.as_os_str()).to_string_lossy().nfc().collect()
}

fn rangee(ui: &mut Ui, contenu: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        contenu(ui);
    });
}

fn vide(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
    peindre_icone(ui, icone::coffre_fort(), rect.left_center() + vec2(20.0, 0.0), 40.0, BLANC);
    titre(ui, "Your vault is empty", 18.0);
    paragraphe(ui, "Drop files anywhere in this window, or choose them. aparte encrypts a copy on the USB drive, and it opens with your passcode.", GRIS);
}

/// Un texte qui redevient des octets quand la fenêtre passe à l'arrière-plan.
fn texte_discret(ui: &mut Ui, galley: Arc<Galley>, texte: &str, couleur: Color32, part: f32, graine: &[u8]) {
    let (rect, reponse) = ui.allocate_exact_size(galley.size(), Sense::hover());
    peindre_message(ui.painter(), rect.min, &galley, &octets(graine), part, couleur, GRIS);
    reponse.widget_info(|| WidgetInfo::labeled(Role::Label, true, texte));
}

fn octets(graine: &[u8]) -> [u8; 64] {
    let depart = graine.iter().fold(17u64, |somme, octet| somme.wrapping_mul(31).wrapping_add(u64::from(*octet)));
    std::array::from_fn(|i| brasser(depart.wrapping_add(i as u64 * 7919)))
}

/// Coupe au milieu quand il le faut : l'extension dit souvent plus que la fin du nom.
fn ligne_coupee(ui: &Ui, nom: &str, police: FontId, couleur: Color32, largeur: f32) -> Arc<Galley> {
    let composer = |texte: String| {
        let mut job = LayoutJob::simple_singleline(texte, police.clone(), couleur);
        job.wrap = egui::text::TextWrapping::truncate_at_width(largeur);
        ui.painter().layout_job(job)
    };
    let entiere = composer(nom.to_owned());
    if !entiere.elided {
        return entiere;
    }
    let (tige, extension) = couper_extension(nom);
    let chasse = ui.fonts_mut(|f| f.glyph_width(&police, '0'));
    let place = ((largeur / chasse) as usize).saturating_sub(extension.chars().count() + 1);
    let debut: String = tige.chars().take(place).collect();
    composer(format!("{}…{extension}", debut.trim_end()))
}

fn peindre_ligne(ui: &mut Ui, fichier: &Fichier, hauteur: f32, etroit: bool, part: f32) -> bool {
    const DATE: f32 = 92.0;
    const TAILLE: f32 = 84.0;
    const RETRAIT: f32 = 36.0;
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), hauteur), Sense::click());
    let (taille, date) = (taille_lisible(fichier.taille), jour(fichier.date, "%-d %b %Y"));
    let etat = if fichier.entier { taille } else { "damaged".to_owned() };
    if ui.is_rect_visible(rect) {
        let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
        ui.painter().rect_filled(rect, 0.0, NOIR.lerp_to_gamma(ETEINT, survol));
        let (couleur, discrete) = if fichier.entier { (BLANC, GRIS) } else { (ROUGE, ROUGE) };
        let source = if est_une_image(Path::new(fichier.nom.as_str())) { icone::image() } else { icone::fichier() };
        let droite = rect.right() - 10.0;
        let (haut, place) = if etroit { (rect.top() + 17.0, droite - rect.left() - RETRAIT) } else { (rect.center().y, droite - rect.left() - RETRAIT - DATE - TAILLE - 12.0) };
        peindre_icone(ui, source, pos2(rect.left() + 16.0, haut), 18.0, couleur);
        let galley = ligne_coupee(ui, &fichier.nom, mono(14.0), couleur, place);
        let origine = pos2(rect.left() + RETRAIT, haut - galley.size().y / 2.0);
        let peintre = ui.painter().with_clip_rect(Rect::from_min_max(rect.min, pos2(origine.x + place, rect.bottom())).intersect(ui.clip_rect()));
        peindre_message(&peintre, origine, &galley, &octets(&fichier.id), part, couleur, GRIS);
        if etroit {
            ui.painter().text(pos2(origine.x, rect.bottom() - 15.0), Align2::LEFT_CENTER, format!("{etat}, {date}"), mono(12.5), discrete);
        } else {
            ui.painter().text(pos2(droite - DATE, haut), Align2::RIGHT_CENTER, &etat, mono(12.5), discrete);
            ui.painter().text(pos2(droite, haut), Align2::RIGHT_CENTER, &date, mono(12.5), GRIS);
        }
    }
    reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{}, {etat}, {date}", fichier.nom.as_str())));
    reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Les octets s'allument à mesure que le fichier passe, comme pour une image reçue.
fn jauge(ui: &mut Ui, avance: f32) {
    const PAS: f32 = 8.0;
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let part = ui.ctx().animate_value_with_time(egui::Id::unique("coffre-fort-jauge"), avance, ui.style().animation_time);
    let cases = (rect.width() / PAS) as usize;
    for i in 0..cases {
        let centre = pos2(rect.left() + (i as f32 + 0.5) * PAS, rect.center().y);
        // Au moins un point par case : une case vide passerait pour un trou dans la barre.
        let allumee = (i as f32) < part * cases as f32;
        peindre_octet(ui.painter(), centre, 15.0, brasser(i as u64 * 7919 + 13) | 0b0001_1000, if allumee { BLANC } else { TRAIT });
    }
    reponse.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, format!("{:.0}% done", avance * 100.0)));
}

fn jour(date: i64, format: &str) -> String {
    chrono::DateTime::from_timestamp(date, 0).map_or_else(|| "unknown date".into(), |d| d.with_timezone(&chrono::Local).format(format).to_string())
}

fn taille_lisible(octets: u64) -> String {
    const UNITES: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if octets < 1024 {
        return if octets == 1 { "1 byte".into() } else { format!("{octets} bytes") };
    }
    let (mut valeur, mut rang) = (octets as f64 / 1024.0, 0);
    // 1023,96 Ko s'écrirait « 1024 KB » : autant passer à l'unité suivante.
    while valeur >= 1023.5 && rang + 1 < UNITES.len() {
        valeur /= 1024.0;
        rang += 1;
    }
    if valeur < 9.95 { format!("{valeur:.1} {}", UNITES[rang]) } else { format!("{valeur:.0} {}", UNITES[rang]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailles_et_bilans() {
        const MO: u64 = 1024 * 1024;
        for (octets, attendu) in [
            (0, "0 bytes"),
            (1, "1 byte"),
            (1023, "1023 bytes"),
            (1024, "1.0 KB"),
            (10 * 1024, "10 KB"),
            (MO - 1, "1.0 MB"),
            (340 * MO, "340 MB"),
            (4800 * MO, "4.7 GB"),
            (u64::MAX, "16777216 TB"),
        ] {
            assert_eq!(taille_lisible(octets), attendu);
        }
        let bilan = |deposes, echecs: usize| Bilan { deposes, echecs: (0..echecs).map(|i| format!("{i}: no")).collect() };
        assert_eq!(bilan(0, 0).conclure(true).texte, "Cancelled. Nothing was added.");
        assert!(bilan(2, 0).conclure(true).texte.starts_with("Cancelled. 2 files encrypted."));
        let note = bilan(0, 9).conclure(false);
        assert!(note.texte.is_empty());
        assert_eq!(note.echecs, ["0: no", "1: no", "2: no", "6 more files were refused."]);
    }
}
