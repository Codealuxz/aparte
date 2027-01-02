//! Le feu en gros pixels : sous la souris sur « Burn », puis sur toute la conversation qu'on brûle.
//!
//! Chaque case passe sa chaleur à celle du dessus en en perdant un peu au hasard, et sa couleur dit combien il lui en reste.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Mesh, Pos2, Rect, Ui, pos2, vec2};

use super::matrice::{brasser, peindre_octet};
use super::theme::*;

const CHAUD: u8 = 36;
/// Des paliers nets, jamais un fondu. Le rouge du milieu est celui de l'appli.
const BRAISES: [Color32; 7] = [
    Color32::from_rgb(0x2E, 0x10, 0x0A),
    Color32::from_rgb(0x74, 0x20, 0x10),
    Color32::from_rgb(0xC2, 0x38, 0x1C),
    ROUGE,
    Color32::from_rgb(0xFF, 0x94, 0x33),
    Color32::from_rgb(0xFF, 0xCF, 0x4A),
    BLANC,
];
const PAS: f64 = 1.0 / 30.0;
/// Une image en retard ne rattrape pas plus que ça : mieux vaut un feu qui ralentit qu'une fenêtre qui se fige.
const RATTRAPAGE: u32 = 4;

struct Feu {
    colonnes: usize,
    lignes: usize,
    chaleur: Vec<u8>,
    dernier: f64,
    alea: u32,
}

impl Default for Feu {
    fn default() -> Self {
        Self { colonnes: 0, lignes: 0, chaleur: Vec::new(), dernier: 0.0, alea: 0x9E37_79B9 }
    }
}

impl Feu {
    fn ajuster(&mut self, colonnes: usize, lignes: usize) {
        if (self.colonnes, self.lignes) != (colonnes, lignes) {
            (self.colonnes, self.lignes) = (colonnes, lignes);
            self.chaleur = vec![0; colonnes * lignes];
        }
    }

    fn hasard(&mut self, max: usize) -> usize {
        self.alea ^= self.alea << 13;
        self.alea ^= self.alea >> 17;
        self.alea ^= self.alea << 5;
        self.alea as usize % max.max(1)
    }

    /// Combien de pas faire pour suivre l'heure.
    fn retard(&mut self, temps: f64) -> u32 {
        let pas = ((temps - self.dernier) / PAS).floor().max(0.0);
        if pas > f64::from(RATTRAPAGE) {
            self.dernier = temps;
            return RATTRAPAGE;
        }
        self.dernier += pas * PAS;
        pas as u32
    }

    /// Nourrit le feu par sa dernière ligne, colonne par colonne, ou la laisse s'éteindre.
    fn allumer(&mut self, allumee: impl Fn(usize) -> bool) {
        let debut = (self.lignes - 1) * self.colonnes;
        for colonne in 0..self.colonnes {
            self.chaleur[debut + colonne] = if allumee(colonne) { CHAUD - self.hasard(6) as u8 } else { 0 };
        }
    }

    /// Un pas vers le haut. `perte` donne ce qu'une case perd en moyenne, d'après sa ligne et sa colonne.
    fn monter(&mut self, perte: impl Fn(usize, usize) -> f32) {
        const PRECISION: usize = 1024;
        for ligne in 1..self.lignes {
            for colonne in 0..self.colonnes {
                let chaleur = self.chaleur[ligne * self.colonnes + colonne];
                if chaleur == 0 {
                    self.chaleur[(ligne - 1) * self.colonnes + colonne] = 0;
                    continue;
                }
                let [a, b] = [(); 2].map(|()| self.hasard(PRECISION) as f32 / PRECISION as f32);
                let (ecart, froid) = (self.hasard(3), perte(ligne, colonne) * 2.0 * a + b);
                let vers = (colonne + ecart).saturating_sub(1).min(self.colonnes - 1);
                self.chaleur[(ligne - 1) * self.colonnes + vers] = chaleur.saturating_sub(froid as u8);
            }
        }
    }

    fn eteint(&self) -> bool {
        self.chaleur.iter().all(|chaleur| *chaleur < 3)
    }

    fn peindre(&self, peintre: &egui::Painter, rect: Rect) {
        let case = vec2(rect.width() / self.colonnes as f32, rect.height() / self.lignes as f32);
        let palier = |chaleur: u8| if chaleur < 3 { None } else { Some((usize::from(chaleur) * BRAISES.len() / (usize::from(CHAUD) + 1)).min(BRAISES.len() - 1)) };
        let mut braises = Mesh::default();
        for (ligne, rangee) in self.chaleur.chunks_exact(self.colonnes).enumerate() {
            let mut debut = 0;
            // Les voisines de la même couleur font un seul rectangle : dix fois moins à dessiner.
            for suite in rangee.chunk_by(|a, b| palier(*a) == palier(*b)) {
                let fin = debut + suite.len();
                if let Some(rang) = palier(suite[0]) {
                    let coin = rect.min + vec2(debut as f32 * case.x, ligne as f32 * case.y);
                    braises.add_colored_rect(Rect::from_min_max(coin, rect.min + vec2(fin as f32 * case.x, (ligne + 1) as f32 * case.y)), BRAISES[rang]);
                }
                debut = fin;
            }
        }
        peintre.add(braises);
    }
}

/// Met le feu à un bouton tant que la souris est dessus, puis le laisse mourir. Renvoie vrai si ça brûle encore.
pub fn embraser(ui: &Ui, id: egui::Id, bouton: Rect, allume: bool) -> bool {
    const LANGUES: usize = 8;
    let case = pixels_entiers(ui.ctx(), 2.5);
    let feu: Option<Arc<Mutex<Feu>>> = ui.data(|memoire| memoire.get_temp(id));
    let feu = match (feu, allume) {
        (Some(feu), _) => feu,
        (None, true) => {
            let feu = Arc::new(Mutex::new(Feu { dernier: ui.input(|i| i.time) - PAS, ..Default::default() }));
            ui.data_mut(|memoire| memoire.insert_temp(id, feu.clone()));
            feu
        }
        (None, false) => return false,
    };
    let Ok(mut feu) = feu.lock() else { return false };
    let corps = (bouton.height() / case).ceil() as usize;
    feu.ajuster((bouton.width() / case).ceil() as usize, corps + LANGUES);
    let temps = ui.input(|i| i.time);
    for _ in 0..feu.retard(temps) {
        feu.allumer(|_| allume);
        // Le bouton entier doit rester assez clair pour son texte : le feu ne faiblit qu'au-dessus de lui.
        feu.monter(|ligne, colonne| if !allume { 4.5 } else if ligne > LANGUES { 1.0 } else { 4.0 * langue(colonne as f32 * 2.0, temps as f32) });
    }
    let dehors = Rect::from_min_max(pos2(bouton.left(), bouton.top() - LANGUES as f32 * case), bouton.max);
    // Les flammes sortent du bouton, donc de la place que son panneau lui laisse.
    feu.peindre(&ui.ctx().layer_painter(ui.layer_id()), dehors);
    let fini = !allume && feu.eteint();
    drop(feu);
    if fini {
        ui.data_mut(|memoire| memoire.remove::<Arc<Mutex<Feu>>>(id));
    } else {
        ui.ctx().request_repaint_after(Duration::from_secs_f64(PAS));
    }
    !fini
}

/// La place d'une ligne de texte dans la conversation : de quoi la brûler sans garder un mot de ce qu'elle disait.
#[derive(Clone, Copy)]
pub struct Trace {
    pub place: Pos2,
    pub largeur: f32,
}

/// La conversation qui part en feu. Les messages sont déjà effacés : il ne brûle que des octets tirés au hasard.
pub struct Brasier {
    feu: Feu,
    /// Les cases par où les flammes sont déjà passées : il n'y reste rien à lire.
    brulees: Vec<bool>,
    traces: Vec<Trace>,
    demande: Instant,
    debut: Option<f64>,
}

impl Brasier {
    const CASE: f32 = 6.0;
    /// Le temps que les flammes mettent pour atteindre le haut, quelle que soit la taille de la fenêtre.
    const MONTEE: f32 = 0.9;
    const PLEIN: f32 = 1.5;
    const FIN: f32 = 2.9;

    pub fn new(traces: Vec<Trace>) -> Self {
        Self { feu: Feu::default(), brulees: Vec::new(), traces, demande: Instant::now(), debut: None }
    }

    /// Renvoie à quel point ce qui reste de la conversation se voit, ou rien quand tout est éteint.
    pub fn peindre(&mut self, ui: &Ui, rect: Rect) -> Option<f32> {
        let temps = ui.input(|i| i.time);
        // Brûlée pendant qu'un autre groupe était à l'écran : trop tard pour le spectacle.
        if self.debut.is_none() && self.demande.elapsed() > Duration::from_secs(1) {
            return None;
        }
        let debut = *self.debut.get_or_insert_with(|| {
            self.feu.dernier = temps - PAS;
            temps
        });
        let age = (temps - debut) as f32;
        if age >= Self::FIN {
            return None;
        }
        let case = pixels_entiers(ui.ctx(), Self::CASE);
        let (colonnes, lignes) = ((rect.width() / case).ceil().max(1.0) as usize, (rect.height() / case).ceil().max(2.0) as usize);
        self.feu.ajuster(colonnes, lignes);
        self.brulees.resize(colonnes * lignes, false);

        // De quoi arriver en haut encore rouge.
        let perte = f32::from(CHAUD) * 0.6 / lignes as f32;
        let par_pas = (lignes as f32 * PAS as f32 / Self::MONTEE).ceil().max(1.0) as u32;
        for _ in 0..self.feu.retard(temps) * par_pas {
            // Les langues les plus faibles meurent les premières.
            self.feu.allumer(|colonne| age < Self::PLEIN + 0.45 * (1.0 - langue(colonne as f32, age) / 2.0));
            self.feu.monter(|_, colonne| perte * langue(colonne as f32, age));
            for (brulee, chaleur) in self.brulees.iter_mut().zip(&self.feu.chaleur) {
                *brulee |= *chaleur > 0;
            }
        }
        let peintre = ui.ctx().layer_painter(ui.layer_id()).with_clip_rect(rect);
        self.peindre_restes(&peintre, rect, case, (temps * 12.0) as u64, age > Self::PLEIN);
        self.feu.peindre(&peintre, Rect::from_min_size(pos2(rect.left(), rect.bottom() - lignes as f32 * case), vec2(colonnes as f32, lignes as f32) * case));
        ui.ctx().request_repaint();
        Some(((age - Self::PLEIN) / (Self::FIN - Self::PLEIN) * 1.5 - 0.5).clamp(0.0, 1.0))
    }

    /// Ce que les flammes n'ont pas encore atteint, et qui rougit à leur approche.
    fn peindre_restes(&self, peintre: &egui::Painter, rect: Rect, case: f32, tour: u64, fini: bool) {
        const CHASSE: f32 = 8.4;
        const APPROCHE: usize = 4;
        let haut = rect.bottom() - self.feu.lignes as f32 * case;
        for (rang, trace) in self.traces.iter().enumerate() {
            let ligne = ((trace.place.y - haut) / case).max(0.0) as usize;
            for octet in 0..(trace.largeur / CHASSE) as usize {
                let centre = trace.place + vec2((octet as f32 + 0.5) * CHASSE, 0.0);
                let colonne = ((centre.x - rect.left()) / case).max(0.0) as usize;
                let touchee = |ligne: usize| fini || colonne < self.feu.colonnes && self.brulees.get(ligne * self.feu.colonnes + colonne).copied().unwrap_or(true);
                if touchee(ligne) {
                    continue;
                }
                let graine = (rang * 131 + octet) as u64;
                peindre_octet(peintre, centre, 14.0, brasser(graine * 7919 + tour * 31 + graine % 5), if touchee(ligne + APPROCHE) { BRAISES[4] } else { GRIS });
            }
        }
    }
}

/// Des langues de feu : selon sa colonne et l'instant, une flamme faiblit deux fois plus vite ou deux fois moins vite.
fn langue(colonne: f32, temps: f32) -> f32 {
    let onde = (colonne * 0.19 + temps * 3.1).sin() + (colonne * 0.083 - temps * 2.3).sin() + 0.6 * (colonne * 0.41 + temps * 5.7).sin();
    1.1 + onde * 0.33
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feu(colonnes: usize, lignes: usize) -> Feu {
        let mut feu = Feu::default();
        feu.ajuster(colonnes, lignes);
        feu
    }

    #[test]
    fn le_feu_monte_faiblit_et_s_eteint() {
        let mut feu = feu(20, 30);
        for _ in 0..60 {
            feu.allumer(|_| true);
            feu.monter(|_, _| 2.0);
        }
        let moyenne = |feu: &Feu, ligne: usize| feu.chaleur[ligne * 20..(ligne + 1) * 20].iter().map(|c| u32::from(*c)).sum::<u32>() / 20;
        assert!(moyenne(&feu, 28) > moyenne(&feu, 20) && moyenne(&feu, 20) > moyenne(&feu, 8));
        for _ in 0..40 {
            feu.allumer(|_| false);
            feu.monter(|_, _| 2.0);
        }
        assert!(feu.eteint());
    }

    #[test]
    fn une_longue_absence_ne_se_rattrape_pas() {
        let mut feu = feu(4, 4);
        assert_eq!(feu.retard(3600.0), RATTRAPAGE);
        assert_eq!(feu.retard(3600.0), 0);
        assert_eq!(feu.retard(3600.0 + PAS * 2.5), 2);
        assert_eq!(feu.retard(0.0), 0);
    }
}
