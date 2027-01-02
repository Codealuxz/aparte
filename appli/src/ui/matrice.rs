//! L'écran à points : le nom en grand, les empreintes en petit, et les octets chiffrés tels qu'ils arrivent.

use std::sync::Arc;

use eframe::egui::{Color32, Galley, Painter, Pos2, Rect, Ui, pos2, vec2};

use super::theme::{BLANC, ETEINT, ROUGE};

/// Six lettres de 5 points de large, séparées par une colonne vide.
const NOM: [&[u8; 35]; 9] = [
    b"                         #         ",
    b"                         #         ",
    b" ###  # ##   ###  # ##  ####   ### ",
    b"    # ##  #     # ##  #  #    #   #",
    b" #### #   #  #### #      #    #####",
    b"#   # ##  # #   # #      #    #    ",
    b" #### # ##   #### #       ##   ### ",
    b"      #                            ",
    b"      #                            ",
];
const COLONNES: usize = 35;
const RANGEES: usize = 9;
const MARGE: usize = 3;
const IMAGES_PAR_SECONDE: f32 = 24.0;
const DUREE_ONDE: f32 = 1.1;
const DUREE_REVEIL: f32 = 0.9;

/// Brassage rapide, purement décoratif. Ne sert jamais à protéger quoi que ce soit.
pub fn brasser(graine: u64) -> u8 {
    let mut x = graine.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (x >> 56) as u8
}

fn hasard_case(x: i64, y: i64, tour: u64) -> f32 {
    f32::from(brasser((x as u64).wrapping_mul(73_856_093) ^ (y as u64).wrapping_mul(19_349_663) ^ tour.wrapping_mul(83_492_791))) / 255.0
}

/// Bruit continu entre 0 et 1, pour des nappes qui dérivent au lieu de points qui clignotent.
fn nappe(x: f32, y: f32) -> f32 {
    let (cx, cy) = (x.floor(), y.floor());
    let doux = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (doux(x - cx), doux(y - cy));
    let coin = |dx: i64, dy: i64| hasard_case(cx as i64 + dx, cy as i64 + dy, 7);
    let haut = coin(0, 0) + (coin(1, 0) - coin(0, 0)) * fx;
    let bas = coin(0, 1) + (coin(1, 1) - coin(0, 1)) * fx;
    haut + (bas - haut) * fy
}

#[derive(Clone, Copy, PartialEq)]
pub enum Activite {
    Calme,
    /// Calcul en cours : les lettres se défont.
    Calcul,
}

pub struct Matrice {
    naissance: Option<f64>,
    ondes: Vec<(f64, Pos2)>,
    touches: u64,
}

impl Default for Matrice {
    fn default() -> Self {
        Self { naissance: None, ondes: Vec::new(), touches: 0 }
    }
}

impl Matrice {
    /// Une touche a été frappée : une onde part d'un point du nom, sans rapport avec la touche.
    pub fn frapper(&mut self, maintenant: f64) {
        self.touches += 1;
        let au_hasard = |sel: u64| f32::from(brasser(self.touches * 977 + sel)) / 255.0;
        self.ondes.push((maintenant, pos2(au_hasard(1), 0.25 + 0.5 * au_hasard(2))));
    }

    /// Bord gauche du nom quand l'écran occupe toute la largeur : le texte en dessous s'aligne dessus.
    pub fn bord(largeur: f32) -> f32 {
        let echelle = Self::echelle(largeur);
        largeur / (COLONNES * echelle + 2 * MARGE) as f32 * MARGE as f32
    }

    fn echelle(largeur: f32) -> usize {
        ((largeur / 300.0).round() as usize).max(2)
    }

    pub fn peindre(&mut self, ui: &Ui, cadre: Rect, activite: Activite, refus: f32) {
        let (temps, pointeur, attentif) = ui.input(|i| (i.time, i.pointer.hover_pos(), i.focused));
        let anime = ui.style().animation_time > 0.0;
        let naissance = *self.naissance.get_or_insert(temps);
        self.ondes.retain(|(debut, _)| ((temps - debut) as f32) < DUREE_ONDE);
        if anime && (attentif || activite == Activite::Calcul) {
            ui.ctx().request_repaint_after_secs(1.0 / IMAGES_PAR_SECONDE);
        }
        let t = if anime { (temps - naissance) as f32 } else { DUREE_REVEIL };
        let image = (t * 12.0) as u64;

        let echelle = Self::echelle(cadre.width());
        let colonnes = COLONNES * echelle + 2 * MARGE;
        let pas = cadre.width() / colonnes as f32;
        let lignes = (cadre.height() / pas) as usize;
        let haut = (lignes as i64 - (RANGEES * echelle) as i64) / 2;
        let couleur = BLANC.lerp_to_gamma(ROUGE, (refus * 2.0).min(1.0));
        let peintre = ui.painter().with_clip_rect(cadre.intersect(ui.clip_rect()));

        for l in 0..lignes {
            // Un refus décale des lignes entières, comme une image mal synchronisée.
            let decalage = if refus > 0.0 && brasser(l as u64 / 2 + image * 31) > 130 {
                ((f32::from(brasser(l as u64 / 2 + image * 57)) / 255.0 - 0.5) * 14.0 * refus) as i64
            } else {
                0
            };
            for c in 0..colonnes {
                let centre = cadre.min + vec2((c as f32 + 0.5) * pas, (l as f32 + 0.5) * pas);
                let (x, y) = (c as i64 - MARGE as i64 - decalage, l as i64 - haut);
                let dans_nom = x >= 0 && y >= 0 && {
                    let (colonne, rangee) = (x as usize / echelle, y as usize / echelle);
                    colonne < COLONNES && rangee < RANGEES && NOM[rangee][colonne] == b'#'
                };
                let tirage = hasard_case(c as i64, l as i64, 0);
                let mut niveau = if dans_nom {
                    0.9 + 0.1 * ((c as f32 + l as f32) * 0.16 - t * 1.5).sin()
                } else {
                    let brume = nappe(c as f32 * 0.085 - t * 0.10, l as f32 * 0.15 + t * 0.05);
                    ((brume - 0.52) * 1.3).clamp(0.0, 0.26)
                };
                if activite == Activite::Calcul {
                    let vif = hasard_case(c as i64, l as i64, image + 1);
                    niveau = if dans_nom { if vif > 0.5 { vif } else { 0.08 } } else if vif > 0.9 { 0.5 } else { niveau };
                }
                if t < DUREE_REVEIL && t / DUREE_REVEIL < tirage {
                    niveau = 0.0;
                }
                if anime {
                    for (debut, source) in &self.ondes {
                        let age = (temps - debut) as f32 / DUREE_ONDE;
                        let depart = cadre.min + cadre.size() * source.to_vec2();
                        let ecart = (centre.distance(depart) - age * cadre.width() * 0.55).abs() / pas;
                        niveau += (1.0 - ecart / 2.5).max(0.0) * (1.0 - age) * 0.5;
                    }
                }
                if let Some(pointeur) = pointeur {
                    niveau += (1.0 - centre.distance(pointeur) / (pas * 7.0)).max(0.0) * 0.55;
                }
                point(&peintre, centre, pas, niveau, couleur);
            }
        }
    }
}

/// Un salon vide émet en attendant une réponse. Au centre, l'empreinte de la clé.
pub fn peindre_attente(ui: &Ui, cadre: Rect, cle: &[u8; 32]) {
    const PAS: f32 = 9.0;
    let (temps, attentif) = ui.input(|i| (i.time as f32, i.focused));
    let anime = ui.style().animation_time > 0.0;
    if anime && attentif {
        ui.ctx().request_repaint_after_secs(1.0 / IMAGES_PAR_SECONDE);
    }
    let colonnes = (cadre.width() / PAS) as i64;
    let lignes = (cadre.height() / PAS) as i64;
    let (cx, cy) = (colonnes / 2, lignes / 2);
    let phase = if anime { temps * 2.2 } else { 2.0 };
    for l in 0..lignes {
        for c in 0..colonnes {
            let (x, y) = (c - cx, l - cy);
            let distance = ((x * x + y * y) as f32).sqrt();
            let niveau = if x.abs() <= 2 && y.abs() <= 2 {
                if allume_empreinte(cle, (x + 2) as usize, (y + 2) as usize) { 1.0 } else { 0.0 }
            } else if distance < 5.0 {
                0.0
            } else {
                let crete = (distance * 0.42 - phase).sin().max(0.0).powi(5);
                crete * (1.0 - distance / (colonnes as f32 * 0.5)).max(0.0) * 0.75
            };
            point(ui.painter(), cadre.min + vec2((c as f32 + 0.5) * PAS, (l as f32 + 0.5) * PAS), PAS, niveau, BLANC);
        }
    }
}

fn point(peintre: &Painter, centre: Pos2, pas: f32, niveau: f32, couleur: Color32) {
    let palier = (niveau.clamp(0.0, 1.0) * 8.0).round() / 8.0;
    peintre.circle_filled(centre, pas * (0.25 + 0.12 * palier), ETEINT.lerp_to_gamma(couleur, palier));
}

/// Le nom en petit, pour la barre du haut.
pub fn peindre_nom(peintre: &Painter, origine: Pos2, pas: f32) {
    for (l, rangee) in NOM.iter().enumerate() {
        for (c, _) in rangee.iter().enumerate().filter(|(_, octet)| **octet == b'#') {
            peintre.rect_filled(Rect::from_min_size(origine + vec2(c as f32, l as f32) * pas, vec2(pas, pas) * 0.84), 0.0, BLANC);
        }
    }
}
pub const TAILLE_NOM: (f32, f32) = (COLONNES as f32, RANGEES as f32);

/// Chaque clé dessine son propre signe de 5 × 5 points, symétrique : on reconnaît quelqu'un d'un coup d'œil.
/// Ce n'est qu'un repère, la preuve reste l'empreinte écrite.
fn allume_empreinte(cle: &[u8; 32], colonne: usize, rangee: usize) -> bool {
    let case = rangee * 3 + colonne.min(4 - colonne);
    brasser(u64::from(cle[case]) * 65_537 + u64::from(cle[31 - case]) * 257 + case as u64) > 118
}

pub fn peindre_empreinte(peintre: &Painter, origine: Pos2, cote: f32, cle: &[u8; 32], couleur: Color32) {
    let pas = cote / 5.0;
    for rangee in 0..5 {
        for colonne in 0..5 {
            let teinte = if allume_empreinte(cle, colonne, rangee) { couleur } else { ETEINT };
            peintre.circle_filled(origine + vec2(colonne as f32 + 0.5, rangee as f32 + 0.5) * pas, pas * 0.4, teinte);
        }
    }
}

/// Un octet, une case de 2 × 4 points : chaque bit à 1 est allumé.
pub fn peindre_octet(peintre: &Painter, centre: Pos2, taille: f32, octet: u8, couleur: Color32) {
    let pas = taille / 4.0;
    for bit in (0..8).filter(|bit| octet >> bit & 1 == 1) {
        let decalage = vec2((bit % 2) as f32 - 0.5, (bit / 2) as f32 - 1.5) * pas;
        peintre.circle_filled(centre + decalage, pas * 0.33, couleur);
    }
}

const ATTENTE: &[u8] = b"\x5a\xc3\x96\x3c\xe1\x78\x2d\xb4\x6b\x1e\xd2";

/// Peint le message en partie déchiffré : `part` va de 0 (les vrais octets reçus) à 1 (en clair).
/// La mise en page est celle du texte final, donc rien ne bouge pendant le passage.
pub fn peindre_message(peintre: &Painter, origine: Pos2, galley: &Arc<Galley>, chiffre: &[u8], part: f32, clair: Color32, voile: Color32) {
    if part >= 1.0 {
        peintre.galley(origine, galley.clone(), clair);
        return;
    }
    // Pas encore parti, un message n'a pas d'octets chiffrés, mais doit disparaître de l'écran comme les autres.
    let chiffre = if chiffre.is_empty() { ATTENTE } else { chiffre };
    const PAS: f32 = 8.0;
    let total: usize = galley.rows.iter().map(|ligne| ligne.row.glyphs.len()).sum();
    let lisibles = (part.max(0.0) * total as f32) as usize;
    let (mut rang, mut octets) = (0, 0);
    for ligne in &galley.rows {
        let cadre = ligne.rect().translate(origine.to_vec2());
        let glyphes = &ligne.row.glyphs;
        let clairs = lisibles.saturating_sub(rang).min(glyphes.len());
        let frontiere = glyphes.get(clairs).map_or(cadre.right() + 2.0, |g| cadre.left() + g.pos.x);
        if clairs > 0 {
            let visible = Rect::from_min_max(cadre.min - vec2(2.0, 0.0), pos2(frontiere, cadre.bottom()));
            peintre.with_clip_rect(visible.intersect(peintre.clip_rect())).galley(origine, galley.clone(), clair);
        }
        let places = (cadre.width() / PAS).round().max(1.0) as usize;
        if clairs < glyphes.len() && peintre.clip_rect().intersects(cadre) {
            let premiere = ((frontiere - cadre.left()) / PAS).ceil() as usize;
            for i in premiere..places {
                let centre = pos2(cadre.left() + (i as f32 + 0.5) * PAS, cadre.center().y);
                peindre_octet(peintre, centre, 15.0, chiffre[(octets + i) % chiffre.len()], voile);
            }
        }
        octets += places;
        rang += glyphes.len();
    }
}

/// Un message couvert par des octets, lisible seulement autour de la souris. Toute la zone est couverte, quelle que soit
/// la longueur du texte : on ne devine pas un « oui » à sa taille.
pub fn peindre_couvert(peintre: &Painter, zone: Rect, galley: &Galley, chiffre: &[u8], loupe: Option<(Pos2, f32)>, clair: Color32, voile: Color32) {
    const PAS: f32 = 8.0;
    const INTERLIGNE: f32 = 19.0;
    let lueur = |place: Pos2| {
        let Some((centre, rayon)) = loupe.filter(|(_, rayon)| *rayon > 0.0) else { return 0.0 };
        let t = ((rayon - place.distance(centre)) / (rayon * 0.45)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let chiffre = if chiffre.is_empty() { ATTENTE } else { chiffre };
    let (colonnes, rangees) = ((zone.width() / PAS) as usize, (zone.height() / INTERLIGNE).round() as usize);
    for rang in 0..colonnes * rangees {
        let centre = zone.min + vec2(((rang % colonnes) as f32 + 0.5) * PAS, ((rang / colonnes) as f32 + 0.5) * INTERLIGNE);
        let eclaire = lueur(centre);
        if eclaire < 1.0 {
            peindre_octet(peintre, centre, 15.0, chiffre[rang % chiffre.len()], voile.gamma_multiply((1.0 - eclaire).powi(2)));
        }
    }
    if loupe.is_none_or(|(_, rayon)| rayon <= 0.0) {
        return;
    }
    // Chaque coin de lettre prend la lumière de sa distance à la souris.
    let mut eclaire = galley.clone();
    for ligne in &mut eclaire.rows {
        let origine = zone.min + ligne.pos.to_vec2();
        for sommet in &mut Arc::make_mut(&mut ligne.row).visuals.mesh.vertices {
            sommet.color = clair.gamma_multiply(lueur(origine + sommet.pos.to_vec2()));
        }
    }
    peintre.galley(zone.min, Arc::new(eclaire), clair);
}
