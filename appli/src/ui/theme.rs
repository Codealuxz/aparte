//! Couleurs, polices et petits composants. Tout est en noir et blanc : le rouge ne sert qu'au danger.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Frame, Image, ImageSource,
    Key, Margin, Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2, ViewportCommand, WidgetInfo, Role, include_image, pos2, vec2,
};
use eframe::egui::emath::GuiRounding;
use eframe::egui::text_edit::{TextEditOutput, TextEditState};

use super::feu::embraser;

pub const NOIR: Color32 = Color32::BLACK;
pub const ETEINT: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1C);
pub const TRAIT: Color32 = Color32::from_rgb(0x33, 0x33, 0x33);
pub const GRIS: Color32 = Color32::from_rgb(0x96, 0x96, 0x96);
/// Ce que l'utilisateur a écrit lui-même : lisible, mais en retrait derrière ce qu'il reçoit.
pub const SIEN: Color32 = Color32::from_rgb(0xB4, 0xB4, 0xB2);
pub const BLANC: Color32 = Color32::from_rgb(0xF5, 0xF5, 0xF2);
pub const ROUGE: Color32 = Color32::from_rgb(0xFF, 0x5A, 0x3C);

pub const DUREE: f32 = 0.16;

pub fn mono(taille: f32) -> FontId {
    FontId::monospace(taille)
}
pub fn gras(taille: f32) -> FontId {
    FontId::new(taille, FontFamily::Name("gras".into()))
}

pub fn installer(ctx: &egui::Context) {
    egui_extras::install_image_loaders(ctx);

    let mut polices = FontDefinitions::default();
    let secours = polices.families[&FontFamily::Proportional].clone();
    let luxz: [(&str, &[FontFamily], &'static [u8]); 2] = [
        ("luxz-mono", &[FontFamily::Monospace, FontFamily::Proportional], include_bytes!("../../ressources/polices/LuxzMono-Regular.otf")),
        ("luxz-mono-gras", &[FontFamily::Name("gras".into())], include_bytes!("../../ressources/polices/LuxzMono-SemiBold.otf")),
    ];
    for (nom, familles, octets) in luxz {
        polices.font_data.insert(nom.to_owned(), Arc::new(FontData::from_static(octets)));
        let mut ordre = vec![nom.to_owned()];
        ordre.extend(secours.iter().cloned());
        for famille in familles {
            polices.families.insert(famille.clone(), ordre.clone());
        }
    }
    ctx.set_fonts(polices);

    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.scroll = egui::style::ScrollStyle::thin();
        style.interaction.selectable_labels = false;
        // Par défaut, un bouton réagit déjà à cinq points de son bord. Le dixième qui reste absorbe les arrondis.
        style.interaction.interact_radius = 0.1;
        let v = &mut style.visuals;
        v.panel_fill = NOIR;
        v.window_fill = NOIR;
        v.window_stroke = Stroke::new(1.0, TRAIT);
        v.window_corner_radius = CornerRadius::ZERO;
        v.menu_corner_radius = CornerRadius::ZERO;
        v.window_shadow = egui::Shadow::NONE;
        v.popup_shadow = egui::Shadow::NONE;
        v.override_text_color = Some(BLANC);
        v.selection.bg_fill = Color32::from_rgb(0x4A, 0x4A, 0x4A);
        v.selection.stroke = Stroke::new(1.0, BLANC);
        v.text_cursor.stroke = Stroke::new(2.0, BLANC);
        v.text_cursor.blink = false;
    });
}

pub fn reduire_animations(ctx: &egui::Context, reduire: bool) {
    ctx.all_styles_mut(|style| style.animation_time = if reduire { 0.0 } else { DUREE });
}

/// Demande au système de masquer la fenêtre dans les captures, les partages d'écran et l'historique visuel de Windows.
pub fn refuser_captures(ctx: &egui::Context, refuser: bool) {
    ctx.send_viewport_cmd(ViewportCommand::ContentProtected(refuser));
}

/// egui garde en clair l'historique d'annulation de chaque champ, même celui d'un mot de passe, et le rend au champ suivant
/// qui porte le même nom : Ctrl+Z sur l'écran verrouillé retapait le code.
pub fn sans_historique(ui: &Ui, mut sortie: TextEditOutput) -> Response {
    let reponse = sortie.response.response;
    sortie.state.clear_undoer();
    sortie.state.store(ui.ctx(), reponse.id);
    reponse
}

pub fn oublier_historique(ctx: &egui::Context, champ: egui::Id) {
    if let Some(mut etat) = TextEditState::load(ctx, champ) {
        etat.clear_undoer();
        etat.store(ctx, champ);
    }
}

pub fn oublier_tous_les_champs(ctx: &egui::Context) {
    ctx.data_mut(|memoire| memoire.remove_by_type::<TextEditState>());
}

/// Fenêtre cachée, egui ne rend la mémoire graphique qu'au dessin suivant : on en demande un tout de suite.
pub fn liberer_images(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
}

/// Décélération naturelle : rapide au départ, douce à l'arrivée.
pub fn adoucir(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// La même longueur en nombre entier de pixels, jamais zéro. À 125 ou 150 %, un trait d'un point couvre un pixel et un bout du
/// suivant : il paraît flou et presque deux fois trop épais.
pub fn pixels_entiers(ctx: &egui::Context, points: f32) -> f32 {
    let echelle = ctx.pixels_per_point();
    (points * echelle + 0.01).floor().max(1.0) / echelle
}

/// Un trait fin, net à toutes les échelles d'affichage.
pub fn trait_net(ctx: &egui::Context, couleur: Color32) -> Stroke {
    Stroke::new(pixels_entiers(ctx, 1.0), couleur)
}

/// Réserve une place calée sur les pixels de l'écran : la zone cliquable est exactement celle qui est dessinée.
fn reserver(ui: &mut Ui, taille: Vec2, sens: Sense) -> (Rect, Response) {
    let echelle = ui.pixels_per_point();
    let (id, libre) = ui.allocate_space(taille);
    let coin = ui.layout().align_size_within_rect(taille, libre).min;
    let place = Rect::from_min_size(coin.round_to_pixels(echelle), taille.round_to_pixels(echelle));
    (place, ui.interact(place, id, sens))
}

/// Centre un contenu sans qu'il tombe entre deux pixels.
fn centrer(ui: &Ui, cadre: Rect, taille: Vec2) -> Rect {
    Rect::from_min_size(cadre.min + ((cadre.size() - taille) / 2.0).round_to_pixels(ui.pixels_per_point()), taille)
}

/// Le cadre gris d'un composant atteint au clavier.
pub fn cerner(ui: &Ui, rect: Rect) {
    ui.painter().rect_stroke(rect.expand(pixels_entiers(ui.ctx(), 3.0)), 0.0, trait_net(ui.ctx(), GRIS), StrokeKind::Inside);
}

macro_rules! icones {
    ($($nom:ident => $fichier:literal),+ $(,)?) => {
        $(pub fn $nom() -> ImageSource<'static> { include_image!(concat!("../../ressources/icones/", $fichier)) })+
    };
}
pub mod icone {
    use super::{ImageSource, include_image};
    icones! {
        cadenas => "lock.svg",
        reglages => "settings.svg",
        inviter => "user-plus.svg",
        alerte => "alert-circle.svg",
        fermer => "x.svg",
        bruler => "flame.svg",
        verifie => "badge-check.svg",
        image => "image.svg",
        dossier => "folder.svg",
        retour => "arrow-left.svg",
        coffre_fort => "archive.svg",
        fichier => "file.svg",
        groupe => "users.svg",
        ajouter => "plus.svg",
        supprimer => "trash.svg",
        repondre => "corner-down-left.svg",
        copier => "copy.svg",
        message => "message.svg",
        utilisateur => "user.svg",
        bouclier => "shield.svg",
        cloche => "bell.svg",
        cle => "key.svg",
        info => "info.svg",
        envoyer => "send.svg",
        telecharger => "download.svg",
        sortir => "logout.svg",
        avancer => "chevron-right.svg",
        valider => "check.svg",
        film => "film.svg",
        musique => "music.svg",
        pdf => "file-text.svg",
        texte => "text.svg",
        colis => "package.svg",
        ecran => "monitor.svg",
        disque => "save.svg",
        appareil => "camera.svg",
        lire => "play.svg",
    }
}

pub fn peindre_icone(ui: &Ui, source: ImageSource<'static>, centre: Pos2, taille: f32, couleur: Color32) {
    Image::new(source).tint(couleur).paint_at(ui, Rect::from_center_size(centre, Vec2::splat(taille)));
}

#[derive(Clone, Copy, PartialEq)]
pub enum Genre {
    Principal,
    Discret,
    Danger,
}

pub struct Bouton<'a> {
    libelle: &'a str,
    icone: Option<ImageSource<'static>>,
    genre: Genre,
    icone_seule: bool,
    encadre: bool,
    large: bool,
    feu: bool,
    retourne: bool,
    actif: bool,
}

impl<'a> Bouton<'a> {
    pub fn new(libelle: &'a str, genre: Genre) -> Self {
        Self { libelle, icone: None, genre, icone_seule: false, encadre: false, large: false, feu: false, retourne: false, actif: true }
    }
    /// Seulement l'icône, le libellé passe en bulle d'aide. Pour les petites fenêtres.
    pub fn icone_seule(mut self, icone: ImageSource<'static>) -> Self {
        self.icone = Some(icone);
        self.icone_seule = true;
        self
    }
    /// Une icône devant le libellé.
    pub fn avec(mut self, icone: ImageSource<'static>) -> Self {
        self.icone = Some(icone);
        self
    }
    /// Toute la largeur de sa colonne.
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }
    /// Contour visible au repos, pour un bouton isolé au milieu d'un texte.
    pub fn encadre(mut self) -> Self {
        self.encadre = true;
        self
    }
    /// Il prend feu sous la souris, au lieu de la sélection qui glisse.
    pub fn en_feu(mut self) -> Self {
        self.feu = true;
        self
    }
    /// L'icône fait demi-tour : une flèche vers la droite en fait une vers la gauche.
    pub fn retourne(mut self) -> Self {
        self.retourne = true;
        self
    }
    pub fn actif(mut self, actif: bool) -> Self {
        self.actif = actif;
        self
    }

    /// Au survol, une sélection glisse de gauche à droite et inverse les couleurs, comme un texte sélectionné.
    pub fn montrer(self, ui: &mut Ui) -> Response {
        const ICONE: f32 = 18.0;
        const ECART: f32 = 8.0;
        let plein = self.genre == Genre::Principal || self.encadre;
        let cote = pixels_entiers(ui.ctx(), ICONE);
        let devant = if self.icone.is_some() && !self.icone_seule { cote + ECART } else { 0.0 };
        let hauteur = if plein { 40.0 } else { 34.0 };
        let galley = ui.painter().layout_no_wrap(self.libelle.to_owned(), if self.genre == Genre::Principal { gras(14.0) } else { mono(14.0) }, BLANC);
        let largeur = match (self.icone_seule, self.large) {
            (true, _) => hauteur,
            (_, true) => ui.available_width(),
            _ => galley.size().x + devant + if plein { 36.0 } else { 20.0 },
        };
        let sens = if self.actif { Sense::click() } else { Sense::hover() };
        let (place, reponse) = reserver(ui, vec2(largeur, hauteur), sens);
        reponse.widget_info(|| WidgetInfo::labeled(Role::Button, self.actif, self.libelle));

        let survol = adoucir(ui.ctx().animate_bool(reponse.id.with("survol"), self.actif && (reponse.hovered() || reponse.has_focus())));
        let appui = ui.ctx().animate_bool_responsive(reponse.id.with("appui"), reponse.is_pointer_button_down_on());
        // À l'appui, le cadre se resserre du même nombre de pixels sur ses quatre bords : le contenu, lui, ne bouge pas.
        let rect = place.shrink((appui * pixels_entiers(ui.ctx(), 1.0)).round_to_pixels(ui.pixels_per_point()));
        let (repos, actif) = match self.genre {
            _ if !self.actif => ((NOIR, GRIS, if plein { TRAIT } else { NOIR }), (NOIR, GRIS, NOIR)),
            Genre::Principal => ((BLANC, NOIR, BLANC), (NOIR, BLANC, BLANC)),
            Genre::Discret => ((NOIR, BLANC, if plein { GRIS } else { NOIR }), (BLANC, NOIR, BLANC)),
            Genre::Danger => ((NOIR, ROUGE, if plein { ROUGE } else { NOIR }), (ROUGE, NOIR, ROUGE)),
        };
        let contenu = |ui: &Ui, encre: Color32| match (&self.icone, self.icone_seule) {
            (Some(source), true) => Image::new(source.clone()).rotate(if self.retourne { std::f32::consts::PI } else { 0.0 }, Vec2::splat(0.5)).tint(encre).paint_at(ui, centrer(ui, place, Vec2::splat(cote))),
            _ => {
                let bloc = centrer(ui, place, galley.size() + vec2(devant, 0.0));
                if let Some(source) = &self.icone {
                    let icone = centrer(ui, Rect::from_min_size(pos2(bloc.left(), place.top()), vec2(cote, place.height())), Vec2::splat(cote));
                    Image::new(source.clone()).tint(encre).paint_at(ui, icone);
                }
                ui.painter().galley_with_override_text_color(bloc.min + vec2(devant, 0.0), galley.clone(), encre);
            }
        };
        let brule = self.feu && ui.style().animation_time > 0.0;
        let selection = Rect::from_min_size(rect.min, vec2(rect.width() * if brule { 0.0 } else { survol }, rect.height()));
        for (zone, (fond, encre, bord)) in [(rect, repos), (selection, actif)] {
            if zone.width() <= 0.0 {
                continue;
            }
            let mut calque = ui.new_child(egui::UiBuilder::new().max_rect(zone));
            calque.set_clip_rect(zone.intersect(ui.clip_rect()));
            calque.painter().rect(rect, 0.0, fond, trait_net(ui.ctx(), bord), StrokeKind::Inside);
            contenu(&calque, encre);
        }
        if brule {
            let allume = self.actif && (reponse.hovered() || reponse.has_focus());
            if embraser(ui, reponse.id.with("feu"), rect, allume) {
                contenu(ui, ROUGE.lerp_to_gamma(NOIR, survol));
            }
        }
        if reponse.has_focus() {
            cerner(ui, place);
        }
        let reponse = if self.icone_seule { reponse.on_hover_text(self.libelle) } else { reponse };
        if self.actif { reponse.on_hover_cursor(CursorIcon::PointingHand) } else { reponse }
    }
}

/// Champ des réglages : libellé au-dessus, et un trait que le curseur éclaire.
pub struct Champ<'a> {
    pub libelle: &'a str,
    pub secret: bool,
    pub lignes: usize,
    pub max: usize,
}

impl Default for Champ<'_> {
    fn default() -> Self {
        Self { libelle: "", secret: false, lignes: 1, max: 128 }
    }
}

impl Champ<'_> {
    pub fn montrer(self, ui: &mut Ui, valeur: &mut String) -> Response {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let etiquette = ui.label(egui::RichText::new(self.libelle).font(mono(13.0)).color(GRIS));
            let champ = if self.lignes > 1 { TextEdit::multiline(valeur) } else { TextEdit::singleline(valeur) };
            let sortie = champ
                .password(self.secret)
                .char_limit(self.max)
                .font(mono(if self.lignes > 1 { 13.0 } else { 15.0 }))
                .frame(Frame::NONE.inner_margin(Margin::symmetric(0, 7)))
                .desired_width(ui.available_width())
                .desired_rows(self.lignes)
                .show(ui);
            let reponse = sans_historique(ui, sortie).labelled_by(etiquette.id);
            souligner(ui.ctx(), ui.painter(), reponse.rect, &reponse, TRAIT);
            reponse
        })
        .inner
    }
}

/// Le trait sous un champ : gris au repos, puis blanc de gauche à droite quand on y écrit.
pub fn souligner(ctx: &egui::Context, peintre: &egui::Painter, rect: Rect, reponse: &Response, repos: Color32) {
    let eclat = adoucir(ctx.animate_bool(reponse.id.with("eclat"), reponse.has_focus()));
    peintre.hline(rect.x_range(), rect.bottom(), trait_net(ctx, repos));
    if eclat > 0.0 {
        peintre.hline(rect.left()..=rect.left() + rect.width() * eclat, rect.bottom(), trait_net(ctx, BLANC));
    }
}

/// Le trait d'un lien se déploie au survol ou au clavier.
pub fn souligner_lien(ui: &Ui, texte: Rect, reponse: &Response, couleur: Color32) {
    let part = adoucir(ui.ctx().animate_bool(reponse.id.with("lien"), reponse.hovered() || reponse.has_focus()));
    if part > 0.0 {
        ui.painter().hline(texte.left()..=texte.left() + texte.width() * part, texte.bottom() + 1.0, trait_net(ui.ctx(), couleur));
    }
}

/// Le rail et son carré, à `t` du chemin entre coupé et allumé.
pub fn interrupteur(ui: &Ui, place: Pos2, t: f32, cible: bool) -> Rect {
    const RAIL: Vec2 = vec2(40.0, 20.0);
    let t = adoucir(t);
    let rail = Rect::from_min_size(place.round_to_pixels(ui.pixels_per_point()), RAIL.round_to_pixels(ui.pixels_per_point()));
    ui.painter().rect(rail, 0.0, NOIR.lerp_to_gamma(BLANC, t), trait_net(ui.ctx(), GRIS.lerp_to_gamma(BLANC, t)), StrokeKind::Inside);
    let curseur = Rect::from_min_size(rail.min + vec2(4.0 + 20.0 * t, 4.0), vec2(12.0, 12.0));
    ui.painter().rect_filled(curseur, 0.0, GRIS.lerp_to_gamma(NOIR, t));
    if cible {
        cerner(ui, rail);
    }
    rail
}

/// Deux choix exclusifs côte à côte. La sélection blanche glisse de l'un à l'autre.
pub fn alternative(ui: &mut Ui, choix: [&str; 2], actif: &mut usize) -> Response {
    const HAUTEUR: f32 = 34.0;
    let id = ui.scope_id().with(choix);
    let galleys = choix.map(|libelle| ui.painter().layout_no_wrap(libelle.to_owned(), mono(14.0), BLANC));
    let case = pixels_entiers(ui.ctx(), (galleys[0].size().x.max(galleys[1].size().x) + 28.0).min(ui.available_width() / 2.0));
    let (rect, _) = reserver(ui, vec2(case * 2.0, HAUTEUR), Sense::hover());
    let zone = |i: usize| Rect::from_min_size(rect.min + vec2(case * i as f32, 0.0), vec2(case, rect.height()));
    let reponses = [0, 1].map(|i| {
        let reponse = ui.interact(zone(i), id.with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if reponse.clicked() {
            *actif = i;
        }
        reponse.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, *actif == i, choix[i]));
        reponse
    });
    let x = ui.ctx().animate_value_with_time(id, case * *actif as f32, ui.style().animation_time);
    let selection = Rect::from_min_size(rect.min + vec2(x, 0.0), vec2(case, rect.height()));
    ui.painter().rect_stroke(rect, 0.0, trait_net(ui.ctx(), TRAIT), StrokeKind::Inside);
    for (clip, fond, encre) in [(rect, None, GRIS), (selection, Some(BLANC), NOIR)] {
        let peintre = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
        if let Some(fond) = fond {
            peintre.rect_filled(selection, 0.0, fond);
        }
        for (i, galley) in galleys.iter().enumerate() {
            let couleur = if fond.is_none() && reponses[i].hovered() { BLANC } else { encre };
            peintre.galley_with_override_text_color(centrer(ui, zone(i), galley.size()).min, galley.clone(), couleur);
        }
    }
    if reponses.iter().any(Response::has_focus) {
        cerner(ui, rect);
    }
    let [gauche, droite] = reponses;
    gauche | droite
}

pub fn titre(ui: &mut Ui, libelle: &str, taille: f32) {
    ui.label(egui::RichText::new(libelle).font(gras(taille)).line_height(Some(taille * 1.25)));
}

/// Texte d'un message, avec un interligne confortable.
pub fn composer_texte(ui: &Ui, contenu: &str, couleur: Color32, largeur: f32) -> Arc<egui::Galley> {
    let format = egui::TextFormat { font_id: mono(14.5), color: couleur, line_height: Some(22.0), ..Default::default() };
    let mut mise_en_page = egui::text::LayoutJob::single_section(contenu.to_owned(), format);
    mise_en_page.wrap.max_width = largeur;
    ui.painter().layout_job(mise_en_page)
}

pub fn paragraphe(ui: &mut Ui, contenu: &str, couleur: Color32) {
    ui.label(egui::RichText::new(contenu).font(mono(14.0)).line_height(Some(21.0)).color(couleur));
}

pub fn avertissement(ui: &mut Ui, contenu: &str, couleur: Color32) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(18.0, 20.0), Sense::hover());
        peindre_icone(ui, icone::alerte(), rect.center(), 18.0, couleur);
        ui.with_layout(egui::Layout::top_down(Align::Min), |ui| {
            ui.label(egui::RichText::new(contenu).font(mono(13.5)).line_height(Some(20.0)).color(couleur));
        });
    });
}

pub fn entree_pressee(ui: &Ui, reponse: &Response) -> bool {
    reponse.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

/// Texte sur une seule ligne, coupé par des points de suspension s'il dépasse.
pub fn ecrire_ligne(ui: &Ui, place: Pos2, ancrage: Align2, contenu: &str, police: FontId, couleur: Color32, largeur: f32) -> Rect {
    let mut mise_en_page = egui::text::LayoutJob::simple_singleline(contenu.to_owned(), police, couleur);
    mise_en_page.wrap = egui::text::TextWrapping::truncate_at_width(largeur);
    let galley = ui.painter().layout_job(mise_en_page);
    let rect = ancrage.anchor_size(place, galley.size());
    ui.painter().galley(rect.min, galley, couleur);
    rect
}
