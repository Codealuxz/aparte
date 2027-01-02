//! Les écrans à points de l'accueil : ton signe, ceux des personnes en ligne autour, et les ondes qui partent vers elles.

use eframe::egui::{self, Align2, CursorIcon, Id, Rect, Role, Sense, StrokeKind, Ui, WidgetInfo, pos2, vec2};

use super::cadre::depuis;
use super::matrice::{IMAGES_PAR_SECONDE, allume_empreinte, hasard_case, point};
use super::theme::*;

const SIGNE: i64 = 5;
const HAUTEUR_NOM: f32 = 17.0;
/// La place d'un signe et de son nom, en cases.
const LARGEUR_NOM: i64 = 11;
const REVEIL: f32 = 0.3;

struct Signe<'a> {
    /// La case en haut à gauche.
    place: (i64, i64),
    /// Rien : une place libre, encadrée.
    cle: Option<&'a [u8; 32]>,
    niveau: f32,
    nom: &'a str,
    ouvre: bool,
    /// Il porte un nom déjà connu avec une autre adresse.
    usurpe: bool,
}

struct Onde {
    centre: (i64, i64),
    force: f32,
}

enum Case {
    Libre,
    /// Recouverte par un nom.
    Cachee,
    Fixe(f32),
}

struct Grille {
    pas: f32,
    colonnes: i64,
    lignes: i64,
}

impl Grille {
    fn pour(cadre: Rect) -> Self {
        let colonnes = (cadre.width() / if cadre.width() < 600.0 { 7.0 } else { 9.0 }).round().max(1.0);
        let pas = cadre.width() / colonnes;
        Self { pas, colonnes: colonnes as i64, lignes: (cadre.height() / pas).ceil() as i64 }
    }

    /// Les lignes entières, où un signe ne sera pas coupé.
    fn entieres(&self, cadre: Rect) -> i64 {
        (cadre.height() / self.pas) as i64
    }
}

pub struct Autre<'a> {
    pub nom: &'a str,
    pub cle: Option<[u8; 32]>,
    pub la: bool,
    pub usurpe: bool,
}

/// Toi seul, qui émets.
pub fn seul(ui: &mut Ui, cadre: Rect, moi: &[u8; 32]) {
    let grille = Grille::pour(cadre);
    let lignes = grille.entieres(cadre);
    let onde = Onde { centre: (grille.colonnes / 2, lignes / 2 - 1), force: 0.75 };
    peindre(ui, cadre, &grille, &[centre(&grille, lignes, moi)], &[onde]);
}

/// Toi et les autres personnes en ligne. Renvoie le rang de celle sur qui on clique.
pub fn presents(ui: &mut Ui, cadre: Rect, moi: &[u8; 32], gens: &[Autre<'_>]) -> Option<usize> {
    let grille = Grille::pour(cadre);
    let lignes = grille.entieres(cadre);
    let places = places(grille.colonnes, lignes);
    let trop = gens.len() > places.len();
    let montres = if trop { places.len().saturating_sub(1) } else { gens.len() };
    let reste = format!("{} more", gens.len() - montres);
    let mut signes = vec![centre(&grille, lignes, moi)];
    signes.extend(gens.iter().zip(&places).take(montres).map(|(autre, place)| Signe { place: *place, cle: autre.cle.as_ref(), niveau: 1.0, nom: autre.nom, ouvre: true, usurpe: autre.usurpe }));
    if let (true, Some(derniere)) = (trop, places.last()) {
        signes.push(Signe { place: *derniere, cle: None, niveau: 0.0, nom: &reste, ouvre: false, usurpe: false });
    }
    let onde = Onde { centre: (grille.colonnes / 2, lignes / 2 - 1), force: 0.5 };
    peindre(ui, cadre, &grille, &signes, &[onde]).map(|rang| rang - 1)
}

/// Toi, et des places à prendre.
pub fn places_libres(ui: &mut Ui, cadre: Rect, moi: &[u8; 32]) {
    let grille = Grille::pour(cadre);
    let lignes = grille.entieres(cadre);
    let libres = places(grille.colonnes, lignes).into_iter().map(|place| Signe { place, cle: None, niveau: 0.0, nom: "", ouvre: false, usurpe: false });
    let signes: Vec<_> = std::iter::once(centre(&grille, lignes, moi)).chain(libres).collect();
    peindre(ui, cadre, &grille, &signes, &[]);
}

/// Toi et une seule autre personne, ou sa place.
pub fn a_deux(ui: &mut Ui, cadre: Rect, moi: &[u8; 32], autre: Autre<'_>, ondes: bool) {
    let grille = Grille::pour(cadre);
    let milieu = grille.colonnes / 2;
    let y = (grille.entieres(cadre) / 2 - 4).max(1);
    let ecart = 16.min(milieu - 7).max(4);
    let place = |cote: i64| (milieu + cote * ecart - 2, y);
    let signes = [
        Signe { place: place(-1), cle: Some(moi), niveau: 1.0, nom: "Me", ouvre: false, usurpe: false },
        Signe { place: place(1), cle: autre.cle.as_ref(), niveau: if autre.la { 1.0 } else { 0.25 }, nom: autre.nom, ouvre: false, usurpe: autre.usurpe },
    ];
    let cotes: &[i64] = if !ondes { &[] } else if autre.la { &[-1, 1] } else { &[-1] };
    let ondes: Vec<_> = cotes.iter().map(|cote| Onde { centre: (place(*cote).0 + 2, y + 2), force: 0.75 }).collect();
    peindre(ui, cadre, &grille, &signes, &ondes);
}

fn centre<'a>(grille: &Grille, lignes: i64, moi: &'a [u8; 32]) -> Signe<'a> {
    Signe { place: (grille.colonnes / 2 - 2, lignes / 2 - 3), cle: Some(moi), niveau: 1.0, nom: "Me", ouvre: false, usurpe: false }
}

/// De la plus proche à la plus lointaine, sur deux hauteurs pour ne pas faire une rangée.
fn places(colonnes: i64, lignes: i64) -> Vec<(i64, i64)> {
    const ECARTS: [(i64, bool); 12] = [(13, false), (-13, true), (-25, false), (25, true), (36, false), (-36, true), (13, true), (-13, false), (-25, true), (25, false), (36, true), (-36, false)];
    let (milieu, haut, bas) = (colonnes / 2, (lignes / 2 - 9).max(1), (lignes - 8).min(lignes / 2 + 2));
    // Trop bas pour deux hauteurs : tout le monde sur la rangée de « Me ».
    let (haut, bas) = if bas > haut { (haut, bas) } else { (lignes / 2 - 3, lignes / 2 - 3) };
    // Les six dernières sont au-dessus ou en dessous des premières : sans assez de hauteur, les noms passeraient sous les signes.
    let combien = if bas - haut > SIGNE + 4 { ECARTS.len() } else { ECARTS.len() / 2 };
    let tient = |ecart: i64| milieu + ecart - 5 >= 0 && milieu + ecart + 5 < colonnes;
    ECARTS.iter().take(combien).filter(|(ecart, _)| tient(*ecart)).map(|(ecart, en_bas)| (milieu + ecart - 2, if *en_bas { bas } else { haut })).collect()
}

fn peindre(ui: &mut Ui, cadre: Rect, grille: &Grille, signes: &[Signe<'_>], ondes: &[Onde]) -> Option<usize> {
    let Grille { pas, colonnes, lignes } = *grille;
    // Trop bas pour un signe entier.
    let signes = if grille.entieres(cadre) < SIGNE + 2 { &[] } else { signes };
    let nommes = lignes >= LARGEUR_NOM;
    let mut cases: Vec<Case> = (0..colonnes * lignes).map(|_| Case::Libre).collect();
    let mut poser = |x: i64, y: i64, case: Case| {
        if (0..colonnes).contains(&x) && (0..lignes).contains(&y) {
            cases[(y * colonnes + x) as usize] = case;
        }
    };
    let mut ouvert = None;
    for (rang, signe) in signes.iter().enumerate() {
        let (x, y) = signe.place;
        for j in -1..=SIGNE {
            for i in -1..=SIGNE {
                let dedans = (0..SIGNE).contains(&i) && (0..SIGNE).contains(&j);
                let niveau = match signe.cle {
                    Some(cle) if dedans && allume_empreinte(cle, i as usize, j as usize) => signe.niveau,
                    None if !dedans => 0.3,
                    _ => 0.0,
                };
                poser(x + i, y + j, Case::Fixe(niveau));
            }
        }
        if !nommes || signe.nom.is_empty() {
            continue;
        }
        let coin = cadre.min + vec2((x - 3) as f32, (y - 1) as f32) * pas;
        let zone = Rect::from_min_size(coin, vec2(LARGEUR_NOM as f32 * pas, 7.0 * pas + HAUTEUR_NOM));
        let mut encre = if signe.usurpe { ROUGE } else { GRIS };
        if signe.ouvre {
            let reponse = ui.interact(zone, ui.scope_id().with(("signe", rang)), Sense::click());
            let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
            ui.painter().rect_stroke(zone, 0.0, trait_net(ui.ctx(), NOIR.lerp_to_gamma(BLANC, survol)), StrokeKind::Inside);
            reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Open {}{}", signe.nom, if signe.usurpe { ", different address" } else { "" })));
            encre = if signe.usurpe { ROUGE } else { BLANC };
            if reponse.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                ouvert = Some(rang);
            }
        }
        let nom = ecrire_ligne(ui, pos2(zone.center().x, zone.bottom() - HAUTEUR_NOM / 2.0), Align2::CENTER_CENTER, signe.nom, mono(12.0), encre, zone.width() - 4.0);
        let moitie = ((nom.width() + 8.0) / pas / 2.0 - 0.5).ceil() as i64;
        for j in 0..(HAUTEUR_NOM / pas).ceil() as i64 {
            for i in -moitie..=moitie {
                poser(x + 2 + i, y + 6 + j, Case::Cachee);
            }
        }
    }

    let (anime, attentif) = (ui.style().animation_time > 0.0, ui.input(|i| i.focused));
    let age = depuis(ui.ctx(), Id::unique("ecran").with((ui.scope_id(), cadre.width() as i64)));
    if anime && (age < REVEIL || attentif && !ondes.is_empty()) {
        ui.ctx().request_repaint_after_secs(1.0 / IMAGES_PAR_SECONDE);
    }
    let phase = if anime { age * 2.2 } else { 2.0 };
    let peintre = ui.painter().with_clip_rect(cadre.intersect(ui.clip_rect()));
    for (rang, case) in cases.iter().enumerate() {
        let (x, y) = (rang as i64 % colonnes, rang as i64 / colonnes);
        let niveau = match case {
            Case::Cachee => continue,
            _ if anime && age / REVEIL < hasard_case(x, y, 0) => 0.0,
            Case::Fixe(niveau) => *niveau,
            Case::Libre => ondes.iter().map(|onde| onde.niveau(x, y, colonnes, phase)).fold(0.0, f32::max),
        };
        point(&peintre, cadre.min + vec2(x as f32 + 0.5, y as f32 + 0.5) * pas, pas, niveau, BLANC);
    }
    ouvert
}

impl Onde {
    fn niveau(&self, x: i64, y: i64, colonnes: i64, phase: f32) -> f32 {
        let (dx, dy) = ((x - self.centre.0) as f32, (y - self.centre.1) as f32);
        let distance = egui::vec2(dx, dy).length();
        (distance * 0.42 - phase).sin().max(0.0).powi(5) * (1.0 - distance / (colonnes as f32 * 0.5)).max(0.0) * self.force
    }
}
