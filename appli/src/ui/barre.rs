//! La barre de la fenêtre. Celle de Windows et de Linux ferait un cadre clair autour d'une appli noire : aparte dessine donc
//! la sienne, avec les mêmes boutons au même endroit. Le Mac garde ses trois boutons, posés sur l'appli.

use eframe::egui::{self, Area, CursorIcon, Order, Rect, Response, Role, Sense, StrokeKind, Ui, ViewportCommand, WidgetInfo, pos2, vec2};
use eframe::egui::emath::GuiRounding;
use eframe::egui::viewport::ResizeDirection;

use super::theme::*;

pub const INTEGREE: bool = cfg!(any(not(target_os = "macos"), feature = "barre-integree"));
/// La place que les boutons prennent en haut de chaque écran.
pub const HAUTEUR: f32 = if INTEGREE { 32.0 } else { 22.0 };

const LARGEUR_BOUTON: f32 = 46.0;
const BORD: f32 = 5.0;
const COIN: f32 = 12.0;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Reduire,
    Agrandir,
    Fermer,
}

pub fn montrer(ctx: &egui::Context) {
    let (agrandie, plein_ecran) = ctx.input(|i| (i.viewport().maximized == Some(true), i.viewport().fullscreen == Some(true)));
    if !INTEGREE || plein_ecran {
        return;
    }
    let ecran = ctx.viewport_rect();
    poser(ctx, "barre", Order::Tooltip, ecran.with_max_y(ecran.top() + HAUTEUR), |ui, rect| {
        deplacer_fenetre(ui, rect);
        // De gauche à droite : sur le pixel que deux voisins partagent, egui donne le clic au dernier, qui est aussi celui qu'on y voit.
        for (reste, action) in [(2.0, Action::Reduire), (1.0, Action::Agrandir), (0.0, Action::Fermer)] {
            let droite = rect.right() - reste * LARGEUR_BOUTON;
            let place = Rect::from_min_max(pos2(droite - LARGEUR_BOUTON, rect.top()), pos2(droite, rect.bottom())).round_to_pixels(ui.pixels_per_point());
            if bouton(ui, place, action, agrandie).clicked() {
                ctx.send_viewport_cmd(match action {
                    Action::Reduire => ViewportCommand::Minimized(true),
                    Action::Agrandir => ViewportCommand::Maximized(!agrandie),
                    Action::Fermer => ViewportCommand::Close,
                });
            }
        }
    });
    if !agrandie {
        // Pour garder l'ombre de Windows, winit descend le dessin d'un pixel : sa dernière rangée sort de la fenêtre.
        let cachee = if cfg!(windows) { 1.0 / ctx.pixels_per_point() } else { 0.0 };
        let peintre = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, egui::Id::unique("contour")));
        peintre.rect_stroke(ecran.with_max_y(ecran.bottom() - cachee), 0.0, trait_net(ctx, TRAIT), StrokeKind::Inside);
        redimensionner(ctx, ecran);
    }
}

/// Au-dessus de tout, même d'un panneau ouvert : la fenêtre doit toujours pouvoir se fermer et se déplacer.
fn poser(ctx: &egui::Context, nom: &str, ordre: Order, rect: Rect, contenu: impl FnOnce(&mut Ui, Rect)) {
    Area::new(egui::Id::unique("fenetre").with(nom)).order(ordre).fixed_pos(rect.min).constrain(false).show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
        contenu(ui, rect);
    });
}

fn bouton(ui: &Ui, place: Rect, action: Action, agrandie: bool) -> Response {
    let nom = match action {
        Action::Reduire => "Minimize",
        Action::Agrandir if agrandie => "Restore",
        Action::Agrandir => "Maximize",
        Action::Fermer => "Close aparte",
    };
    let reponse = ui.interact(place, ui.scope_id().with(action as u8), Sense::click());
    reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, nom));
    let survol = adoucir(ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered()));
    let (fond, encre) = if action == Action::Fermer { (ROUGE, NOIR) } else { (TRAIT, BLANC) };
    let fond = NOIR.lerp_to_gamma(fond, survol);
    ui.painter().rect_filled(place, 0.0, fond);
    let trait_fin = trait_net(ui.ctx(), GRIS.lerp_to_gamma(encre, survol));
    let cote = pixels_entiers(ui.ctx(), 10.0);
    let signe = Rect::from_min_size((place.center() - vec2(cote, cote) / 2.0).round_to_pixels(ui.pixels_per_point()), vec2(cote, cote));
    match action {
        Action::Reduire => drop(ui.painter().hline(signe.x_range(), signe.center().y, trait_fin)),
        Action::Agrandir if agrandie => {
            let ecart = vec2(pixels_entiers(ui.ctx(), 2.0), 0.0);
            let taille = signe.size() - vec2(ecart.x, ecart.x);
            ui.painter().rect_stroke(Rect::from_min_size(signe.min + ecart, taille), 0.0, trait_fin, StrokeKind::Inside);
            ui.painter().rect(Rect::from_min_size(signe.min + ecart.yx(), taille), 0.0, fond, trait_fin, StrokeKind::Inside);
        }
        Action::Agrandir => drop(ui.painter().rect_stroke(signe, 0.0, trait_fin, StrokeKind::Inside)),
        Action::Fermer => {
            // En escalier, comme les icônes : une vraie diagonale serait lissée, donc floue à côté d'elles.
            let case = vec2(trait_fin.width, trait_fin.width);
            let marches = (cote / case.x).round() as usize;
            for marche in 0..marches {
                let (x, y) = (marche as f32 * case.x, (marches - 1 - marche) as f32 * case.x);
                for y in [x, y] {
                    ui.painter().rect_filled(Rect::from_min_size(signe.min + vec2(x, y), case), 0.0, trait_fin.color);
                }
            }
        }
    }
    reponse
}

/// Sans cadre du système, les bords ne s'attrapent plus : ces huit zones invisibles les remplacent. Elles ont leur propre
/// étage : sur celui de la barre, le premier clic faisait passer la barre devant, et le haut ne s'attrapait plus.
fn redimensionner(ctx: &egui::Context, ecran: Rect) {
    let Rect { min, max } = ecran;
    let zone = |x: (f32, f32), y: (f32, f32)| Rect::from_min_max(pos2(x.0, y.0), pos2(x.1, y.1));
    let (gauche, milieu, droite) = ((min.x, min.x + COIN), (min.x + COIN, max.x - COIN), (max.x - COIN, max.x));
    let (haut, centre, bas) = ((min.y, min.y + COIN), (min.y + COIN, max.y - COIN), (max.y - COIN, max.y));
    // Les trois boutons gardent toute leur surface, sauf le coin de la fenêtre.
    let (haut_libre, droite_libre) = ((min.x + COIN, max.x - 3.0 * LARGEUR_BOUTON), (min.y + HAUTEUR, max.y - COIN));
    let (bord_gauche, bord_droit) = ((min.x, min.x + BORD), (max.x - BORD, max.x));
    let (bord_haut, bord_bas) = ((min.y, min.y + BORD), (max.y - BORD, max.y));
    use {CursorIcon as C, ResizeDirection as R};
    for (nom, rect, sens, curseur) in [
        ("haut", zone(haut_libre, bord_haut), R::North, C::ResizeVertical),
        ("bas", zone(milieu, bord_bas), R::South, C::ResizeVertical),
        ("gauche", zone(bord_gauche, centre), R::West, C::ResizeHorizontal),
        ("droite", zone(bord_droit, droite_libre), R::East, C::ResizeHorizontal),
        ("haut-gauche", zone(gauche, haut), R::NorthWest, C::ResizeNwSe),
        // Plus petit : ce coin est aussi celui du bouton qui ferme.
        ("haut-droite", zone(bord_droit, bord_haut), R::NorthEast, C::ResizeNeSw),
        ("bas-gauche", zone(gauche, bas), R::SouthWest, C::ResizeNeSw),
        ("bas-droite", zone(droite, bas), R::SouthEast, C::ResizeNwSe),
    ] {
        poser(ctx, nom, Order::Debug, rect, |ui, rect| {
            let prise = ui.interact(rect, ui.scope_id().with("prise"), Sense::drag()).on_hover_cursor(curseur);
            if prise.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(sens));
            }
        });
    }
}

/// Permet d'attraper la fenêtre par cette zone. Un double-clic l'agrandit, comme sur une barre du système.
pub fn deplacer_fenetre(ui: &Ui, zone: Rect) {
    let prise = ui.interact(zone, ui.scope_id().with("deplacer"), if INTEGREE { Sense::click_and_drag() } else { Sense::drag() });
    if prise.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    } else if INTEGREE && prise.double_clicked() {
        let agrandie = ui.input(|i| i.viewport().maximized == Some(true));
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!agrandie));
    }
}
