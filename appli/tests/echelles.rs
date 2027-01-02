//! Windows affiche souvent à 100, 125 ou 150 % : un trait ou un cadre y tombe facilement entre deux pixels, ce qu'un écran
//! Retina cache. Ces tests mesurent le dessin et les clics au pixel près. La barre de fenêtre n'existe pas sur Mac : pour la
//! tester aussi, ajouter `--features barre-integree`.

use std::cell::Cell;
use std::rc::Rc;

use aparte::ui::theme::{self, Bouton, Champ, Genre, NOIR, icone};
use eframe::egui::{Event, Id, Modifiers, PointerButton, Rect, Ui, UiBuilder, pos2, vec2};
use egui_kittest::Harness;
use image::{Rgba, RgbaImage};

const ECHELLES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];
/// Une mise en page centrée pose rarement un bouton sur un pixel entier.
const DECALAGES: [f32; 4] = [0.0, 0.3, 0.5, 0.7];
const FOND: Rgba<u8> = Rgba([0, 0, 0, 255]);

fn banc(echelle: f32, taille: (f32, f32), animer: bool, mut contenu: impl FnMut(&mut Ui) + 'static) -> Harness<'static> {
    let mut banc = Harness::builder()
        .with_size(vec2(taille.0, taille.1))
        .with_pixels_per_point(echelle)
        .with_step_dt(1.0 / 60.0)
        .with_render_cursor(false)
        .allow_missing_glyphs()
        .with_context_setup(theme::installer)
        .wgpu()
        .build_ui(move |ui| {
            theme::reduire_animations(ui.ctx(), !animer);
            ui.painter().rect_filled(ui.ctx().viewport_rect(), 0.0, NOIR);
            contenu(ui);
        });
    banc.run_steps(6);
    banc
}

fn poser<R>(ui: &mut Ui, decalage: f32, contenu: impl FnOnce(&mut Ui) -> R) -> R {
    let place = Rect::from_min_size(pos2(20.0 + decalage, 20.0 + decalage), vec2(200.0, 60.0));
    ui.scope_builder(UiBuilder::new().max_rect(place), contenu).inner
}

/// La souris de Windows donne toujours un pixel entier.
fn souris(banc: &mut Harness, (x, y): (u32, u32), presser: Option<bool>) {
    let pos = pos2(x as f32, y as f32) / banc.ctx.pixels_per_point();
    banc.event(Event::PointerMoved(pos));
    if let Some(pressed) = presser {
        banc.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    }
    banc.run_steps(3);
}

fn cliquer(banc: &mut Harness, pixel: (u32, u32)) {
    souris(banc, pixel, Some(true));
    souris(banc, pixel, Some(false));
    // Assez longtemps pour que le clic suivant ne compte pas comme un double-clic.
    banc.run_steps(30);
}

/// Les bords extérieurs de ce qui est peint : gauche, haut, droite, bas, compris.
fn cadre(image: &RgbaImage) -> [u32; 4] {
    image.enumerate_pixels().filter(|(.., p)| **p != FOND).fold([u32::MAX, u32::MAX, 0, 0], |[g, h, d, b], (x, y, _)| [g.min(x), h.min(y), d.max(x), b.max(y)])
}

/// L'épaisseur du contour sur chaque bord. Un pixel d'une autre teinte que le bord est une bavure.
fn epaisseurs(image: &RgbaImage, [gauche, haut, droite, bas]: [u32; 4]) -> [usize; 4] {
    let compter = |pixels: &mut dyn Iterator<Item = (u32, u32)>| {
        let teintes: Vec<_> = pixels.map(|(x, y)| *image.get_pixel(x, y)).take_while(|p| *p != FOND).collect();
        assert!(teintes.iter().all(|t| *t == teintes[0]), "contour flou : {teintes:?}");
        teintes.len()
    };
    // Près d'un coin : le texte n'y est pas.
    let (x, y) = (gauche + 6, haut + 6);
    [
        compter(&mut (gauche..=droite).map(|x| (x, y))),
        compter(&mut (haut..=bas).map(|y| (x, y))),
        compter(&mut (gauche..=droite).rev().map(|x| (x, y))),
        compter(&mut (haut..=bas).rev().map(|y| (x, y))),
    ]
}

fn bouton(sorte: usize) -> Bouton<'static> {
    match sorte {
        0 => Bouton::new("Send", Genre::Principal),
        1 => Bouton::new("Copy", Genre::Discret).encadre(),
        2 => Bouton::new("Burn", Genre::Danger).encadre(),
        _ => Bouton::new("Image", Genre::Discret).icone_seule(icone::image()),
    }
}

fn partout(mut essai: impl FnMut(f32, f32)) {
    for echelle in ECHELLES {
        for decalage in DECALAGES {
            println!("échelle {echelle}, décalage {decalage}");
            essai(echelle, decalage);
        }
    }
}

#[test]
fn les_contours_font_un_nombre_entier_de_pixels() {
    partout(|echelle, decalage| {
        for sorte in [1, 2] {
            let mut banc = banc(echelle, (240.0, 90.0), false, move |ui| drop(poser(ui, decalage, |ui| bouton(sorte).montrer(ui))));
            let image = banc.render().unwrap();
            assert_eq!(epaisseurs(&image, cadre(&image)), [echelle as usize; 4]);
        }
    });
}

#[test]
fn a_l_appui_le_cadre_se_resserre_autour_d_un_contenu_immobile() {
    partout(|echelle, decalage| {
        for sorte in 0..4 {
            let mut banc = banc(echelle, (240.0, 90.0), false, move |ui| drop(poser(ui, decalage, |ui| bouton(sorte).montrer(ui))));
            let milieu = ((40.0 * echelle) as u32, (40.0 * echelle) as u32);
            souris(&mut banc, milieu, None);
            let survol = banc.render().unwrap();
            souris(&mut banc, milieu, Some(true));
            let appui = banc.render().unwrap();
            souris(&mut banc, milieu, Some(false));
            assert_eq!(banc.render().unwrap(), survol, "le bouton relâché ne retrouve pas sa place");

            let (avant, pendant) = (cadre(&survol), cadre(&appui));
            let recul = echelle as u32;
            assert_eq!(pendant, [avant[0] + recul, avant[1] + recul, avant[2] - recul, avant[3] - recul], "bouton {sorte} : les quatre bords ne bougent pas pareil");
            let marge = 2 * recul;
            for y in avant[1] + marge..=avant[3] - marge {
                for x in avant[0] + marge..=avant[2] - marge {
                    assert_eq!(survol.get_pixel(x, y), appui.get_pixel(x, y), "bouton {sorte} : le contenu a bougé en {x}, {y}");
                }
            }
        }
    });
}

/// L'icône s'inverse là où la sélection passe, et seulement là : elle virait au noir sur noir dès le début du survol.
#[test]
fn l_icone_reste_visible_pendant_que_la_selection_glisse() {
    for echelle in ECHELLES {
        let mut banc = banc(echelle, (100.0, 90.0), true, |ui| drop(poser(ui, 0.0, |ui| bouton(3).montrer(ui))));
        let eclat = |image: &RgbaImage| {
            let (debut, haut) = ((37.0 * echelle) as u32, (20.0 * echelle) as u32);
            image.enumerate_pixels().filter(|(x, y, _)| *x >= debut && *y >= haut).map(|(.., p)| p.0[0]).max().unwrap()
        };
        let repos = eclat(&banc.render().unwrap());
        banc.event(Event::PointerMoved(pos2(30.0, 30.0)));
        banc.step();
        let image = banc.render().unwrap();
        assert_ne!(*image.get_pixel((21.0 * echelle) as u32, (21.0 * echelle) as u32), FOND, "la sélection n'est pas partie");
        assert_eq!(eclat(&image), repos);
    }
}

/// Clique sur le premier et le dernier pixel peint de chaque bord, puis juste à côté. `essai` dit si le clic a compté.
fn verifier_les_bords(banc: &mut Harness, [gauche, haut, droite, bas]: [u32; 4], mut essai: impl FnMut(&mut Harness) -> bool) {
    let (x, y) = ((gauche + droite) / 2, (haut + bas) / 2);
    for (pixel, attendu) in [
        ((gauche, y), true),
        ((droite, y), true),
        ((x, haut), true),
        ((x, bas), true),
        ((gauche - 1, y), false),
        ((droite + 2, y), false),
        ((x, haut - 1), false),
        ((x, bas + 2), false),
    ] {
        cliquer(banc, pixel);
        assert_eq!(essai(banc), attendu, "clic en {pixel:?}, dessin de {:?} à {:?}", (gauche, haut), (droite, bas));
    }
}

#[test]
fn on_clique_exactement_sur_ce_qui_est_dessine() {
    partout(|echelle, decalage| {
        for sorte in 0..4 {
            let clics = Rc::new(Cell::new(0));
            let compteur = clics.clone();
            let mut banc = banc(echelle, (240.0, 90.0), false, move |ui| {
                if poser(ui, decalage, |ui| bouton(sorte).montrer(ui)).clicked() {
                    compteur.set(compteur.get() + 1);
                }
            });
            // Un bouton discret n'a pas de fond au repos.
            souris(&mut banc, ((40.0 * echelle) as u32, (40.0 * echelle) as u32), None);
            let dessin = cadre(&banc.render().unwrap());
            verifier_les_bords(&mut banc, dessin, |_| clics.take() == 1);
        }

        for allume in [0.0, 1.0] {
            let mut banc_interrupteur = banc(echelle, (240.0, 90.0), false, move |ui| {
                poser(ui, decalage, |ui| theme::interrupteur(ui, ui.max_rect().min, allume, false));
            });
            let image = banc_interrupteur.render().unwrap();
            let rail = cadre(&image);
            assert_eq!([rail[2] - rail[0] + 1, rail[3] - rail[1] + 1], [40.0, 20.0].map(|cote| (cote * echelle).round() as u32), "l'interrupteur change de taille");
            if allume == 0.0 {
                let bords = epaisseurs(&image, rail);
                assert!(bords.iter().all(|bord| *bord == bords[0]), "contour inégal : {bords:?}");
            }
        }

        let mut texte = String::new();
        let champ = Rc::new(Cell::new(None::<Id>));
        let trouve = champ.clone();
        let mut banc_champ = banc(echelle, (240.0, 90.0), false, move |ui| {
            let reponse = poser(ui, decalage, |ui| Champ { libelle: "Name", ..Default::default() }.montrer(ui, &mut texte));
            trouve.set(Some(reponse.id));
        });
        let [gauche, _, droite, bas] = cadre(&banc_champ.render().unwrap());
        let epaisseur = (0..6).take_while(|i| *banc_champ.render().unwrap().get_pixel(gauche, bas - i) != FOND).count();
        assert_eq!(epaisseur, echelle as usize, "le trait du champ bave");
        for (pixel, attendu) in [((gauche + 1, bas - 4), true), ((droite, bas - 4), true), (((gauche + droite) / 2, bas + 3), false)] {
            cliquer(&mut banc_champ, pixel);
            assert_eq!(banc_champ.ctx.memory(|m| m.focused()) == champ.get(), attendu, "clic en {pixel:?}");
            banc_champ.ctx.memory_mut(|m| m.stop_text_input());
        }
    });
}

#[cfg(any(not(target_os = "macos"), feature = "barre-integree"))]
mod barre_integree {
    use aparte::ui::barre;
    use eframe::egui::viewport::ResizeDirection as Sens;
    use eframe::egui::{Pos2, Role, ViewportCommand as Ordre, ViewportId};
    use egui_kittest::kittest::Queryable;

    use super::*;

    const TAILLE: (f32, f32) = (400.0, 300.0);
    const BOUTONS: [(&str, Ordre); 3] = [("Close aparte", Ordre::Close), ("Maximize", Ordre::Maximized(true)), ("Minimize", Ordre::Minimized(true))];

    fn fenetre(echelle: f32, agrandie: bool) -> Harness<'static> {
        let mut banc = banc(echelle, TAILLE, false, |ui| barre::montrer(ui.ctx()));
        banc.input_mut().viewports.get_mut(&ViewportId::ROOT).unwrap().maximized = Some(agrandie);
        banc.run_steps(3);
        banc
    }

    fn evenement(banc: &mut Harness, evenement: Event) -> Vec<Ordre> {
        banc.event(evenement);
        banc.step();
        banc.output().viewport_output[&ViewportId::ROOT].commands.clone()
    }

    /// Ce que la fenêtre demande au système pendant un clic.
    fn ordres(banc: &mut Harness, pos: Pos2) -> Vec<Ordre> {
        let clic = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let recus = [Event::PointerMoved(pos), clic(true), clic(false)].into_iter().flat_map(|e| evenement(banc, e)).collect();
        banc.run_steps(30);
        recus
    }

    #[test]
    fn le_contour_et_les_signes_sont_nets() {
        for echelle in ECHELLES {
            let mut banc = fenetre(echelle, false);
            let image = banc.render().unwrap();
            let cachee = u32::from(cfg!(windows));
            let dessin = cadre(&image);
            assert_eq!(dessin, [0, 0, image.width() - 1, image.height() - 1 - cachee]);
            assert_eq!(epaisseurs(&image, dessin), [echelle as usize; 4]);

            // Hors des diagonales de la croix, un signe n'a que deux teintes : la sienne et le fond.
            for agrandie in [false, true] {
                let image = { let mut banc = fenetre(echelle, agrandie); banc.render().unwrap() };
                for (rang, teintes_max) in [(1.0, 2), (2.0, 2)] {
                    let droite = ((TAILLE.0 - rang * 46.0 - 4.0) * echelle) as u32;
                    let mut teintes: Vec<_> = (droite - (38.0 * echelle) as u32..droite).flat_map(|x| (4 * echelle as u32..(30.0 * echelle) as u32).map(move |y| (x, y))).map(|(x, y)| image.get_pixel(x, y).0).collect();
                    teintes.sort();
                    teintes.dedup();
                    assert_eq!(teintes.len(), teintes_max, "signe {rang} flou à {echelle} : {teintes:?}");
                }
            }
        }
    }

    /// Deux tours : un premier clic sur la barre la faisait passer devant les bords, et le haut ne s'attrapait plus.
    #[test]
    fn les_bords_et_les_boutons_se_partagent_la_fenetre() {
        for echelle in ECHELLES {
            let mut banc = fenetre(echelle, false);
            let (largeur, hauteur) = ((TAILLE.0 * echelle) as u32 - 1, (TAILLE.1 * echelle) as u32 - 1);
            let (milieu, cote) = (largeur / 3, hauteur / 2);
            let pixel = |x: u32, y: u32| pos2(x as f32, y as f32) / echelle;
            for _ in 0..2 {
                for (pos, sens) in [
                    (pixel(milieu, 0), Sens::North),
                    (pixel(milieu, hauteur), Sens::South),
                    (pixel(0, cote), Sens::West),
                    (pixel(largeur, cote), Sens::East),
                    (pixel(0, 0), Sens::NorthWest),
                    (pixel(largeur, 0), Sens::NorthEast),
                    (pixel(0, hauteur), Sens::SouthWest),
                    (pixel(largeur, hauteur), Sens::SouthEast),
                ] {
                    assert_eq!(ordres(&mut banc, pos), [Ordre::BeginResize(sens)], "bord en {pos:?} à {echelle}");
                }
                let bas = (barre::HAUTEUR * echelle) as u32;
                for (rang, (nom, ordre)) in BOUTONS.iter().enumerate() {
                    let bord_droit = largeur - (rang as f32 * 46.0 * echelle).round() as u32;
                    let bord_gauche = largeur + 2 - ((rang + 1) as f32 * 46.0 * echelle).round() as u32;
                    // Le coin de la fenêtre reste à la fenêtre.
                    let haut = if rang == 0 { (6.0 * echelle) as u32 } else { 0 };
                    for (x, y) in [(bord_gauche, haut), (bord_droit, haut), (bord_gauche, bas - 1), (bord_droit, bas - 1)] {
                        assert_eq!(ordres(&mut banc, pixel(x, y)), [ordre.clone()], "{nom} en {x}, {y} à {echelle}");
                    }
                }
                let dessous = pixel(largeur - (20.0 * echelle) as u32, bas + 1);
                assert_eq!(ordres(&mut banc, dessous), [], "un clic sous la barre ne doit rien fermer");
            }
        }
    }

    #[test]
    fn agrandie_la_fenetre_se_restaure_et_ses_bords_ne_s_attrapent_plus() {
        let mut banc = fenetre(1.25, true);
        assert!(banc.query_by_label("Maximize").is_none());
        for nom in ["Minimize", "Restore", "Close aparte"] {
            banc.get_by_role_and_label(Role::Button, nom);
        }
        let restaurer = banc.get_by_label("Restore").rect().center();
        assert_eq!(ordres(&mut banc, restaurer), [Ordre::Maximized(false)]);
        // Lancée dans le coin de l'écran, la souris ferme la fenêtre.
        assert_eq!(ordres(&mut banc, pos2(TAILLE.0 - 0.8, 0.0)), [Ordre::Close]);
        assert_eq!(ordres(&mut banc, pos2(0.0, 150.0)), []);
    }

    #[test]
    fn la_barre_se_double_clique_et_se_tire() {
        for agrandie in [false, true] {
            let mut banc = fenetre(1.5, agrandie);
            let pos = pos2(120.0, 20.0);
            let clic = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            let mut recus = evenement(&mut banc, Event::PointerMoved(pos));
            for pressed in [true, false, true, false] {
                recus.extend(evenement(&mut banc, clic(pos, pressed)));
            }
            assert_eq!(recus, [Ordre::Maximized(!agrandie)]);

            banc.run_steps(30);
            let mut recus = evenement(&mut banc, clic(pos, true));
            recus.extend(evenement(&mut banc, Event::PointerMoved(pos + vec2(30.0, 10.0))));
            assert_eq!(recus, [Ordre::StartDrag]);
        }
    }
}

/// Une icône pixel ne supporte pas le lissage : ses cases deviendraient grises sur les bords.
#[test]
fn icones_nettes_a_toutes_les_echelles() {
    let icones = [icone::cloche, icone::cadenas, icone::reglages, icone::verifie, icone::bruler, icone::inviter, icone::envoyer, icone::cle];
    for echelle in ECHELLES {
        for decalage in DECALAGES {
            let mut banc = banc(echelle, (320.0, 110.0), false, move |ui| {
                for (rang, icone) in icones.iter().enumerate() {
                    for (ligne, taille) in [theme::PETITE_ICONE, theme::ICONE, 2.0 * theme::ICONE].into_iter().enumerate() {
                        let centre = pos2(24.0 + 38.0 * rang as f32 + decalage, [12.0, 36.0, 80.0][ligne] + decalage);
                        if ligne < 2 || rang % 2 == 0 {
                            theme::peindre_icone(ui, icone(), centre, taille, theme::BLANC);
                        }
                    }
                }
            });
            let image = banc.render().unwrap();
            let blanc = Rgba([theme::BLANC.r(), theme::BLANC.g(), theme::BLANC.b(), 255]);
            let flous = image.pixels().filter(|p| **p != FOND && **p != blanc).count();
            if let (Ok(dossier), true) = (std::env::var("APARTE_APERCUS"), decalage == 0.3) {
                image.save(format!("{dossier}/icones-{echelle}.png")).unwrap();
            }
            assert_eq!(flous, 0, "pixels gris à {echelle} avec un décalage de {decalage}");
            assert!(image.pixels().any(|p| *p == blanc));
        }
    }
}
