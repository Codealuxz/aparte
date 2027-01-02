//! Parcourir les dossiers de l'ordinateur. Le sélecteur du système garderait le nom des fichiers ouverts dans
//! l'historique de l'ordinateur, d'où cette liste maison.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use eframe::egui::{self, Align, Align2, CursorIcon, Layout, Role, ScrollArea, Sense, Ui, WidgetInfo, pos2, vec2};

use super::entree::en_fond;
use super::theme::*;
use crate::photo::est_une_image;

const ENTREES_MAX: usize = 5000;
pub const LIGNE: f32 = 34.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Cherche {
    Image,
    /// N'importe quels fichiers, plusieurs à la fois.
    Fichiers,
    Dossier,
}

pub enum Choix {
    Aucun,
    /// Un autre dossier vient de s'ouvrir.
    Ailleurs,
    Fichier(PathBuf),
}

struct Entree {
    nom: String,
    dossier: bool,
}

pub struct Explorateur {
    cherche: Cherche,
    cle: PathBuf,
    pub dossier: PathBuf,
    pub choisis: Vec<PathBuf>,
    entrees: Result<Vec<Entree>, &'static str>,
    lecture: Option<Receiver<Result<Vec<Entree>, &'static str>>>,
}

impl Explorateur {
    /// `cle` est le dossier du coffre : on y cherche d'abord, un fichier posé là ne laisse rien sur l'ordinateur.
    pub fn new(ui: &Ui, cle: &Path, cherche: Cherche) -> Self {
        let mut explorateur = Self { cherche, cle: cle.to_owned(), dossier: PathBuf::new(), choisis: Vec::new(), entrees: Ok(Vec::new()), lecture: None };
        explorateur.ouvrir(ui, cle.to_owned());
        explorateur
    }

    pub fn ouvrir(&mut self, ui: &Ui, dossier: PathBuf) {
        self.dossier.clone_from(&dossier);
        let cherche = self.cherche;
        // Au premier accès, macOS demande l'autorisation et bloque la lecture jusqu'à la réponse.
        self.lecture = Some(en_fond(ui, move || lister(&dossier, cherche)));
    }

    /// `hauteur` donne celle de la liste, une fois les raccourcis posés.
    pub fn montrer(&mut self, ui: &mut Ui, hauteur: impl FnOnce(&Ui) -> f32) -> Choix {
        if let Some(entrees) = self.lecture.as_ref().and_then(|l| l.try_recv().ok()) {
            self.lecture = None;
            self.entrees = entrees;
        }
        let mut aller = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (nom, source, dossier) in raccourcis(&self.cle, self.cherche) {
                let genre = if self.dossier == dossier { Genre::Principal } else { Genre::Discret };
                if Bouton::new(nom, genre).avec(source).encadre().montrer(ui).clicked() {
                    aller = Some(dossier);
                }
            }
        });
        let hauteur = hauteur(ui).max(LIGNE * 3.0);
        let choisi = ui.allocate_ui_with_layout(vec2(ui.available_width(), hauteur), Layout::top_down(Align::Min), |ui| self.liste(ui, hauteur)).inner;
        match choisi {
            Some((chemin, false)) if self.cherche == Cherche::Fichiers => match self.choisis.iter().position(|c| *c == chemin) {
                Some(place) => drop(self.choisis.remove(place)),
                None => self.choisis.push(chemin),
            },
            Some((chemin, false)) => return Choix::Fichier(chemin),
            Some((dossier, true)) => aller = Some(dossier),
            None => {}
        }
        let Some(dossier) = aller else { return Choix::Aucun };
        self.ouvrir(ui, dossier);
        Choix::Ailleurs
    }

    /// Ce qui vient d'être cliqué, et si c'est un dossier.
    fn liste(&self, ui: &mut Ui, hauteur: f32) -> Option<(PathBuf, bool)> {
        ui.set_min_height(hauteur);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut choisi = None;
        let entrees = match (&self.lecture, &self.entrees) {
            (Some(_), _) => {
                dire(ui, "Reading the folder.");
                return None;
            }
            (None, Err(erreur)) => {
                avertissement(ui, erreur, ROUGE);
                &Vec::new()
            }
            (None, Ok(entrees)) => entrees,
        };
        if let Some(parent) = self.dossier.parent()
            && ligne(ui, icone::retour(), "Parent folder", GRIS, false)
        {
            choisi = Some((parent.to_owned(), true));
        }
        if entrees.is_empty() {
            if self.entrees.is_ok() {
                dire(ui, match self.cherche {
                    Cherche::Image => "No images in this folder.",
                    Cherche::Fichiers => "This folder is empty.",
                    Cherche::Dossier => "No other folders here.",
                });
            }
            return choisi;
        }
        ScrollArea::vertical().id_salt(&self.dossier).auto_shrink(false).max_height(hauteur - LIGNE).show_rows(ui, LIGNE, entrees.len(), |ui, visibles| {
            for entree in &entrees[visibles] {
                let chemin = self.dossier.join(&entree.nom);
                let source = match entree.dossier {
                    true => icone::dossier(),
                    false if est_une_image(&chemin) => icone::image(),
                    false => icone::fichier(),
                };
                if ligne(ui, source, &entree.nom, BLANC, self.choisis.contains(&chemin)) {
                    choisi = Some((chemin, entree.dossier));
                }
            }
        });
        choisi
    }
}

fn dire(ui: &mut Ui, texte: &str) {
    ui.add_space(8.0);
    paragraphe(ui, texte, GRIS);
}

/// Une ligne choisie s'inverse, comme un texte sélectionné.
fn ligne(ui: &mut Ui, source: egui::ImageSource<'static>, nom: &str, couleur: egui::Color32, choisie: bool) -> bool {
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), LIGNE), Sense::click());
    let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
    let (fond, encre) = if choisie { (BLANC.lerp_to_gamma(GRIS, survol * 0.3), NOIR) } else { (NOIR.lerp_to_gamma(ETEINT, survol), couleur) };
    ui.painter().rect_filled(if choisie { rect.shrink2(vec2(0.0, 1.0)) } else { rect }, 0.0, fond);
    peindre_icone(ui, source, pos2(rect.left() + 18.0, rect.center().y), ICONE, encre);
    ecrire_ligne(ui, pos2(rect.left() + 38.0, rect.center().y), Align2::LEFT_CENTER, nom, mono(14.0), encre, rect.width() - 48.0);
    reponse.widget_info(|| if choisie { WidgetInfo::selected(Role::Button, true, true, nom) } else { WidgetInfo::labeled(Role::Button, true, nom) });
    reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn raccourcis(cle: &Path, cherche: Cherche) -> Vec<(&'static str, egui::ImageSource<'static>, PathBuf)> {
    // Sous Linux, ces dossiers portent leur nom traduit.
    const LIEUX: [(&str, &[&str]); 4] = [
        ("Desktop", &["Desktop", "Bureau"]),
        ("Downloads", &["Downloads", "Téléchargements"]),
        ("Documents", &["Documents"]),
        ("Pictures", &["Pictures", "Images"]),
    ];
    let maison = std::env::home_dir().unwrap_or_default();
    let trouver = |noms: &[&str]| noms.iter().map(|nom| maison.join(nom)).find(|chemin| chemin.is_dir());
    let utiles = LIEUX.iter().filter(|(libelle, _)| cherche != Cherche::Image || *libelle != "Documents");
    let icone_de = |libelle| match libelle {
        "Desktop" => icone::ecran(),
        "Downloads" => icone::telecharger(),
        "Pictures" => icone::image(),
        _ => icone::pdf(),
    };
    std::iter::once(("Drive", icone::disque(), cle.to_owned())).chain(utiles.filter_map(|(libelle, noms)| Some((*libelle, icone_de(*libelle), trouver(noms)?)))).collect()
}

fn lister(dossier: &Path, cherche: Cherche) -> Result<Vec<Entree>, &'static str> {
    let mut entrees: Vec<Entree> = std::fs::read_dir(dossier)
        .map_err(|_| "Can't read this folder.")?
        .flatten()
        .filter_map(|entree| {
            let nom = entree.file_name().into_string().ok()?;
            let chemin = entree.path();
            let dossier = chemin.is_dir();
            let utile = match cherche {
                _ if dossier => !nom.ends_with(".app"),
                Cherche::Image => est_une_image(&chemin),
                Cherche::Fichiers => entree.file_type().is_ok_and(|genre| genre.is_file()),
                Cherche::Dossier => false,
            };
            (utile && !nom.starts_with(['.', '$'])).then_some(Entree { nom, dossier })
        })
        .take(ENTREES_MAX)
        .collect();
    entrees.sort_by_cached_key(|e| (!e.dossier, e.nom.to_lowercase()));
    Ok(entrees)
}
