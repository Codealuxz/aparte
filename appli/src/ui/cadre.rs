//! Ce que les trois onglets partagent : la colonne de gauche, les barres d'onglets, et les fenêtres par-dessus.

use eframe::egui::emath::GuiRounding;
use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, Frame, Id, ImageSource, Layout, Margin, Modal, Panel, Pos2, Rangef, Rect, RichText, Role, ScrollArea, Sense, Ui,
    WidgetInfo, pos2, vec2,
};

use super::accueil::CREUX;
use super::billet::BORD;
use super::matrice::{peindre_empreinte, peindre_signe};
use super::theme::*;

pub const LARGEUR_COTE: f32 = 224.0;
pub const LARGEUR_DEUX_COLONNES: f32 = 760.0;
/// La barre du haut, sans celle de la fenêtre.
pub const HAUTEUR_BARRE: f32 = 56.0;
pub const HAUTEUR_BANDEAU: f32 = 46.0;
const HAUTEUR_ENTETE: f32 = 56.0;
/// Sous cette largeur, un bouton n'a plus la place de son libellé.
pub const LARGEUR_ETROITE: f32 = 520.0;

pub fn sans_trait(panneau: Panel) -> Panel {
    panneau.resizable(false).show_separator_line(false).frame(Frame::NONE)
}

/// La colonne de gauche. Chaque onglet y range de quoi naviguer.
pub fn colonne<R>(ui: &mut Ui, contenu: impl FnOnce(&mut Ui) -> R) -> R {
    let montrer = |ui: &mut Ui| {
        ui.painter().vline(ui.max_rect().right() - 0.5, ui.max_rect().y_range(), trait_net(ui.ctx(), TRAIT));
        ui.spacing_mut().item_spacing.y = 0.0;
        contenu(ui)
    };
    sans_trait(Panel::left("cote").exact_size(LARGEUR_COTE)).show(ui, montrer).inner
}

/// La ligne sous la barre du haut : tout ce que la colonne dirait, quand elle n'a pas la place.
pub fn bandeau<R>(ui: &mut Ui, contenu: impl FnOnce(&mut Ui) -> R) -> R {
    let montrer = |ui: &mut Ui| {
        ui.painter().hline(ui.max_rect().x_range(), ui.max_rect().bottom() - 0.5, trait_net(ui.ctx(), TRAIT));
        contenu(ui)
    };
    sans_trait(Panel::top("bandeau").exact_size(HAUTEUR_BANDEAU)).show(ui, montrer).inner
}

/// La marge de gauche d'une page, selon sa largeur.
pub fn bord(largeur: f32) -> f32 {
    if largeur < LARGEUR_ETROITE { 14.0 } else { 22.0 }
}

/// Le titre de la page et ses boutons. Le contenu reçoit la place entre les deux marges.
pub fn entete<R>(ui: &mut Ui, contenu: impl FnOnce(&mut Ui, Rect) -> R) -> R {
    let montrer = |ui: &mut Ui| {
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, trait_net(ui.ctx(), TRAIT));
        let place = Rect::from_min_max(pos2(rect.left() + bord(rect.width()), rect.top()), pos2(rect.right() - 12.0, rect.bottom() - 1.0));
        contenu(ui, place)
    };
    sans_trait(Panel::top("entete").exact_size(HAUTEUR_ENTETE)).show(ui, montrer).inner
}

/// Depuis combien de secondes cette chose est à l'écran sans interruption.
pub fn depuis(ctx: &egui::Context, id: Id) -> f32 {
    let (image, temps) = (ctx.cumulative_frame_nr(), ctx.input(|i| i.time));
    ctx.data_mut(|memoire| {
        let vu: &mut (f64, u64) = memoire.get_temp_mut_or_insert_with(id, || (temps, image));
        if image > vu.1 + 1 {
            vu.0 = temps;
        }
        vu.1 = image;
        (temps - vu.0) as f32
    })
}

/// L'apparition de quelque chose, de 0 à 1. Elle se rejoue quand on y revient.
pub fn arrivee(ctx: &egui::Context, id: Id, retard: f32, duree: f32) -> f32 {
    let age = depuis(ctx, id);
    if ctx.global_style().animation_time == 0.0 || age >= retard + duree {
        return 1.0;
    }
    ctx.request_repaint();
    adoucir((age - retard) / duree)
}

/// Une entrée de la colonne. Le petit trait blanc dit laquelle est ouverte.
pub fn ligne_menu(ui: &mut Ui, source: ImageSource<'static>, nom: &str, ouverte: bool, droite: &str) -> bool {
    let (rect, reponse) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
    fond_de_ligne(ui, rect, reponse.id, ouverte, survol);
    let encre = if ouverte { BLANC } else { GRIS.lerp_to_gamma(BLANC, survol) };
    peindre_icone(ui, source, pos2(rect.left() + BORD + ICONE / 2.0 - 2.0, rect.center().y), ICONE, encre);
    let compte = ui.painter().text(pos2(rect.right() - 14.0, rect.center().y), Align2::RIGHT_CENTER, droite, mono(12.5), GRIS);
    let gauche = rect.left() + BORD + ICONE + 8.0;
    ecrire_ligne(ui, pos2(gauche, rect.center().y), Align2::LEFT_CENTER, nom, if ouverte { gras(14.0) } else { mono(14.0) }, encre, compte.left() - gauche - 8.0);
    reponse.widget_info(|| WidgetInfo::selected(Role::Tab, true, ouverte, if droite.is_empty() { nom.to_owned() } else { format!("{nom}, {droite}") }));
    reponse.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

pub fn fond_de_ligne(ui: &Ui, rect: Rect, id: Id, ouverte: bool, survol: f32) {
    // Le dernier point à droite est le filet de la colonne.
    ui.painter().rect_filled(rect.with_max_x(rect.right() - 1.0), 0.0, NOIR.lerp_to_gamma(ETEINT, if ouverte { 1.0 } else { survol }));
    let part = ui.ctx().animate_bool(id.with("ouverte"), ouverte);
    if part > 0.0 {
        ui.painter().rect_filled(Rect::from_center_size(pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, rect.height() * adoucir(part))), 0.0, BLANC);
    }
}

#[derive(Default)]
pub struct Onglet {
    pub nom: String,
    pub icone: Option<ImageSource<'static>>,
    /// Le signe d'une personne, à la place de l'icône.
    pub signe: Option<Signe>,
    pub verifie: bool,
    /// Blanc même quand il n'est pas ouvert.
    pub vif: bool,
    /// Un trait le sépare de celui d'avant.
    pub separe: bool,
    /// Messages en attente, puis pings.
    pub attend: (usize, usize),
    /// Un nombre discret après le nom.
    pub droite: String,
}

#[derive(Clone, Copy)]
pub enum Signe {
    De([u8; 32], Color32),
    /// Personne n'a encore pris la place.
    Libre,
}

impl Signe {
    pub fn peindre(self, ui: &Ui, origine: Pos2, cote: f32) {
        match self {
            Self::De(cle, couleur) => peindre_empreinte(ui.painter(), origine, cote, &cle, couleur),
            Self::Libre => peindre_signe(ui.painter(), origine, cote, |_, _| false, BLANC, CREUX),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Noms {
    Tous,
    Aucun,
    /// Seul l'onglet ouvert dit son nom, les autres gardent leur icône.
    Ouvert,
}

/// Une rangée d'onglets, avec un trait blanc qui glisse sous celui qui est ouvert. Renvoie celui qu'on choisit.
pub fn onglets(ui: &mut Ui, cle: &str, liste: &[Onglet], ouvert: usize, noms: Noms) -> Option<usize> {
    const ECART: f32 = 8.0;
    const SIGNE: f32 = 20.0;
    const BADGE: f32 = PETITE_ICONE + 6.0;
    const SEPARATION: f32 = 17.0;
    const NOM_MAX: f32 = 150.0;
    let hauteur = ui.max_rect().height();
    let marge = if noms == Noms::Tous { 14.0 } else { 12.0 };
    let (mut choisi, mut dessous) = (None, None);
    ui.spacing_mut().item_spacing.x = 0.0;
    for (rang, onglet) in liste.iter().enumerate() {
        let actif = rang == ouvert;
        let nomme = noms == Noms::Tous || noms == Noms::Ouvert && actif;
        let mut nom = egui::text::LayoutJob::simple_singleline(onglet.nom.clone(), if actif || onglet.attend.0 > 0 && cle == "fils" { gras(14.0) } else { mono(14.0) }, BLANC);
        nom.wrap = egui::text::TextWrapping::truncate_at_width(NOM_MAX);
        let galley = ui.painter().layout_job(nom);
        let discret = ui.painter().layout_no_wrap(onglet.droite.clone(), mono(12.5), GRIS);
        let dessin = if onglet.signe.is_some() { SIGNE } else if onglet.icone.is_some() { ICONE } else { 0.0 };
        let place_icone = if dessin > 0.0 && nomme { dessin + ECART } else { dessin };
        let place_nom = if nomme { galley.size().x + if onglet.verifie { BADGE } else { 0.0 } } else { 0.0 };
        let place_discret = if onglet.droite.is_empty() { 0.0 } else { discret.size().x + ECART };
        let largeur = marge * 2.0 + place_icone + place_nom + place_discret + largeur_compte(ui, onglet.attend);
        if onglet.separe {
            let (trait_, _) = ui.allocate_exact_size(vec2(SEPARATION, hauteur), Sense::hover());
            ui.painter().vline(trait_.center().x, trait_.center().y - 9.0..=trait_.center().y + 9.0, trait_net(ui.ctx(), TRAIT));
        }
        let (rect, reponse) = ui.allocate_exact_size(vec2(largeur, hauteur), Sense::click());
        let survol = ui.ctx().animate_bool(reponse.id.with("survol"), reponse.hovered() || reponse.has_focus());
        let encre = if actif || onglet.vif { BLANC } else { GRIS.lerp_to_gamma(BLANC, survol) };
        if let Some(signe) = onglet.signe {
            signe.peindre(ui, pos2(rect.left() + marge, rect.center().y - SIGNE / 2.0), SIGNE);
        } else if let Some(source) = &onglet.icone {
            peindre_icone(ui, source.clone(), pos2(rect.left() + marge + ICONE / 2.0, rect.center().y), ICONE, encre);
        }
        let ecrire = |x: f32, galley: std::sync::Arc<egui::Galley>, encre| {
            let place = pos2(x, rect.center().y - galley.size().y / 2.0).round_to_pixels(ui.pixels_per_point());
            ui.painter().galley_with_override_text_color(place, galley, encre);
        };
        let gauche = rect.left() + marge + place_icone;
        if nomme {
            ecrire(gauche, galley, encre);
            if onglet.verifie {
                peindre_icone(ui, icone::verifie(), pos2(gauche + place_nom - PETITE_ICONE / 2.0, rect.center().y), PETITE_ICONE, encre);
            }
        }
        if !onglet.droite.is_empty() {
            ecrire(gauche + place_nom + ECART, discret, GRIS);
        }
        peindre_compte(ui, pos2(rect.right() - marge, rect.center().y), Align2::RIGHT_CENTER, onglet.attend.0, onglet.attend.1);
        if reponse.has_focus() {
            cerner(ui, rect.shrink2(vec2(4.0, 8.0)));
        }
        let droite = if onglet.droite.is_empty() { String::new() } else { format!(", {}", onglet.droite) };
        let etat = format!("{}{droite}{}", onglet.nom, dire_attente(onglet.attend));
        reponse.widget_info(|| WidgetInfo::selected(Role::Tab, true, actif, &etat));
        if actif {
            dessous = Some(rect);
        }
        let reponse = if nomme { reponse } else { reponse.on_hover_text(onglet.nom.as_str()) };
        if reponse.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            choisi = Some(rang);
        }
    }
    if let Some(rect) = dessous {
        let duree = ui.style().animation_time;
        let id = Id::unique(cle);
        ui.data_mut(|memoire| memoire.insert_temp(id.with("place"), rect.x_range()));
        // Relatif au bord de la rangée : sinon, agrandir la fenêtre ferait glisser le trait.
        let origine = ui.max_rect().left();
        let gauche = ui.ctx().animate_value_with_time(id.with("gauche"), rect.left() - origine + marge, duree) + origine;
        let largeur = ui.ctx().animate_value_with_time(id.with("largeur"), rect.width() - 2.0 * marge, duree);
        let epaisseur = pixels_entiers(ui.ctx(), 2.0);
        ui.painter().rect_filled(Rect::from_min_size(pos2(gauche, rect.bottom() - epaisseur), vec2(largeur, epaisseur)), 0.0, BLANC);
    }
    choisi
}

/// Les entrées de la colonne, à la suite sur une ligne qui défile.
pub fn rangee(ui: &mut Ui, cle: &str, liste: &[Onglet], ouvert: usize) -> Option<usize> {
    let zone = ui.max_rect().with_max_y(ui.max_rect().bottom() - 1.0);
    let id = Id::unique(cle);
    let mut calque = ui.new_child(egui::UiBuilder::new().max_rect(zone).layout(Layout::left_to_right(Align::Center)));
    // La molette d'une souris ne sait que monter et descendre : ici, elle fait avancer la ligne.
    calque.style_mut().always_scroll_the_only_direction = true;
    let defilement = ScrollArea::horizontal().id_salt(cle).auto_shrink(false).scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden);
    let montrer = |ui: &mut Ui| {
        let choisi = onglets(ui, cle, liste, ouvert, Noms::Tous);
        // L'entrée ouverte reste visible, même quand on l'a choisie ailleurs.
        let avant = ui.data_mut(|memoire| std::mem::replace(memoire.get_temp_mut_or_insert_with(id.with("ouvert"), || usize::MAX), ouvert));
        if avant != ouvert
            && let Some(x) = ui.data(|memoire| memoire.get_temp::<Rangef>(id.with("place")))
        {
            // Un bout de la suivante dépasse, pour dire que la ligne continue.
            ui.scroll_to_rect(Rect::from_x_y_ranges(x, zone.y_range()).expand2(vec2(60.0, 0.0)), None);
        }
        choisi
    };
    defilement.show(&mut calque, montrer).inner
}

/// Ce qui attend, en toutes lettres, à la suite d'un nom.
pub fn dire_attente((non_lus, pings): (usize, usize)) -> String {
    match (non_lus, pings) {
        (0, _) => String::new(),
        (n, 0) => format!(", {n} unread"),
        (n, 1) => format!(", {n} unread, 1 ping"),
        (n, p) => format!(", {n} unread, {p} pings"),
    }
}

fn ecrire_compte(non_lus: usize, pings: usize) -> String {
    let ecrire = |n: usize| if n > 99 { "99+".to_owned() } else { n.to_string() };
    if pings > 0 { format!("@{}", ecrire(pings)) } else { ecrire(non_lus) }
}

fn largeur_compte(ui: &Ui, (non_lus, pings): (usize, usize)) -> f32 {
    if non_lus == 0 {
        return 0.0;
    }
    (ui.painter().layout_no_wrap(ecrire_compte(non_lus, pings), gras(11.5), BLANC).size().x + 10.0).max(20.0) + 8.0
}

/// Les messages en attente. Un ping inverse les couleurs, pour se voir sans compter.
pub fn peindre_compte(ui: &Ui, place: Pos2, ancrage: Align2, non_lus: usize, pings: usize) -> Option<Rect> {
    if non_lus == 0 {
        return None;
    }
    let galley = ui.painter().layout_no_wrap(ecrire_compte(non_lus, pings), gras(11.5), BLANC);
    let rect = ancrage.anchor_size(place, vec2((galley.size().x + 10.0).max(20.0), 18.0));
    let (fond, encre) = if pings > 0 { (BLANC, NOIR) } else { (TRAIT, BLANC) };
    ui.painter().rect_filled(rect, 0.0, fond);
    ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, encre);
    Some(rect)
}

/// Une fenêtre par-dessus l'écran. Renvoie ce que dit son contenu, et vrai s'il faut la fermer.
pub fn fenetre<R>(ctx: &egui::Context, id: Id, titre: &str, largeur: f32, contenu: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let ecran = ctx.content_rect().size();
    let largeur = (ecran.x - 72.0).min(largeur);
    let ouverture = arrivee(ctx, id.with("ouverture"), 0.0, DUREE);
    let hauteur_max = ecran.y - 180.0;
    let fenetre = Modal::new(Id::unique("panneau"))
        .backdrop_color(Color32::from_black_alpha(190))
        .frame(Frame::NONE.fill(NOIR).stroke(trait_net(ctx, GRIS)).inner_margin(Margin::same(24)))
        .show(ctx, |ui| {
            ui.set_width(largeur);
            ui.multiply_opacity(ouverture);
            let mut fermer = false;
            ui.allocate_ui_with_layout(vec2(largeur, 36.0), Layout::left_to_right(Align::Center), |ui| {
                // La place du bouton est réservée : un pseudo trop long se coupe au lieu de le pousser dehors.
                ui.allocate_ui_with_layout(vec2(largeur - 42.0, 36.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(titre).font(gras(20.0))).truncate());
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    fermer = Bouton::new("Close", Genre::Discret).icone_seule(icone::fermer()).montrer(ui).clicked();
                });
            });
            ui.add_space(6.0);
            // Sans ce minimum, la zone garderait la hauteur de l'image précédente et cacherait ce qui vient de s'ajouter.
            let dedans = ScrollArea::vertical().max_height(hauteur_max).min_scrolled_height(hauteur_max).auto_shrink([false, true]).show(ui, contenu).inner;
            (dedans, fermer)
        });
    let echap = fenetre.should_close();
    let (dedans, fermer) = fenetre.inner;
    (dedans, fermer || echap)
}
