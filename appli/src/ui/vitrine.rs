//! Les aperçus du coffre-fort : des points en noir et blanc, et la vraie image autour de la souris.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use eframe::egui::{self, Align2, Color32, ColorImage, Mesh, Painter, Pos2, Rect, Vec2, pos2, text::LayoutJob, vec2};
use image::{RgbaImage, imageops};

use super::images::Vue;
use super::matrice::brasser;
use super::theme::*;
use crate::fichiers::{self, Reserve, Suivi, couper_extension};
use crate::photo;
use crate::vignette::{Corps, Vignette};

/// Le numéro d'un fichier, et vrai pour son aperçu en grand.
pub type Cible = ([u8; 16], bool);

/// Assez pour la plus grande case d'une grille, sur un écran à double résolution.
const COTE_CASE: u32 = 480;
const COTE_RELIEF: u32 = 128;
/// Au-delà, les aperçus qu'on n'a pas vus depuis le plus longtemps quittent la mémoire.
const GARDES: usize = 96;
pub const RAYON: f32 = 74.0;

/// L'image en niveaux de gris et en tout petit : ce qui donne leur taille aux points.
struct Relief {
    largeur: usize,
    niveaux: Vec<u8>,
}

enum Dessin {
    Image { vue: Vue, relief: Relief },
    Texte(Vec<String>),
    Onde(Vec<u8>),
    Rien,
}

pub struct Apercu {
    dessin: Dessin,
    pub detail: Option<String>,
    vu: u64,
}

enum Pret {
    Image(ColorImage, Relief),
    Autre(Corps),
}

#[derive(Default)]
struct Commande {
    voulus: Vec<Cible>,
    /// Pendant un transfert, on se contente des aperçus déjà faits : en fabriquer ralentirait la clé.
    fabriquer: bool,
}

pub struct Vitrine {
    apercus: HashMap<Cible, Apercu>,
    en_route: HashSet<Cible>,
    vus: Vec<Cible>,
    commande: Arc<(Mutex<Commande>, Condvar)>,
    retours: Receiver<(Cible, Pret, Option<String>)>,
    suivi: Arc<Suivi>,
}

impl Vitrine {
    pub fn new(ctx: &egui::Context, reserve: Reserve) -> Self {
        let commande = Arc::<(Mutex<Commande>, Condvar)>::default();
        let (emetteur, retours) = mpsc::channel();
        let suivi = Arc::new(Suivi::default());
        let (ordres, ctx) = (commande.clone(), ctx.clone());
        fichiers::lancer(&suivi, move |suivi| {
            let mut a_fabriquer = HashSet::new();
            while let Some((cible, fabriquer)) = attendre(&ordres, &a_fabriquer, suivi) {
                let vignette = if fabriquer { reserve.rattraper_vignette(&cible.0, suivi).ok() } else { reserve.vignette(&cible.0) };
                if vignette.is_none() && !fabriquer {
                    a_fabriquer.insert(cible.0);
                    ordres.0.lock().unwrap_or_else(PoisonError::into_inner).voulus.push(cible);
                    continue;
                }
                let Vignette { corps, detail } = vignette.unwrap_or(Vignette { corps: Corps::Rien, detail: None });
                // La page a pu être quittée entre-temps.
                let _ = emetteur.send((cible, preparer(corps, cible.1), detail));
                ctx.request_repaint();
            }
        });
        Self { apercus: HashMap::new(), en_route: HashSet::new(), vus: Vec::new(), commande, retours, suivi }
    }

    pub fn relever(&mut self, image: u64) {
        for (cible, pret, detail) in self.retours.try_iter() {
            self.en_route.remove(&cible);
            let dessin = match pret {
                Pret::Image(pixels, relief) => Dessin::Image { vue: Vue::new(pixels), relief },
                Pret::Autre(Corps::Texte(texte)) => Dessin::Texte(texte.lines().map(|ligne| ligne.replace('\t', "  ")).collect()),
                Pret::Autre(Corps::Onde(niveaux)) => Dessin::Onde(niveaux),
                Pret::Autre(_) => Dessin::Rien,
            };
            self.apercus.insert(cible, Apercu { dessin, detail, vu: image });
        }
    }

    /// L'aperçu s'il est prêt. Sinon, il est demandé.
    pub fn voir(&mut self, cible: Cible, image: u64) -> Option<&Apercu> {
        self.vus.push(cible);
        let apercu = self.apercus.get_mut(&cible)?;
        apercu.vu = image;
        Some(apercu)
    }

    /// Après avoir peint : commande ce qui manquait à l'écran, et oublie ce qui n'y est plus.
    pub fn commander(&mut self, fabriquer: bool) {
        let vus = std::mem::take(&mut self.vus);
        let (ordres, reveil) = &*self.commande;
        let mut ordres = ordres.lock().unwrap_or_else(PoisonError::into_inner);
        let en_route = &mut self.en_route;
        ordres.voulus.retain(|cible| vus.contains(cible) || !en_route.remove(cible));
        ordres.fabriquer = fabriquer;
        for cible in vus {
            if !self.apercus.contains_key(&cible) && en_route.insert(cible) {
                ordres.voulus.push(cible);
            }
        }
        drop(ordres);
        reveil.notify_one();
        while self.apercus.len() > GARDES {
            let Some(ancien) = self.apercus.iter().min_by_key(|(_, apercu)| apercu.vu).map(|(cible, _)| *cible) else { break };
            self.apercus.remove(&ancien);
        }
    }

    pub fn oublier(&mut self, id: &[u8; 16]) {
        self.apercus.retain(|(sien, _), _| sien != id);
    }

    pub fn vider(&mut self) {
        self.apercus.clear();
    }
}

impl Drop for Vitrine {
    fn drop(&mut self) {
        self.suivi.annuler();
        self.commande.1.notify_all();
    }
}

/// Le prochain aperçu à préparer, et s'il faut le fabriquer. Ceux qui sont déjà faits passent devant : ils sont immédiats.
fn attendre((ordres, reveil): &(Mutex<Commande>, Condvar), a_fabriquer: &HashSet<[u8; 16]>, suivi: &Suivi) -> Option<(Cible, bool)> {
    let mut ordres = ordres.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if suivi.est_annule() {
            return None;
        }
        let pret = ordres.voulus.iter().position(|(id, _)| !a_fabriquer.contains(id));
        let rang = pret.or(if ordres.fabriquer && !ordres.voulus.is_empty() { Some(0) } else { None });
        if let Some(rang) = rang {
            let cible = ordres.voulus.remove(rang);
            return Some((cible, pret.is_none()));
        }
        ordres = reveil.wait_timeout(ordres, Duration::from_millis(200)).unwrap_or_else(PoisonError::into_inner).0;
    }
}

fn preparer(corps: Corps, grand: bool) -> Pret {
    let Corps::Image(jpeg) = corps else { return Pret::Autre(corps) };
    let Some(pixels) = photo::relire(&jpeg) else { return Pret::Autre(Corps::Rien) };
    let (largeur, hauteur) = (pixels.width() as u32, pixels.height() as u32);
    let octets = pixels.as_raw().to_vec();
    let Some(entiere) = RgbaImage::from_raw(largeur, hauteur, octets) else { return Pret::Autre(Corps::Rien) };
    let reduire = |cote: u32| {
        let part = (cote as f32 / largeur.max(hauteur) as f32).min(1.0);
        let dimension = |longueur: u32| ((longueur as f32 * part).round() as u32).max(1);
        imageops::thumbnail(&entiere, dimension(largeur), dimension(hauteur))
    };
    let relief = Relief::new(&reduire(COTE_RELIEF));
    if grand || largeur.max(hauteur) <= COTE_CASE {
        return Pret::Image(pixels, relief);
    }
    let petite = reduire(COTE_CASE);
    Pret::Image(ColorImage::from_rgba_unmultiplied([petite.width() as usize, petite.height() as usize], &petite), relief)
}

impl Relief {
    /// Le contraste est étiré : une photo sombre resterait un rectangle noir.
    fn new(image: &RgbaImage) -> Self {
        let gris: Vec<f32> = image.pixels().map(|p| (0.3 * f32::from(p[0]) + 0.59 * f32::from(p[1]) + 0.11 * f32::from(p[2])) / 255.0).collect();
        let mut ordre = gris.clone();
        ordre.sort_by(f32::total_cmp);
        let au = |part: f32| ordre[((ordre.len() as f32 * part) as usize).min(ordre.len() - 1)];
        let bas = au(0.03);
        let haut = au(0.98).max(bas + 0.25);
        let niveaux = gris.iter().map(|gris| (((gris - bas) / (haut - bas)).clamp(0.0, 1.0).powf(0.9) * 255.0) as u8).collect();
        Self { largeur: image.width() as usize, niveaux }
    }

    fn lire(&self, part: Vec2) -> f32 {
        let hauteur = self.niveaux.len() / self.largeur;
        if !(0.0..1.0).contains(&part.x) || !(0.0..1.0).contains(&part.y) {
            return 0.0;
        }
        f32::from(self.niveaux[(part.y * hauteur as f32) as usize * self.largeur + (part.x * self.largeur as f32) as usize]) / 255.0
    }
}

/// Ce qui éclaire la grille : la souris, et à quel point.
#[derive(Clone, Copy)]
pub struct Lampe {
    pub centre: Pos2,
    pub force: f32,
}

impl Lampe {
    pub const ETEINTE: Self = Self { centre: Pos2::ZERO, force: 0.0 };

    fn eclaire(&self, point: Pos2) -> bool {
        self.force > 0.0 && self.centre.distance_sq(point) < (RAYON * self.force).powi(2)
    }
}

/// Ce qui change d'une image à l'autre pour une case.
pub struct Pose<'a> {
    pub nom: &'a str,
    pub graine: u64,
    /// Une page de PDF se pose comme une feuille, au lieu de remplir la case.
    pub feuille: bool,
    pub lampe: Lampe,
    /// De 0 (des points au hasard) à 1 (ceux de l'image).
    pub part: f32,
    /// Atteinte au clavier : elle se montre en entier.
    pub entiere: f32,
}

pub fn peindre_case(peintre: &Painter, rect: Rect, apercu: Option<&Apercu>, pose: &Pose<'_>) {
    const PAS: f32 = 4.0;
    let peintre = &peintre.with_clip_rect(rect.intersect(peintre.clip_rect()));
    let Some(apercu) = apercu else {
        let battement = 0.5 + 0.5 * ((peintre.ctx().input(|i| i.time) * 4.0).sin() as f32);
        let calme = peintre.ctx().global_style().animation_time == 0.0;
        if !calme {
            peintre.ctx().request_repaint_after(Duration::from_millis(40));
        }
        return tramer(peintre, rect, PAS, |rang, _| bruit(pose.graine, rang) * if calme { 0.7 } else { 0.4 + 0.5 * battement });
    };
    match &apercu.dessin {
        Dessin::Image { vue, relief } => {
            let place = couvrir(vue.taille(), rect, pose.feuille);
            tramer(peintre, rect, PAS, |rang, point| {
                if f32::from(brasser(pose.graine + rang as u64 * 7919)) < pose.part * 256.0 { relief.lire((point - place.min) / place.size()) } else { bruit(pose.graine, rang) }
            });
            if pose.part >= 1.0 {
                if pose.entiere > 0.0 {
                    peintre.image(vue.texture(peintre.ctx()), place, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(pose.entiere));
                }
                eclairer(&peintre.with_clip_rect(place.intersect(peintre.clip_rect())), vue, place, pose.lampe);
            }
        }
        Dessin::Texte(lignes) => peindre_lignes(peintre, rect, lignes, pose),
        Dessin::Onde(niveaux) => peindre_onde(peintre, rect, niveaux, 5.0, |point| {
            let clair = pose.part >= 1.0 && (pose.entiere > 0.5 || pose.lampe.eclaire(point));
            if clair { BLANC } else { GRIS }
        }),
        Dessin::Rien => peindre_extension(peintre, rect, pose.nom, 7.0, |point| if pose.entiere > 0.5 || pose.lampe.eclaire(point) { BLANC } else { GRIS }),
    }
}

/// L'aperçu en grand, dans sa fiche. `part` va des octets à l'image.
pub fn peindre_grand(ui: &egui::Ui, place: Rect, apercu: Option<&Apercu>, pose: &Pose<'_>, octets: &[u8]) -> Rect {
    let peintre = ui.painter();
    let encadrer = |rect: Rect| {
        peintre.rect_stroke(rect, 0.0, trait_net(ui.ctx(), TRAIT), egui::StrokeKind::Inside);
        rect
    };
    let boite = |ratio: f32| {
        let taille = vec2(place.width().min(place.height() * ratio), place.height().min(place.width() / ratio));
        Rect::from_center_size(place.center(), taille.min(vec2(720.0, 720.0 / ratio)))
    };
    let Some(apercu) = apercu else {
        let rect = encadrer(boite(4.0 / 3.0));
        peindre_case(peintre, rect.shrink(1.0), None, pose);
        return rect;
    };
    match &apercu.dessin {
        Dessin::Image { vue, .. } => {
            let rect = boite(vue.taille().x / vue.taille().y);
            vue.peindre(peintre, rect, pose.part, octets);
            rect
        }
        Dessin::Texte(lignes) => {
            let rect = encadrer(boite(4.0 / 3.0));
            let dedans = rect.shrink(18.0);
            let galley = peintre.layout(lignes.join("\n"), mono(13.0), BLANC, dedans.width());
            super::matrice::peindre_message(&peintre.with_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect())), dedans.min, &galley, octets, pose.part, BLANC, GRIS);
            rect
        }
        Dessin::Onde(niveaux) => {
            let rect = encadrer(boite(2.1));
            peindre_onde(peintre, rect, niveaux, 8.0, |_| BLANC);
            rect
        }
        Dessin::Rien => {
            let rect = encadrer(boite(4.0 / 3.0));
            peindre_extension(peintre, rect, pose.nom, 16.0, |_| BLANC);
            rect
        }
    }
}

/// Le fichier qu'on chiffre : ses octets s'allument à mesure qu'il passe.
pub fn peindre_transfert(peintre: &Painter, rect: Rect, avance: f32) {
    const PAS: f32 = 8.0;
    let (colonnes, rangees) = ((rect.width() / PAS) as usize, (rect.height() / (PAS * 2.0)) as usize);
    let marge = (rect.size() - vec2(colonnes as f32 * PAS, rangees as f32 * PAS * 2.0)) / 2.0;
    let tour = (peintre.ctx().input(|i| i.time) * 9.0) as u64;
    for rang in 0..colonnes * rangees {
        let fait = f32::from(brasser(rang as u64 * 7919 + 5)) < avance * 256.0;
        let octet = brasser(rang as u64 * 131 + if fait { 0 } else { tour * 31 });
        let centre = rect.min + marge + vec2(((rang % colonnes) as f32 + 0.5) * PAS, ((rang / colonnes) as f32 + 0.5) * PAS * 2.0);
        super::matrice::peindre_octet(peintre, centre, 15.0, octet, if fait { BLANC } else { TRAIT });
    }
    peintre.ctx().request_repaint_after(Duration::from_millis(50));
}

fn bruit(graine: u64, rang: usize) -> f32 {
    f32::from(brasser(graine + rang as u64 * 131)) / 255.0 * 0.16
}

/// Une trame de points : plus c'est clair, plus le point est gros.
fn tramer(peintre: &Painter, rect: Rect, pas: f32, niveau: impl Fn(usize, Pos2) -> f32) {
    let visible = rect.intersect(peintre.clip_rect());
    if !visible.is_positive() {
        return;
    }
    let colonnes = (rect.width() / pas).ceil() as usize;
    let rangees = (rect.height() / pas).ceil() as usize;
    let premiere = ((visible.top() - rect.top()) / pas) as usize;
    let derniere = (((visible.bottom() - rect.top()) / pas).ceil() as usize).min(rangees);
    let points = (premiere * colonnes..derniere * colonnes).filter_map(|rang| {
        let centre = rect.min + vec2((rang % colonnes) as f32 + 0.5, (rang / colonnes) as f32 + 0.5) * pas;
        let rayon = pas * 0.56 * niveau(rang, centre).sqrt();
        (rayon >= 0.3).then(|| egui::Shape::circle_filled(centre, rayon, BLANC))
    });
    peintre.extend(points);
}

/// Où poser l'image pour qu'elle remplisse la case, quitte à dépasser.
fn couvrir(taille: Vec2, rect: Rect, feuille: bool) -> Rect {
    if feuille && taille.y > taille.x {
        let largeur = rect.width() * 0.7;
        return Rect::from_min_size(pos2(rect.center().x - largeur / 2.0, rect.top() + rect.height() * 0.1), vec2(largeur, largeur * taille.y / taille.x));
    }
    Rect::from_center_size(rect.center(), taille * (rect.size() / taille).max_elem())
}

/// Un rond de la vraie image, qui se fond dans les points sur son bord.
fn eclairer(peintre: &Painter, vue: &Vue, place: Rect, lampe: Lampe) {
    const COTES: u32 = 48;
    let rayon = RAYON * lampe.force;
    if rayon < 1.0 || !Rect::from_center_size(lampe.centre, Vec2::splat(rayon * 2.0)).intersects(peintre.clip_rect()) {
        return;
    }
    let mut rond = Mesh::with_texture(vue.texture(peintre.ctx()));
    let mut sommet = |point: Pos2, couleur| {
        let uv = (point - place.min) / place.size();
        rond.vertices.push(egui::epaint::Vertex { pos: point, uv: uv.to_pos2(), color: couleur });
    };
    sommet(lampe.centre, Color32::WHITE);
    for rang in 0..COTES {
        let direction = Vec2::angled(std::f32::consts::TAU * rang as f32 / COTES as f32);
        sommet(lampe.centre + direction * rayon * 0.62, Color32::WHITE);
        sommet(lampe.centre + direction * rayon, Color32::TRANSPARENT);
    }
    for rang in 0..COTES {
        let (ici, apres) = (1 + rang * 2, 1 + (rang + 1) % COTES * 2);
        rond.indices.extend([0, ici, apres, ici, ici + 1, apres + 1, ici, apres + 1, apres]);
    }
    peintre.add(rond);
}

/// Les premières lignes d'un texte, chiffrées, et en clair sous la lampe.
fn peindre_lignes(peintre: &Painter, rect: Rect, lignes: &[String], pose: &Pose<'_>) {
    const TAILLE: f32 = 9.5;
    const INTERLIGNE: f32 = 13.5;
    const HEXA: &[u8; 16] = b"0123456789abcdef";
    let chasse = peintre.fonts_mut(|f| f.glyph_width(&mono(TAILLE), '0'));
    let debut = rect.min + vec2(12.0, 11.0);
    let places = ((rect.right() - 8.0 - debut.x) / chasse) as usize;
    let tenues = ((rect.bottom() - debut.y) / INTERLIGNE).ceil() as usize;
    for (rang, ligne) in lignes.iter().filter(|ligne| !ligne.trim().is_empty()).take(tenues).enumerate() {
        let y = debut.y + rang as f32 * INTERLIGNE;
        let clair_en = |colonne: usize| pose.part >= 1.0 && (pose.entiere > 0.5 || pose.lampe.eclaire(pos2(debut.x + (colonne as f32 + 0.5) * chasse, y + TAILLE / 2.0)));
        let mut job = LayoutJob::default();
        let lettres: Vec<(char, bool)> = ligne.chars().take(places).enumerate().map(|(colonne, lettre)| (lettre, clair_en(colonne))).collect();
        let mut colonne = 0;
        for suite in lettres.chunk_by(|a, b| a.1 == b.1) {
            let texte: String = suite.iter().enumerate().map(|(i, (lettre, clair))| match clair {
                _ if lettre.is_whitespace() => ' ',
                true => *lettre,
                false => char::from(HEXA[usize::from(brasser(pose.graine + (rang * 211 + colonne + i) as u64 * 37) % 16)]),
            }).collect();
            colonne += suite.len();
            job.append(&texte, 0.0, egui::TextFormat::simple(mono(TAILLE), if suite[0].1 { BLANC } else { GRIS.gamma_multiply(0.8) }));
        }
        job.wrap.max_width = f32::INFINITY;
        peintre.galley(pos2(debut.x, y), peintre.layout_job(job), BLANC);
    }
}

fn peindre_onde(peintre: &Painter, rect: Rect, niveaux: &[u8], pas: f32, couleur: impl Fn(Pos2) -> Color32) {
    let colonnes = ((rect.width() - 20.0) / pas).max(1.0) as usize;
    let demi = (rect.height() * 0.35 / pas) as i32;
    let gauche = rect.center().x - colonnes as f32 * pas / 2.0;
    for colonne in 0..colonnes {
        let (debut, fin) = (colonne * niveaux.len() / colonnes, ((colonne + 1) * niveaux.len()).div_ceil(colonnes));
        let niveau = niveaux[debut..fin.min(niveaux.len())].iter().max().map_or(0.0, |n| f32::from(*n) / 255.0);
        for rangee in -demi..=demi {
            let allume = rangee.abs() as f32 <= niveau * demi as f32;
            if !allume && (colonne as i32 + rangee) % 2 != 0 {
                continue;
            }
            let centre = pos2(gauche + (colonne as f32 + 0.5) * pas, rect.center().y + rangee as f32 * pas);
            peintre.circle_filled(centre, pas * if allume { 0.36 } else { 0.16 }, if allume { couleur(centre) } else { ETEINT });
        }
    }
}

/// Les lettres de A à Z puis les chiffres, en 5 colonnes de 7 points : le bit de poids faible est en haut.
const LETTRES: [[u8; 5]; 36] = [
    [0x7E, 0x11, 0x11, 0x11, 0x7E], [0x7F, 0x49, 0x49, 0x49, 0x36], [0x3E, 0x41, 0x41, 0x41, 0x22], [0x7F, 0x41, 0x41, 0x22, 0x1C],
    [0x7F, 0x49, 0x49, 0x49, 0x41], [0x7F, 0x09, 0x09, 0x09, 0x01], [0x3E, 0x41, 0x49, 0x49, 0x7A], [0x7F, 0x08, 0x08, 0x08, 0x7F],
    [0x00, 0x41, 0x7F, 0x41, 0x00], [0x20, 0x40, 0x41, 0x3F, 0x01], [0x7F, 0x08, 0x14, 0x22, 0x41], [0x7F, 0x40, 0x40, 0x40, 0x40],
    [0x7F, 0x02, 0x0C, 0x02, 0x7F], [0x7F, 0x04, 0x08, 0x10, 0x7F], [0x3E, 0x41, 0x41, 0x41, 0x3E], [0x7F, 0x09, 0x09, 0x09, 0x06],
    [0x3E, 0x41, 0x51, 0x21, 0x5E], [0x7F, 0x09, 0x19, 0x29, 0x46], [0x46, 0x49, 0x49, 0x49, 0x31], [0x01, 0x01, 0x7F, 0x01, 0x01],
    [0x3F, 0x40, 0x40, 0x40, 0x3F], [0x1F, 0x20, 0x40, 0x20, 0x1F], [0x3F, 0x40, 0x38, 0x40, 0x3F], [0x63, 0x14, 0x08, 0x14, 0x63],
    [0x07, 0x08, 0x70, 0x08, 0x07], [0x61, 0x51, 0x49, 0x45, 0x43], [0x3E, 0x51, 0x49, 0x45, 0x3E], [0x00, 0x42, 0x7F, 0x40, 0x00],
    [0x42, 0x61, 0x51, 0x49, 0x46], [0x21, 0x41, 0x45, 0x4B, 0x31], [0x18, 0x14, 0x12, 0x7F, 0x10], [0x27, 0x45, 0x45, 0x45, 0x39],
    [0x3C, 0x4A, 0x49, 0x49, 0x30], [0x01, 0x71, 0x09, 0x05, 0x03], [0x36, 0x49, 0x49, 0x49, 0x36], [0x06, 0x49, 0x49, 0x29, 0x1E],
];

fn dessin_de(lettre: char) -> Option<&'static [u8; 5]> {
    match lettre.to_ascii_uppercase() {
        lettre @ 'A'..='Z' => LETTRES.get(lettre as usize - 'A' as usize),
        chiffre @ '0'..='9' => LETTRES.get(26 + chiffre as usize - '0' as usize),
        _ => None,
    }
}

/// Ce qu'un fichier sans aperçu peut encore dire de lui : son extension, en points.
fn peindre_extension(peintre: &Painter, rect: Rect, nom: &str, pas: f32, couleur: impl Fn(Pos2) -> Color32) {
    let extension = couper_extension(nom).1.trim_start_matches('.').to_owned();
    let extension = if (1..=8).contains(&extension.len()) && extension.chars().all(|c| dessin_de(c).is_some()) { extension } else { "file".into() };
    let colonnes = extension.len() * 6 - 1;
    let pas = pas.min((rect.width() - 24.0) / (colonnes + 4) as f32);
    let lettres: Vec<_> = extension.chars().filter_map(dessin_de).collect();
    for colonne in -2..colonnes as i32 + 2 {
        for rangee in -2..9i32 {
            let dedans = (0..colonnes as i32).contains(&colonne) && (0..7).contains(&rangee) && colonne % 6 < 5;
            let allume = dedans && lettres[colonne as usize / 6][colonne as usize % 6] >> rangee & 1 == 1;
            let centre = rect.center() + vec2(colonne as f32 - colonnes as f32 / 2.0 + 0.5, rangee as f32 - 3.0) * pas;
            peintre.circle_filled(centre, pas * 0.36, if allume { couleur(centre) } else { ETEINT });
        }
    }
}

/// Le petit mot dans le coin d'une case : une durée, un nombre de pages.
pub fn etiqueter(peintre: &Painter, rect: Rect, texte: &str) {
    let galley = peintre.layout_no_wrap(texte.to_owned(), mono(11.5), BLANC);
    let place = Align2::RIGHT_BOTTOM.anchor_size(rect.max, galley.size() + vec2(14.0, 8.0));
    peintre.rect_filled(place, 0.0, NOIR);
    peintre.galley(place.min + vec2(7.0, 4.0), galley, BLANC);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_image_remplit_sa_case_sans_se_deformer() {
        let case = Rect::from_min_size(pos2(10.0, 20.0), vec2(160.0, 120.0));
        for (taille, feuille) in [(vec2(960.0, 300.0), false), (vec2(200.0, 900.0), false), (vec2(40.0, 30.0), false), (vec2(700.0, 500.0), true)] {
            let place = couvrir(taille, case, feuille);
            assert!(place.expand(0.01).contains_rect(case), "{taille:?} laisse un vide");
            assert!((place.width() / place.height() - taille.x / taille.y).abs() < 0.01, "{taille:?} est déformée");
        }
        let page = couvrir(vec2(210.0, 297.0), case, true);
        assert!(page.width() < case.width() && page.top() > case.top());
    }

    #[test]
    fn le_relief_etire_le_contraste_et_ne_deborde_pas() {
        let sombre = RgbaImage::from_fn(64, 32, |x, _| image::Rgba([x as u8, x as u8, x as u8, 255]));
        let relief = Relief::new(&sombre);
        assert!(relief.lire(vec2(0.01, 0.5)) < 0.05 && relief.lire(vec2(0.99, 0.5)) > 0.6);
        for dehors in [vec2(-0.1, 0.5), vec2(1.0, 0.5), vec2(0.5, 1.0), vec2(0.5, f32::NAN)] {
            assert_eq!(relief.lire(dehors), 0.0);
        }
        // Une image d'une seule couleur n'a pas de contraste à étirer.
        assert!(Relief::new(&RgbaImage::from_pixel(1, 1, image::Rgba([9, 9, 9, 255]))).niveaux[0] < 20);
    }

    #[test]
    fn chaque_lettre_d_extension_a_son_dessin() {
        assert!(('a'..='z').chain('0'..='9').all(|c| dessin_de(c).is_some()));
        assert!(dessin_de('é').is_none() && dessin_de('_').is_none());
    }
}
