//! L'onglet « Vault » : déposer, regarder, ressortir, supprimer. Le chiffrement est dans `fichiers.rs`, les aperçus dans `vitrine.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CursorIcon, FontId, Frame, Galley, Key, Layout, Margin, Panel, Rect, Role, ScrollArea, Sense, StrokeKind, Ui, UiBuilder,
    WidgetInfo, pos2, text::LayoutJob, vec2,
};
use zeroize::Zeroizing;

use super::billet::BORD;
use super::cadre::{self, LARGEUR_ETROITE, Onglet, arrivee, ligne_menu, sans_trait};
use super::explorateur::{Cherche, Explorateur};
use super::images::{Vue, agrandir};
use super::matrice::{brasser, peindre_message, peindre_octet};
use super::panneaux::Suite;
use super::theme::*;
use super::vitrine::{Lampe, Pose, RAYON, Vitrine, etiqueter, peindre_case, peindre_grand, peindre_transfert};
use crate::coffre::Coffre;
use crate::disque;
use crate::fichiers::{self, Erreur, Fichier, Inventaire, Reserve, Suivi, couper_extension};
use crate::photo::{TAILLE_MAX_SOURCE, apercu, est_une_image};
use crate::vignette::Genre as Sorte;

/// Un petit fichier est chiffré avant que l'œil ne voie une barre : l'afficher ne ferait que secouer la fenêtre.
const DELAI_AVANCEMENT: Duration = Duration::from_millis(200);
/// Le second clic d'un double-clic ne doit pas confirmer une suppression.
const DELAI_CONFIRMATION: Duration = Duration::from_millis(500);
/// Au-delà, un transfert vers une clé lente peut dépasser les dix minutes du verrouillage automatique.
const LONG_TRANSFERT: u64 = 1024 * 1024 * 1024;
const ECHECS_MONTRES: usize = 3;
const ECART: egui::Vec2 = vec2(14.0, 20.0);
const CASE_MIN: f32 = 150.0;
const LEGENDE: f32 = 48.0;

/// Les filtres de la colonne. Le premier montre tout.
const FILTRES: [(Option<Sorte>, &str, &str); 8] = [
    (None, "All files", "files"),
    (Some(Sorte::Image), "Images", "images"),
    (Some(Sorte::Video), "Videos", "videos"),
    (Some(Sorte::Pdf), "PDFs", "PDFs"),
    (Some(Sorte::Son), "Audio", "audio"),
    (Some(Sorte::Texte), "Text", "text"),
    (Some(Sorte::Archive), "Archives", "archives"),
    (Some(Sorte::Autre), "Other", "other files"),
];

fn icone_de(sorte: Option<Sorte>) -> egui::ImageSource<'static> {
    match sorte {
        None => icone::coffre_fort(),
        Some(Sorte::Image) => icone::image(),
        Some(Sorte::Video) => icone::film(),
        Some(Sorte::Pdf) => icone::pdf(),
        Some(Sorte::Son) => icone::musique(),
        Some(Sorte::Texte) => icone::texte(),
        Some(Sorte::Archive) => icone::colis(),
        Some(Sorte::Autre) => icone::fichier(),
    }
}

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
    /// Passer à la clé d'aujourd'hui les fichiers d'avant la 1.4.
    Convertir,
    Ressortir,
    Supprimer,
    Voir,
}

impl Action {
    fn est_un_transfert(self) -> bool {
        matches!(self, Self::Deposer | Self::Convertir | Self::Ressortir)
    }
}

enum Retour {
    Liste(Result<Inventaire, Erreur>),
    Commence(String),
    Depose(Result<Fichier, Erreur>),
    Converti { faits: usize, echecs: Vec<String> },
    Ressorti(Result<PathBuf, Erreur>),
    Supprime([u8; 16], Result<(), Erreur>),
    Image(Result<ColorImage, String>),
    /// La place libre sur la clé.
    Place(Option<u64>),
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
    /// Affichée au moins une fois : elle peut disparaître avec la page.
    vue: bool,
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
    a_convertir: Vec<Fichier>,
    /// Tout est chiffré avec la clé d'aujourd'hui.
    a_jour: bool,
    bilan: Bilan,
    note: Note,
    image: Option<Vue>,
    filtre: usize,
    libre: Option<u64>,
    vitrine: Vitrine,
    souris: egui::Pos2,
}

impl CoffreFort {
    pub fn new(ctx: &egui::Context, coffre: &Coffre) -> Self {
        let reserve = Reserve::ouvrir(coffre);
        let mut coffre_fort = Self {
            vitrine: Vitrine::new(ctx, reserve.clone()),
            reserve,
            cle: coffre.dossier().to_owned(),
            fichiers: Vec::new(),
            illisibles: 0,
            etape: Etape::Liste,
            tache: None,
            a_deposer: Vec::new(),
            a_convertir: Vec::new(),
            a_jour: false,
            bilan: Bilan::default(),
            note: Note::default(),
            image: None,
            filtre: 0,
            libre: None,
            souris: egui::Pos2::ZERO,
        };
        coffre_fort.lancer(ctx, Action::Lister, 1, |reserve, _, dire| {
            reserve.nettoyer();
            dire(Retour::Liste(reserve.lister()));
        });
        coffre_fort
    }

    /// La part déjà faite du transfert en cours, pour la dire aussi depuis les autres onglets.
    pub fn transfert(&self) -> Option<f32> {
        let tache = self.tache.as_ref().filter(|t| t.action.est_un_transfert())?;
        Some(tache.avance())
    }

    pub fn est_a_jour(&self) -> bool {
        self.a_jour
    }

    /// La page n'est plus à l'écran. Renvoie vrai s'il faut la garder : un transfert continue, ou son résultat n'a pas été lu.
    pub fn quitter(&mut self) -> bool {
        self.vitrine.vider();
        self.image = None;
        self.transfert().is_some() || !self.a_deposer.is_empty() || !self.note.vue && !self.note.est_vide()
    }

    /// Tourne aussi derrière un autre onglet et fenêtre cachée, pour que les dépôts s'enchaînent.
    pub fn veiller(&mut self, ctx: &egui::Context) {
        self.relever(ctx);
    }

    /// Les fichiers glissés sur la fenêtre pendant que la page est ouverte.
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
        if self.tache.is_some() {
            return;
        }
        if self.a_deposer.is_empty() {
            return self.convertir(ctx);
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

    fn convertir(&mut self, ctx: &egui::Context) {
        let anciens = std::mem::take(&mut self.a_convertir);
        if anciens.is_empty() {
            return;
        }
        self.lancer(ctx, Action::Convertir, anciens.len(), move |reserve, suivi, dire| {
            suivi.prevoir(anciens.iter().map(|fichier| fichier.taille).sum());
            let (mut faits, mut echecs) = (0, Vec::new());
            for fichier in &anciens {
                dire(Retour::Commence(fichier.nom.to_string()));
                match reserve.convertir_vignette(&fichier.id).and_then(|()| reserve.convertir(&fichier.id, suivi)) {
                    Ok(()) => faits += 1,
                    Err(Erreur::Annule) => return,
                    // La liste montre déjà les fichiers abîmés, et il n'y a plus rien à sauver d'un fichier parti.
                    Err(Erreur::Abime | Erreur::Introuvable) => {}
                    Err(erreur) => echecs.push(format!("{}: {erreur}", fichier.nom.as_str())),
                }
            }
            dire(Retour::Converti { faits, echecs });
        });
    }

    fn lancer(&mut self, ctx: &egui::Context, action: Action, nombre: usize, travail: impl FnOnce(&Reserve, &Suivi, &dyn Fn(Retour)) + Send + 'static) {
        let (emetteur, retours) = mpsc::channel();
        let suivi = Arc::new(Suivi::default());
        let (reserve, cle, ctx) = (self.reserve.clone(), self.cle.clone(), ctx.clone());
        fichiers::lancer(&suivi, move |suivi| {
            let dire = |retour| {
                // La page a pu être quittée entre-temps : le retour est alors simplement jeté.
                let _ = emetteur.send(retour);
                ctx.request_repaint();
            };
            travail(&reserve, suivi, &dire);
            dire(Retour::Place(disque::libre(&cle)));
        });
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
                Ok(Retour::Liste(Ok(inventaire))) => {
                    self.a_jour = inventaire.anciens.is_empty();
                    self.a_convertir = inventaire.anciens;
                    (self.fichiers, self.illisibles) = (inventaire.fichiers, inventaire.illisibles);
                }
                Ok(Retour::Converti { faits, echecs }) => {
                    self.a_jour = echecs.is_empty();
                    self.note = Bilan { deposes: faits, echecs }.conclure_conversion();
                }
                Ok(Retour::Ressorti(Ok(chemin))) => {
                    let dossier = chemin.parent().map(nom_de).unwrap_or_default();
                    self.note.texte = format!("Saved as {} in {dossier}. That copy is not encrypted.", nom_de(&chemin));
                }
                Ok(Retour::Place(libre)) => self.libre = libre,
                Ok(Retour::Supprime(id, Ok(()))) => {
                    self.vitrine.oublier(&id);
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
        self.a_convertir.clear();
        if let Some(tache) = &self.tache {
            tache.suivi.annuler();
        }
    }

    fn compter(&self) -> [usize; FILTRES.len()] {
        let mut comptes = [0; FILTRES.len()];
        comptes[0] = self.fichiers.len();
        for fichier in &self.fichiers {
            let sorte = Some(Sorte::de(&fichier.nom));
            comptes[FILTRES.iter().position(|(filtre, ..)| *filtre == sorte).unwrap_or(0)] += 1;
        }
        comptes
    }

    fn filtrer(&mut self, rang: usize) {
        self.filtre = rang;
        self.etape = Etape::Liste;
        self.image = None;
    }

    pub fn menu(&mut self, ui: &mut Ui) {
        ui.add_space(14.0);
        for (rang, compte) in self.compter().into_iter().enumerate() {
            let (sorte, nom, _) = FILTRES[rang];
            if ligne_menu(ui, icone_de(sorte), nom, rang == self.filtre, &compte.to_string()) {
                self.filtrer(rang);
            }
        }
        self.place(ui);
    }

    /// En petit, seuls les filtres qui montrent quelque chose valent qu'on fasse défiler la ligne jusqu'à eux.
    pub fn rangee(&mut self, ui: &mut Ui) {
        let comptes = self.compter();
        let utiles: Vec<usize> = (0..FILTRES.len()).filter(|rang| *rang == 0 || *rang == self.filtre || comptes[*rang] > 0).collect();
        let liste: Vec<_> = utiles.iter().map(|rang| {
            let (sorte, nom, _) = FILTRES[*rang];
            Onglet { nom: nom.into(), icone: Some(icone_de(sorte)), droite: comptes[*rang].to_string(), ..Default::default() }
        }).collect();
        let ouverte = utiles.iter().position(|rang| *rang == self.filtre).unwrap_or(0);
        if let Some(choisi) = cadre::rangee(ui, "filtres", &liste, ouverte) {
            self.filtrer(utiles[choisi]);
        }
    }

    /// Ce que le coffre-fort pèse, et ce qu'il reste sur la clé.
    fn place(&self, ui: &mut Ui) {
        const CASES: usize = 24;
        const HAUTEUR: f32 = 88.0;
        let rect = ui.max_rect();
        if rect.bottom() - ui.cursor().top() < HAUTEUR {
            return;
        }
        let zone = Rect::from_min_max(pos2(rect.left() + BORD, rect.bottom() - HAUTEUR), pos2(rect.right() - BORD, rect.bottom() - 16.0));
        let pese: u64 = self.fichiers.iter().map(|f| f.taille).sum();
        let compte = if self.fichiers.len() == 1 { "1 file".to_owned() } else { format!("{} files", self.fichiers.len()) };
        let haut = format!("{} encrypted", taille_lisible(pese));
        let bas = self.libre.map(|libre| format!("{} left on drive", taille_lisible(libre)));
        ecrire_ligne(ui, zone.left_top(), Align2::LEFT_TOP, &haut, mono(12.5), BLANC, zone.width());
        if let Some(bas) = &bas {
            ecrire_ligne(ui, zone.left_bottom(), Align2::LEFT_BOTTOM, bas, mono(12.5), GRIS, zone.width());
        }
        let part = self.libre.map_or(0.0, |libre| pese as f64 / pese.saturating_add(libre).max(1) as f64) as f32;
        let part = ui.ctx().animate_value_with_time(egui::Id::unique("place-du-coffre-fort"), part, ui.style().animation_time * 2.0);
        let (pas, cote) = (zone.width() / CASES as f32, pixels_entiers(ui.ctx(), 5.0));
        for rang in 0..CASES {
            // Un seul fichier allume déjà une case : une jauge vide dirait qu'il n'y a rien.
            let allumee = part > 0.0 && (rang as f32) < (part * CASES as f32).max(0.5);
            let coin = pos2(zone.left() + rang as f32 * pas, zone.center().y - cote / 2.0);
            ui.painter().rect_filled(Rect::from_min_size(coin, vec2(cote, cote)), 0.0, if allumee { BLANC } else { TRAIT });
        }
        let libelle = [Some(format!("{compte}, {haut}")), bas].into_iter().flatten().collect::<Vec<_>>().join(", ");
        ui.interact(zone, ui.scope_id().with("place"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, libelle.as_str()));
    }

    pub fn montrer(&mut self, ui: &mut Ui, lisible: bool) {
        self.vitrine.relever(ui.ctx().cumulative_frame_nr());
        let duree = if ui.style().animation_time > 0.0 { 0.35 } else { 0.0 };
        let part = ui.ctx().animate_bool_with_time(egui::Id::unique("coffre-fort-lisible"), lisible, duree);
        if let Some(vue) = &self.image
            && matches!(agrandir(ui, vue, lisible), Suite::Fermer)
        {
            self.image = None;
        }
        self.etape = match std::mem::replace(&mut self.etape, Etape::Liste) {
            Etape::Liste => self.liste(ui, part),
            Etape::Choisir(explorateur) => self.choisir(ui, explorateur, part),
            Etape::Fiche { id, confirmation } => self.fiche(ui, id, confirmation, part),
            Etape::Ressortir { id, vers } => self.ressortir(ui, id, vers, part),
        };
        self.vitrine.commander(self.transfert().is_none());
    }

    /// Le transfert en cours et les nouvelles du dernier, en bas : la grille ne saute pas quand ils arrivent.
    fn pied(&mut self, ui: &mut Ui, part: f32) {
        let transfert = self.tache.as_ref().is_some_and(|t| t.action.est_un_transfert() && t.debut.elapsed() >= DELAI_AVANCEMENT);
        if !transfert && self.note.est_vide() && self.illisibles == 0 {
            return;
        }
        let marge = marge(ui.available_width());
        let cadre = Frame::NONE.inner_margin(Margin { left: marge as i8, right: 12, top: 12, bottom: 14 });
        sans_trait(Panel::bottom("pied-du-coffre-fort")).show(ui, |ui| {
            ui.painter().hline(ui.max_rect().x_range(), ui.max_rect().top() + 0.5, trait_net(ui.ctx(), TRAIT));
            cadre.show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                if transfert {
                    self.avancement(ui, part);
                } else if !self.note.est_vide() {
                    self.note.vue = true;
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 0.0), Sense::hover());
                    let croix = Rect::from_min_size(pos2(rect.right() - 34.0, rect.top() - 6.0), vec2(34.0, 34.0));
                    ui.scope(|ui| {
                        ui.set_max_width(rect.width() - 46.0);
                        self.note.montrer(ui, part);
                    });
                    if ui.scope_builder(UiBuilder::new().id_salt("croix").max_rect(croix), |ui| Bouton::new("Dismiss", Genre::Discret).icone_seule(icone::fermer()).montrer(ui).clicked()).inner {
                        self.note = Note::default();
                    }
                }
                if self.illisibles > 0 {
                    let texte = match self.illisibles {
                        1 => "1 file can't be read: it is damaged, or belongs to another vault. It stays on the drive.".to_owned(),
                        n => format!("{n} files can't be read: they are damaged, or belong to another vault. They stay on the drive."),
                    };
                    avertissement(ui, &texte, GRIS);
                }
            });
        });
    }

    fn liste(&mut self, ui: &mut Ui, part: f32) -> Etape {
        let (sorte, nom, genre) = FILTRES[self.filtre];
        let lecture = self.tache.as_ref().is_some_and(|t| t.action == Action::Lister);
        let rien = self.fichiers.is_empty() && self.transfert().is_none() && !lecture;
        let mut ajouter = cadre::entete(ui, |ui, place| {
            let bouton = UiBuilder::new().id_salt("ajouter").max_rect(place).layout(Layout::right_to_left(Align::Center));
            // Vide, le coffre-fort a déjà ce bouton en son milieu.
            let (demande, libre) = ui.scope_builder(bouton, |ui| {
                (!rien && bouton_ajouter(place.width() > LARGEUR_ETROITE).montrer(ui).clicked(), ui.cursor().right() - place.left() - 16.0)
            }).inner;
            ecrire_ligne(ui, place.left_center(), Align2::LEFT_CENTER, nom, gras(19.0), BLANC, libre.max(40.0));
            demande
        });
        self.pied(ui, part);
        let mut suite = Etape::Liste;
        egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
            if rien {
                ajouter |= vide(ui);
                return;
            }
            let choisis: Vec<usize> = (0..self.fichiers.len()).filter(|rang| sorte.is_none() || sorte == Some(Sorte::de(&self.fichiers[*rang].nom))).collect();
            if choisis.is_empty() && !lecture && self.transfert().is_none() {
                let centre = ui.max_rect().center();
                peindre_icone(ui, icone_de(sorte), centre - vec2(0.0, 36.0), 2.0 * ICONE, TRAIT);
                let texte = ui.painter().text(centre + vec2(0.0, 14.0), Align2::CENTER_CENTER, format!("No {genre} in the vault yet"), mono(14.0), GRIS);
                ui.interact(texte, ui.scope_id().with("rien"), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("No {genre} in the vault yet")));
                return;
            }
            if let Some(id) = self.grille(ui, &choisis, part, lecture) {
                self.note = Note::default();
                suite = Etape::Fiche { id, confirmation: None };
            }
        });
        if ajouter {
            self.note = Note::default();
            suite = Etape::Choisir(Explorateur::new(ui, &self.cle, Cherche::Fichiers));
        }
        suite
    }

    fn grille(&mut self, ui: &mut Ui, choisis: &[usize], part: f32, lecture: bool) -> Option<[u8; 16]> {
        let marge = marge(ui.available_width());
        let largeur = ui.available_width() - 2.0 * marge;
        let colonnes = (((largeur + ECART.x) / (CASE_MIN + ECART.x)) as usize).max(2);
        let case = vec2((largeur - ECART.x * (colonnes - 1) as f32) / colonnes as f32, 0.0);
        let case = vec2(case.x, (case.x * 0.75).round());
        let hauteur = case.y + LEGENDE + ECART.y;
        // Le fichier en cours de chiffrement prend la première place, là où il restera.
        let en_cours = self.tache.as_ref().filter(|t| t.action == Action::Deposer && t.debut.elapsed() >= DELAI_AVANCEMENT).map(|t| (t.avance(), t.nom.clone()));
        let avant = usize::from(en_cours.is_some());
        // Pendant la lecture, des cases vides tiennent la place de celles qui arrivent.
        let nombre = if lecture { colonnes * 2 } else { choisis.len() + avant };
        let lampe = self.lampe(ui, part);
        let image = ui.ctx().cumulative_frame_nr();
        let mut ouvrir = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        ScrollArea::vertical().id_salt(("fichiers-du-coffre-fort", self.filtre)).auto_shrink(false).show_viewport(ui, |ui, visible| {
            let rangees = nombre.div_ceil(colonnes);
            let haut = ui.max_rect().top() + 20.0;
            ui.set_height(rangees as f32 * hauteur + 20.0);
            let premiere = ((visible.top() - 20.0) / hauteur).max(0.0) as usize;
            let derniere = (((visible.bottom() - 20.0) / hauteur).ceil().max(0.0) as usize).min(rangees);
            for rang in premiere * colonnes..(derniere * colonnes).min(nombre) {
                let coin = pos2(ui.max_rect().left() + marge + (rang % colonnes) as f32 * (case.x + ECART.x), haut + (rang / colonnes) as f32 * hauteur);
                let place = Rect::from_min_size(coin, case + vec2(0.0, LEGENDE));
                let dessin = Rect::from_min_size(coin, case);
                if lecture {
                    peindre_case(ui.painter(), dessin, None, &Pose { nom: "", graine: rang as u64 * 977, feuille: false, lampe: Lampe::ETEINTE, part, entiere: 0.0 });
                    continue;
                }
                match (&en_cours, rang) {
                    (Some((avance, nom)), 0) => peindre_en_cours(ui, place, dessin, *avance, nom, part),
                    _ => {
                        let fichier = &self.fichiers[choisis[rang - avant]];
                        if peindre_fichier(ui, place, dessin, fichier, &mut self.vitrine, image, rang, lampe, part) {
                            ouvrir = Some(fichier.id);
                        }
                    }
                }
            }
        });
        ouvrir
    }

    /// Elle s'allume et s'éteint en douceur, et reste où la souris est sortie.
    fn lampe(&mut self, ui: &Ui, part: f32) -> Lampe {
        let souris = ui.input(|i| i.pointer.hover_pos()).filter(|place| ui.rect_contains_pointer(ui.max_rect()) && ui.max_rect().expand(RAYON).contains(*place));
        if let Some(place) = souris {
            self.souris = place;
        }
        let force = ui.ctx().animate_bool_with_time(egui::Id::unique("lampe"), souris.is_some() && part >= 1.0, ui.style().animation_time * 1.5);
        Lampe { centre: self.souris, force: adoucir(force) }
    }

    fn choisir(&mut self, ui: &mut Ui, mut explorateur: Explorateur, part: f32) -> Etape {
        let retour = en_tete_retour(ui, "Add files");
        let nombre = explorateur.choisis.len();
        let libelle = match nombre {
            0 => "Encrypt".to_owned(),
            1 => "Encrypt 1 file".to_owned(),
            n => format!("Encrypt {n} files"),
        };
        let (valider, annuler) = boutons_du_bas(ui, &libelle, icone::cadenas(), nombre > 0);
        self.pied(ui, part);
        // Les choix survivent à un changement de dossier : on peut en prendre dans plusieurs.
        parcourir(ui, &mut explorateur, "Pick one or more files. aparte encrypts a copy, the originals stay where they are.");
        if valider {
            self.deposer(ui.ctx(), explorateur.choisis);
            return Etape::Liste;
        }
        if annuler || retour || echap(ui) { Etape::Liste } else { Etape::Choisir(explorateur) }
    }

    fn ressortir(&mut self, ui: &mut Ui, id: [u8; 16], mut vers: Explorateur, part: f32) -> Etape {
        let retour = en_tete_retour(ui, "Save a copy");
        let ici = if vers.dossier == self.cle { "the USB drive".to_owned() } else { nom_de(&vers.dossier) };
        let (valider, annuler) = boutons_du_bas(ui, "Save here", icone::telecharger(), self.tache.is_none());
        self.pied(ui, part);
        parcourir(ui, &mut vers, &format!("Save in {ici}. The copy won't be encrypted: anyone who finds it can open it."));
        if valider {
            let (dossier, fichier) = (vers.dossier.clone(), self.fichiers.iter().find(|f| f.id == id));
            let (nom, taille) = fichier.map(|f| (f.nom.to_string(), f.taille)).unwrap_or_default();
            self.lancer(ui.ctx(), Action::Ressortir, 1, move |reserve, suivi, dire| {
                suivi.prevoir(taille);
                dire(Retour::Commence(nom));
                dire(Retour::Ressorti(reserve.sortir(&id, &dossier, suivi)));
            });
        }
        if valider || annuler || retour || echap(ui) { Etape::Fiche { id, confirmation: None } } else { Etape::Ressortir { id, vers } }
    }

    fn fiche(&mut self, ui: &mut Ui, id: [u8; 16], confirmation: Option<Instant>, part: f32) -> Etape {
        let sorte = FILTRES[self.filtre].0;
        let voisins: Vec<[u8; 16]> = self.fichiers.iter().filter(|f| sorte.is_none() || sorte == Some(Sorte::de(&f.nom))).map(|f| f.id).collect();
        let (Some(fichier), Some(rang)) = (self.fichiers.iter().find(|f| f.id == id).cloned(), voisins.iter().position(|autre| *autre == id)) else { return Etape::Liste };
        let clavier = self.image.is_none() && ui.memory(|m| m.focused().is_none());
        let touche = |touche| clavier && ui.input(|i| i.key_pressed(touche));
        let (mut avancer, mut reculer) = (touche(Key::ArrowRight), touche(Key::ArrowLeft));
        let retour = cadre::entete(ui, |ui, place| {
            let retour = fleche_retour(ui, place);
            let fleches = UiBuilder::new().id_salt("fleches").max_rect(place).layout(Layout::right_to_left(Align::Center));
            let libre = ui.scope_builder(fleches, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                avancer |= Bouton::new("Next file", Genre::Discret).icone_seule(icone::avancer()).actif(voisins.len() > 1).montrer(ui).clicked();
                reculer |= Bouton::new("Previous file", Genre::Discret).icone_seule(icone::avancer()).retourne().actif(voisins.len() > 1).montrer(ui).clicked();
                ui.painter().text(pos2(ui.cursor().right() - 8.0, place.center().y), Align2::RIGHT_CENTER, format!("{} of {}", rang + 1, voisins.len()), mono(12.5), GRIS).left()
            }).inner;
            let gauche = place.left() + RETRAIT_TITRE;
            let galley = ligne_coupee(ui, &fichier.nom, gras(19.0), BLANC, libre - gauche - 16.0);
            let origine = pos2(gauche, place.center().y - galley.size().y / 2.0);
            let titre = ui.interact(Rect::from_min_size(origine, galley.size()), ui.scope_id().with("titre"), Sense::hover());
            titre.widget_info(|| WidgetInfo::labeled(Role::Label, true, fichier.nom.as_str()));
            peindre_message(ui.painter(), origine, &galley, &octets(&id), part, BLANC, GRIS);
            if galley.elided || galley.text() != fichier.nom.as_str() {
                titre.on_hover_text(fichier.nom.as_str());
            }
            retour
        });
        self.pied(ui, part);
        let mut suite = Etape::Fiche { id, confirmation };
        let etroit = ui.available_width() < 620.0;
        let marge = marge(ui.available_width());
        if etroit {
            egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
                ScrollArea::vertical().id_salt(id).auto_shrink(false).show(ui, |ui| {
                    Frame::NONE.inner_margin(Margin { left: marge as i8, right: marge as i8, top: 16, bottom: 20 }).show(ui, |ui| {
                        let (scene, _) = ui.allocate_exact_size(vec2(ui.available_width(), (ui.available_width() * 0.75).min(360.0)), Sense::hover());
                        self.scene(ui, scene, &fichier, part);
                        ui.add_space(14.0);
                        suite = self.details(ui, &fichier, confirmation, true);
                    });
                });
            });
        } else {
            let cote = Frame::NONE.inner_margin(Margin { left: 20, right: 20, top: 20, bottom: 20 });
            sans_trait(Panel::right("details")).exact_size(252.0).show(ui, |ui| {
                ui.painter().vline(ui.max_rect().left() + 0.5, ui.max_rect().y_range(), trait_net(ui.ctx(), TRAIT));
                ScrollArea::vertical().id_salt(id).auto_shrink(false).show(ui, |ui| cote.show(ui, |ui| suite = self.details(ui, &fichier, confirmation, false)));
            });
            egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| self.scene(ui, ui.max_rect().shrink(marge), &fichier, part));
        }
        let aller = match (avancer, reculer) {
            (true, false) => Some((rang + 1) % voisins.len()),
            (false, true) => Some((rang + voisins.len() - 1) % voisins.len()),
            _ => None,
        };
        if let Some(rang) = aller {
            self.note = Note::default();
            return Etape::Fiche { id: voisins[rang], confirmation: None };
        }
        if retour || self.image.is_none() && matches!(suite, Etape::Fiche { .. }) && echap(ui) {
            self.note = Note::default();
            return Etape::Liste;
        }
        suite
    }

    /// Le grand aperçu, qui se découvre case par case. Une image se clique pour la voir en entier.
    fn scene(&mut self, ui: &mut Ui, place: Rect, fichier: &Fichier, part: f32) {
        let image = ui.ctx().cumulative_frame_nr();
        let id = fichier.id;
        // En attendant le grand, le petit est souvent déjà là.
        let grand = if fichier.entier { self.vitrine.voir((id, true), image).is_some() } else { true };
        let pret = self.vitrine.voir((id, grand), image);
        let decouvert = if pret.is_some() { arrivee(ui.ctx(), ui.scope_id().with((id, "decouvert")), 0.08, 0.5) } else { 0.0 };
        let pose = Pose { nom: &fichier.nom, graine: graine(&id), feuille: false, lampe: Lampe::ETEINTE, part: part * decouvert, entiere: 1.0 };
        let rect = if fichier.entier { peindre_grand(ui, place, pret, &pose, &octets(&id)) } else { peindre_abime(ui, place) };
        if !fichier.entier || !est_une_image(Path::new(fichier.nom.as_str())) {
            return;
        }
        let loupe = ui.interact(rect, ui.scope_id().with("voir"), Sense::click());
        loupe.widget_info(|| WidgetInfo::labeled(Role::Button, true, "View image"));
        if loupe.has_focus() {
            cerner(ui, rect);
        }
        if loupe.on_hover_cursor(CursorIcon::ZoomIn).clicked() && self.tache.is_none() {
            self.note = Note::default();
            self.lancer(ui.ctx(), Action::Voir, 1, move |reserve, suivi, dire| {
                dire(Retour::Image(reserve.lire(&id, TAILLE_MAX_SOURCE, suivi).map_err(|e| e.to_string()).and_then(|octets| apercu(&octets, &|| suivi.est_annule()))));
            });
        }
    }

    fn details(&mut self, ui: &mut Ui, fichier: &Fichier, confirmation: Option<Instant>, etroit: bool) -> Etape {
        let id = fichier.id;
        let sorte = Sorte::de(&fichier.nom);
        let detail = self.vitrine.voir((id, true), ui.ctx().cumulative_frame_nr()).and_then(|a| a.detail.clone());
        let mut lignes = vec![("Type", nom_de_sorte(sorte, &fichier.nom)), ("Size", taille_lisible(fichier.taille))];
        lignes.extend(detail.map(|detail| presenter(sorte, &detail)));
        lignes.push(("Added", jour(fichier.date, "%-d %b %Y, %H:%M")));
        ui.spacing_mut().item_spacing = vec2(10.0, 14.0);
        let colonnes = if etroit { 2 } else { 1 };
        let largeur = (ui.available_width() - 10.0 * (colonnes - 1) as f32) / colonnes as f32;
        for rang in lignes.chunks(colonnes) {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
            for (colonne, (nom, valeur)) in rang.iter().enumerate() {
                let coin = rect.min + vec2(colonne as f32 * (largeur + 10.0), 0.0);
                ecrire_ligne(ui, coin, Align2::LEFT_TOP, nom, mono(12.5), GRIS, largeur);
                ecrire_ligne(ui, coin + vec2(0.0, 38.0), Align2::LEFT_BOTTOM, valeur, mono(14.0), BLANC, largeur);
                let place = Rect::from_min_size(coin, vec2(largeur, 38.0));
                ui.interact(place, ui.scope_id().with(*nom), Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{nom}: {valeur}")));
            }
        }
        ui.add_space(6.0);
        if !fichier.entier {
            avertissement(ui, "This file is damaged or incomplete: it can't be opened anymore.", ROUGE);
        }
        let libre = self.tache.is_none();
        let suite = Etape::Fiche { id, confirmation };
        if let Some(depuis) = confirmation {
            avertissement(ui, "Delete this file from the vault? There is no trash and no undo.", ROUGE);
            let pret = depuis.elapsed() >= DELAI_CONFIRMATION;
            if !pret {
                ui.ctx().request_repaint_after(DELAI_CONFIRMATION - depuis.elapsed());
            }
            let supprimer = Bouton::new("Delete for good", Genre::Danger).encadre().actif(libre && pret);
            let [garder, supprimer] = deux_boutons(ui, etroit, [Some(Bouton::new("Keep it", Genre::Principal)), Some(supprimer)]);
            if !pret {
                // La question allonge la fiche : en petit, sa réponse serait hors de l'écran.
                ui.scroll_to_cursor(Some(Align::BOTTOM));
            }
            if supprimer {
                self.lancer(ui.ctx(), Action::Supprimer, 1, move |reserve, _, dire| dire(Retour::Supprime(id, reserve.supprimer(&id))));
            }
            return if supprimer || garder { Etape::Fiche { id, confirmation: None } } else { suite };
        }
        let copier = fichier.entier.then(|| Bouton::new("Save a copy", Genre::Discret).avec(icone::telecharger()).encadre().actif(libre));
        let [copier, supprimer] = deux_boutons(ui, etroit, [copier, Some(Bouton::new("Delete", Genre::Danger).avec(icone::supprimer()).encadre().actif(libre))]);
        if copier {
            self.note = Note::default();
            return Etape::Ressortir { id, vers: Explorateur::new(ui, &self.cle, Cherche::Dossier) };
        }
        if supprimer {
            self.note = Note::default();
            return Etape::Fiche { id, confirmation: Some(Instant::now()) };
        }
        suite
    }

    fn avancement(&mut self, ui: &mut Ui, part: f32) {
        let Some(tache) = &self.tache else { return };
        let verbe = match tache.action {
            Action::Deposer => "Encrypting",
            Action::Convertir => "Upgrading encryption",
            _ => "Saving",
        };
        let (fait, total) = tache.suivi.avancement();
        let rang = if tache.nombre > 1 { format!(" {} of {}", tache.rang, tache.nombre) } else { String::new() };
        let annule = tache.suivi.est_annule();
        let etroit = ui.available_width() < LARGEUR_ETROITE;
        let haut = ui.cursor().min;
        let bouton = Rect::from_min_size(pos2(ui.max_rect().right() - if etroit { 40.0 } else { 190.0 }, haut.y), vec2(if etroit { 40.0 } else { 190.0 }, 40.0));
        ui.scope(|ui| {
            ui.set_max_width(bouton.left() - haut.x - 14.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            paragraphe(ui, &format!("{verbe}{rang}, {} of {}", taille_lisible(fait), taille_lisible(total)), BLANC);
            let galley = ligne_coupee(ui, &tache.nom, mono(13.0), GRIS, ui.available_width());
            texte_discret(ui, galley, &tache.nom, GRIS, part, &[]);
        });
        jauge(ui, tache.avance());
        let avis = if total >= LONG_TRANSFERT {
            "Keep the drive plugged in. aparte locks after 10 minutes without activity, and locking cancels the transfer."
        } else {
            "You can use the other tabs in the meantime. Locking aparte cancels the transfer."
        };
        ui.label(egui::RichText::new(avis).font(mono(12.5)).line_height(Some(18.0)).color(GRIS));
        let annuler = Bouton::new(if annule { "Cancelling" } else { "Cancel transfer" }, Genre::Discret).actif(!annule);
        let annuler = if etroit { annuler.icone_seule(icone::fermer()) } else { annuler.avec(icone::fermer()).encadre() };
        if ui.scope_builder(UiBuilder::new().id_salt("annuler").max_rect(bouton).layout(Layout::right_to_left(Align::Min)), |ui| annuler.montrer(ui).clicked()).inner {
            self.annuler();
        }
    }
}

impl Tache {
    fn avance(&self) -> f32 {
        let (fait, total) = self.suivi.avancement();
        if total == 0 { 1.0 } else { (fait as f64 / total as f64) as f32 }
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
        Self::noter(texte, self.echecs)
    }

    fn conclure_conversion(self) -> Note {
        let texte = match self.deposes {
            0 => String::new(),
            1 => "1 file re-encrypted with the new vault key.".to_owned(),
            n => format!("{n} files re-encrypted with the new vault key."),
        };
        Self::noter(texte, self.echecs)
    }

    fn noter(texte: String, echecs: Vec<String>) -> Note {
        let caches = echecs.len().saturating_sub(ECHECS_MONTRES);
        let mut echecs: Vec<_> = echecs.into_iter().take(ECHECS_MONTRES).collect();
        if caches > 0 {
            echecs.push(if caches == 1 { "1 more file was refused.".to_owned() } else { format!("{caches} more files were refused.") });
        }
        Note { texte, echecs, vue: false }
    }
}

impl Note {
    fn est_vide(&self) -> bool {
        self.texte.is_empty() && self.echecs.is_empty()
    }

    /// Une note peut contenir des noms de fichiers : elle se brouille avec eux.
    fn montrer(&self, ui: &mut Ui, part: f32) {
        if !self.texte.is_empty() {
            let galley = composer_texte(ui, &self.texte, BLANC, ui.available_width());
            texte_discret(ui, galley, &self.texte, BLANC, part, &[]);
        }
        for echec in &self.echecs {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(ICONE, 22.0), Sense::hover());
                peindre_icone(ui, icone::alerte(), rect.center(), ICONE, ROUGE);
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

const RETRAIT_TITRE: f32 = 38.0;

fn marge(largeur: f32) -> f32 {
    if largeur < LARGEUR_ETROITE { 14.0 } else { 22.0 }
}

fn echap(ui: &Ui) -> bool {
    ui.input(|i| i.key_pressed(Key::Escape))
}

fn bouton_ajouter(nomme: bool) -> Bouton<'static> {
    let bouton = Bouton::new("Add files", Genre::Principal);
    if nomme { bouton.avec(icone::ajouter()) } else { bouton.icone_seule(icone::ajouter()) }
}

fn fleche_retour(ui: &mut Ui, place: Rect) -> bool {
    let fleche = UiBuilder::new().id_salt("retour").max_rect(Rect::from_min_max(pos2(place.left() - 8.0, place.top()), place.max)).layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(fleche, |ui| Bouton::new("Back", Genre::Discret).icone_seule(icone::retour()).montrer(ui).clicked()).inner
}

fn en_tete_retour(ui: &mut Ui, nom: &str) -> bool {
    cadre::entete(ui, |ui, place| {
        ecrire_ligne(ui, place.left_center() + vec2(RETRAIT_TITRE, 0.0), Align2::LEFT_CENTER, nom, gras(19.0), BLANC, place.width() - RETRAIT_TITRE);
        fleche_retour(ui, place)
    })
}

/// Valider ou renoncer, toujours au même endroit quelle que soit la longueur de la liste au-dessus.
fn boutons_du_bas(ui: &mut Ui, libelle: &str, icone: egui::ImageSource<'static>, pret: bool) -> (bool, bool) {
    let marge = marge(ui.available_width());
    sans_trait(Panel::bottom("boutons-du-coffre-fort").exact_size(64.0)).show(ui, |ui| {
        ui.painter().hline(ui.max_rect().x_range(), ui.max_rect().top() + 0.5, trait_net(ui.ctx(), TRAIT));
        let place = ui.max_rect().shrink2(vec2(marge, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(place).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let valider = Bouton::new(libelle, Genre::Principal).avec(icone).actif(pret).montrer(ui).clicked();
            (valider, Bouton::new("Cancel", Genre::Discret).encadre().montrer(ui).clicked())
        })
        .inner
    })
    .inner
}

/// Un par ligne dans la colonne, côte à côte quand la fiche est en dessous de l'aperçu.
fn deux_boutons(ui: &mut Ui, cote_a_cote: bool, boutons: [Option<Bouton<'_>>; 2]) -> [bool; 2] {
    const HAUTEUR: f32 = 40.0;
    if !cote_a_cote || boutons.iter().any(Option::is_none) {
        return boutons.map(|bouton| bouton.is_some_and(|bouton| bouton.large().montrer(ui).clicked()));
    }
    let (rang, _) = ui.allocate_exact_size(vec2(ui.available_width(), HAUTEUR), Sense::hover());
    let mut moities = [rang.with_max_x(rang.center().x - 5.0), rang.with_min_x(rang.center().x + 5.0)].into_iter().enumerate();
    boutons.map(|bouton| {
        let (Some(bouton), Some((i, place))) = (bouton, moities.next()) else { return false };
        ui.scope_builder(UiBuilder::new().id_salt(i).max_rect(place), |ui| bouton.large().montrer(ui).clicked()).inner
    })
}

fn parcourir(ui: &mut Ui, explorateur: &mut Explorateur, consigne: &str) {
    let marge = marge(ui.available_width()) as i8;
    egui::CentralPanel::default().frame(Frame::NONE.inner_margin(Margin { left: marge, right: marge, top: 16, bottom: 0 })).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
        ui.set_max_width(ui.available_width().min(760.0));
        paragraphe(ui, consigne, GRIS);
        let bas = ui.max_rect().bottom();
        explorateur.montrer(ui, |ui| bas - ui.cursor().top());
    });
}

/// Le coffre-fort vide, au milieu de la page : ce qu'il fait, et par où commencer. Renvoie vrai quand on veut ajouter un fichier.
fn vide(ui: &mut Ui) -> bool {
    let place = Rect::from_center_size(ui.max_rect().center() - vec2(0.0, 12.0), vec2((ui.available_width() - 40.0).min(400.0), 250.0));
    ui.multiply_opacity(arrivee(ui.ctx(), egui::Id::unique("coffre-fort-vide"), 0.0, 0.3));
    ui.scope_builder(UiBuilder::new().max_rect(place).layout(Layout::top_down(Align::Center)), |ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
        peindre_icone(ui, icone::coffre_fort(), rect.center(), 48.0, BLANC);
        ui.add_space(8.0);
        titre(ui, "Your vault is empty", 19.0);
        ui.add_space(2.0);
        paragraphe(ui, "Drop files anywhere in this window, or choose them. aparte encrypts a copy on the USB drive, and it opens with your passcode.", GRIS);
        ui.add_space(12.0);
        bouton_ajouter(true).montrer(ui).clicked()
    })
    .inner
}

fn nom_de_sorte(sorte: Sorte, nom: &str) -> String {
    let extension = couper_extension(nom).1.trim_start_matches('.').to_uppercase();
    let sorte = match sorte {
        Sorte::Image => "image",
        Sorte::Video => "video",
        Sorte::Pdf => return "PDF".to_owned(),
        Sorte::Son => "audio",
        Sorte::Texte => "text",
        Sorte::Archive => "archive",
        Sorte::Autre => "file",
    };
    if extension.is_empty() { format!("{}{}", sorte[..1].to_uppercase(), &sorte[1..]) } else { format!("{extension} {sorte}") }
}

/// Ce que le moteur dit du fichier, sous le nom qui lui va.
fn presenter(sorte: Sorte, detail: &str) -> (&'static str, String) {
    let nom = match sorte {
        Sorte::Image => "Dimensions",
        Sorte::Video | Sorte::Son => "Length",
        Sorte::Archive => "Contains",
        _ if detail.contains(" page") => return ("Pages", detail.split(' ').next().unwrap_or(detail).to_owned()),
        _ => "Details",
    };
    (nom, detail.to_owned())
}

fn graine(id: &[u8; 16]) -> u64 {
    u64::from(u32::from_le_bytes([id[0], id[1], id[2], id[3]]))
}

/// Un fichier dans la grille. Renvoie vrai quand on l'ouvre.
#[allow(clippy::too_many_arguments, reason = "tout ce qui change d'une case à l'autre")]
fn peindre_fichier(ui: &mut Ui, place: Rect, dessin: Rect, fichier: &Fichier, vitrine: &mut Vitrine, image: u64, rang: usize, lampe: Lampe, part: f32) -> bool {
    let sorte = Sorte::de(&fichier.nom);
    let reponse = ui.interact(place, ui.scope_id().with(fichier.id), Sense::click());
    let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
    let entiere = ui.ctx().animate_bool(reponse.id.with("entiere"), reponse.has_focus());
    let etat = if fichier.entier { taille_lisible(fichier.taille) } else { "damaged".to_owned() };
    let date = jour(fichier.date, "%-d %b %Y");
    let mut calque = ui.new_child(UiBuilder::new().max_rect(place));
    calque.multiply_opacity(arrivee(ui.ctx(), reponse.id.with("arrivee"), (rang % 12) as f32 * 0.025, 0.3));

    let bord = if fichier.entier { TRAIT.lerp_to_gamma(GRIS, survol) } else { ROUGE.gamma_multiply(0.6 + 0.4 * survol) };
    if fichier.entier {
        let apercu = vitrine.voir((fichier.id, false), image);
        let arrive = if apercu.is_some() { arrivee(ui.ctx(), reponse.id.with("apercu"), 0.0, 0.45) } else { 0.0 };
        let pose = Pose { nom: &fichier.nom, graine: graine(&fichier.id), feuille: sorte == Sorte::Pdf, lampe, part: part * arrive, entiere };
        peindre_case(calque.painter(), dessin.shrink(1.0), apercu, &pose);
        if let Some(detail) = apercu.and_then(|a| a.detail.as_deref()).filter(|_| !matches!(sorte, Sorte::Image | Sorte::Texte)) {
            etiqueter(calque.painter(), dessin.shrink(1.0), detail);
        }
    } else {
        peindre_abime(&calque, dessin);
    }
    calque.painter().rect_stroke(dessin, 0.0, trait_net(ui.ctx(), bord), StrokeKind::Inside);
    legender(&calque, place, dessin, icone_de(Some(sorte)), &fichier.nom, &format!("{etat}, {date}"), (if fichier.entier { BLANC } else { ROUGE }, &octets(&fichier.id)), part);
    if reponse.has_focus() {
        cerner(&calque, dessin);
    }
    reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{}, {etat}, {date}", fichier.nom.as_str())));
    reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn peindre_en_cours(ui: &Ui, place: Rect, dessin: Rect, avance: f32, nom: &str, part: f32) {
    peindre_transfert(ui.painter(), dessin.shrink(1.0), avance);
    etiqueter(ui.painter(), dessin.shrink(1.0), &format!("encrypting {:.0}%", avance * 100.0));
    ui.painter().rect_stroke(dessin, 0.0, trait_net(ui.ctx(), BLANC), StrokeKind::Inside);
    legender(ui, place, dessin, icone_de(Some(Sorte::de(nom))), nom, "encrypting", (BLANC, &octets(&[])), part);
}

#[allow(clippy::too_many_arguments, reason = "deux lignes de texte et leur icône")]
fn legender(ui: &Ui, place: Rect, dessin: Rect, source: egui::ImageSource<'static>, nom: &str, sous: &str, (couleur, chiffre): (Color32, &[u8]), part: f32) {
    let haut = dessin.bottom() + 16.0;
    peindre_icone(ui, source, pos2(place.left() + PETITE_ICONE / 2.0, haut), PETITE_ICONE, if couleur == ROUGE { ROUGE } else { GRIS });
    let galley = ligne_coupee(ui, nom, mono(13.0), couleur, place.width() - 22.0);
    peindre_message(ui.painter(), pos2(place.left() + 22.0, haut - galley.size().y / 2.0), &galley, chiffre, part, couleur, GRIS);
    ecrire_ligne(ui, pos2(place.left(), place.bottom()), Align2::LEFT_BOTTOM, sous, mono(12.0), if couleur == ROUGE { ROUGE } else { GRIS }, place.width());
}

/// Un fichier abîmé n'a plus d'aperçu : une croix dans sa case.
fn peindre_abime(ui: &Ui, place: Rect) -> Rect {
    let rect = Rect::from_center_size(place.center(), vec2(place.width().min(place.height() / 0.75), place.height().min(place.width() * 0.75)));
    ui.painter().rect_stroke(rect, 0.0, trait_net(ui.ctx(), TRAIT), StrokeKind::Inside);
    peindre_icone(ui, icone::alerte(), rect.center(), (rect.width() * 0.16).min(44.0), ROUGE);
    rect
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
