//! Prévient qu'un message est arrivé : un petit son, et une petite fenêtre en haut à droite de l'écran.
//! Dessinée par aparte et non par le système, qui garde ses notifications en mémoire. Elle dit qui a écrit ; le message
//! reste brouillé, et ne se lit qu'autour de la souris.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, CursorIcon, Order, Pos2, Rect, Role, Sense, StrokeKind, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId, WidgetInfo,
    X11WindowType, pos2, vec2,
};
use zeroize::Zeroizing;

use super::matrice::{peindre_couvert, peindre_empreinte};
use super::theme::*;
use crate::coffre::Contenu;
use crate::son;

pub const TAILLE: Vec2 = vec2(320.0, 116.0);
/// La place du message brouillé : deux lignes.
const APERCU: Rect = Rect { min: pos2(66.0, 62.0), max: pos2(306.0, 100.0) };
/// Ce que la souris découvre autour d'elle.
const LOUPE: f32 = 46.0;
const OUVERTURE: f32 = 0.45;
const MARGE: f32 = 12.0;
const AFFICHAGE: Duration = Duration::from_secs(6);
/// Temps laissé après le départ de la souris.
const SURSIS: Duration = Duration::from_secs(2);
const ENTREE: f32 = 0.28;
const SORTIE: f32 = 0.2;
/// Quelqu'un qui écrit sans arrêt ne doit pas faire sonner l'ordinateur en continu.
const ENTRE_DEUX_SONS: Duration = Duration::from_millis(1500);
const NOMS_MAX: usize = 2;

pub struct Expediteur {
    pub cle: [u8; 32],
    pub pseudo: String,
    pub usurpe: bool,
}

/// De quoi prévenir l'utilisateur.
pub struct Nouvelle {
    pub de: Expediteur,
    pub quoi: Quoi,
    pub apercu: Apercu,
}

/// Le dernier message, caché sous ses propres octets chiffrés.
pub struct Apercu {
    pub numero: u64,
    pub texte: Zeroizing<String>,
    pub chiffre: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Quoi {
    Message,
    Image,
    /// Un message qui le nomme, ou qui lui répond.
    Ping,
}

/// Le groupe d'où vient une nouvelle. Son nom n'est dit que s'il y en a plusieurs.
#[derive(Clone, PartialEq)]
pub struct Origine {
    pub secret: [u8; 32],
    pub nom: Option<String>,
}

pub struct Annonce {
    expediteurs: Vec<Expediteur>,
    messages: usize,
    images: usize,
    pings: usize,
    origines: Vec<Origine>,
    apercu: Option<Apercu>,
    depuis: Instant,
    fin: Instant,
    place: Option<Pos2>,
    protegee: bool,
    /// Une capture se prépare : le message ne se découvre plus du tout.
    couverte: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Geste {
    Aucun,
    Ouvrir,
    Fermer,
}

#[derive(Default)]
pub struct Annonces {
    dernier_son: Option<Instant>,
    affichee: Option<Annonce>,
}

/// Sous Wayland, une appli ne peut ni placer sa fenêtre ni la garder au-dessus des autres.
pub fn fenetre_possible() -> bool {
    let wayland = |nom| std::env::var_os(nom).is_some_and(|valeur| !valeur.is_empty());
    !(cfg!(target_os = "linux") && (wayland("WAYLAND_DISPLAY") || wayland("WAYLAND_SOCKET")))
}

/// Ouverte sans passer au premier plan, une fenêtre n'a jamais perdu le clavier pour egui : il faut aussi demander au système.
pub fn a_le_clavier(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.focused && i.viewport().focused != Some(false))
}

fn devant(ctx: &egui::Context) -> bool {
    a_le_clavier(ctx) && ctx.input(|i| i.viewport().visible() != Some(false))
}

impl Annonces {
    pub fn recevoir(&mut self, ctx: &egui::Context, reglages: &Contenu, nouvelle: Nouvelle, origine: Origine) {
        if reglages.son && self.peut_sonner(Instant::now()) {
            son::jouer(&reglages.sonnerie);
        }
        if devant(ctx) {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        if reglages.notification && fenetre_possible() {
            self.affichee.get_or_insert_with(|| Annonce::new(coin(ctx))).ajouter(nouvelle, origine);
            dessiner_meme_cachee(ctx);
        }
    }

    fn peut_sonner(&mut self, maintenant: Instant) -> bool {
        let libre = self.dernier_son.is_none_or(|dernier| maintenant.duration_since(dernier) >= ENTRE_DEUX_SONS);
        if libre {
            self.dernier_son = Some(maintenant);
        }
        libre
    }

    /// Un message supprimé ou brûlé entre-temps ne doit plus se lire ici non plus.
    pub fn oublier_si(&mut self, groupe: [u8; 32], parti: impl Fn(&[u8; 32], u64) -> bool) {
        if let Some(annonce) = &mut self.affichee
            && annonce.origines.first().is_some_and(|o| o.secret == groupe)
            && let (Some(de), Some(apercu)) = (annonce.expediteurs.first(), &annonce.apercu)
            && parti(&de.cle, apercu.numero)
        {
            annonce.apercu = None;
        }
    }

    /// Retire la notification quand son temps est passé, ou dès que l'utilisateur revient sur aparte.
    pub fn veiller(&mut self, ctx: &egui::Context) {
        let Some(annonce) = &self.affichee else { return };
        let reste = annonce.fin.saturating_duration_since(Instant::now());
        if reste.is_zero() || devant(ctx) {
            self.affichee = None;
            dessiner_meme_cachee(ctx);
        } else {
            ctx.request_repaint_after(reste);
        }
    }

    /// Renvoie le groupe à ouvrir après un clic. À appeler pendant le dessin de la fenêtre principale : la petite fenêtre disparaît dès qu'on ne la demande plus.
    pub fn montrer(&mut self, ctx: &egui::Context) -> Option<[u8; 32]> {
        let annonce = self.affichee.as_mut()?;
        let geste = if ctx.embed_viewports() {
            let zone = egui::Area::new(egui::Id::unique("annonce")).order(Order::Foreground).anchor(Align2::RIGHT_TOP, vec2(-MARGE, MARGE));
            zone.show(ctx, |ui| annonce.peindre(ui)).inner
        } else {
            let fenetre = annonce.fenetre();
            ctx.show_viewport_immediate(ViewportId::from_hash_of("annonce"), fenetre, |ui, _| {
                if annonce.protegee {
                    return annonce.peindre(ui);
                }
                // La première image reste noire : le refus des captures n'est appliqué qu'après elle. Il ne dépend pas du
                // réglage de la fenêtre principale : une notification peut surgir en plein partage d'écran.
                ui.painter().rect_filled(ui.max_rect(), 0.0, NOIR);
                refuser_captures(ui.ctx(), true);
                ui.ctx().request_repaint();
                annonce.protegee = true;
                annonce.depuis = Instant::now();
                Geste::Aucun
            })
        };
        let ouvrir = (geste == Geste::Ouvrir).then(|| annonce.origines.first().map(|o| o.secret)).flatten();
        if geste == Geste::Ouvrir {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        }
        if geste != Geste::Aucun {
            self.affichee = None;
            dessiner_meme_cachee(ctx);
        }
        ouvrir
    }
}

/// Fenêtre principale réduite ou cachée, rien n'est dessiné : ni l'arrivée ni le départ de la notification ne se verraient.
fn dessiner_meme_cachee(ctx: &egui::Context) {
    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
}

impl Annonce {
    pub fn new(place: Option<Pos2>) -> Self {
        let maintenant = Instant::now();
        Self { expediteurs: Vec::new(), messages: 0, images: 0, pings: 0, origines: Vec::new(), apercu: None, depuis: maintenant, fin: maintenant + AFFICHAGE, place, protegee: false, couverte: false }
    }

    /// Le dernier à écrire passe en tête : c'est son signe qui est dessiné, et son groupe qu'un clic ouvre.
    pub fn ajouter(&mut self, nouvelle: Nouvelle, origine: Origine) {
        self.apercu = Some(nouvelle.apercu);
        self.expediteurs.retain(|e| e.cle != nouvelle.de.cle);
        self.expediteurs.insert(0, nouvelle.de);
        self.origines.retain(|o| o.secret != origine.secret);
        self.origines.insert(0, origine);
        match nouvelle.quoi {
            Quoi::Message => self.messages += 1,
            Quoi::Image => self.images += 1,
            Quoi::Ping => self.pings += 1,
        }
        self.fin = Instant::now() + AFFICHAGE;
    }

    pub fn titre(&self) -> String {
        let noms: Vec<_> = self.expediteurs.iter().take(NOMS_MAX).map(|e| e.pseudo.as_str()).collect();
        match self.expediteurs.len().saturating_sub(NOMS_MAX) {
            0 => noms.join(", "),
            1 => format!("{} and 1 other", noms.join(", ")),
            autres => format!("{} and {autres} others", noms.join(", ")),
        }
    }

    pub fn detail(&self) -> String {
        let total = self.messages + self.images + self.pings;
        let quoi = match (self.pings, self.messages, self.images) {
            (1, 0, 0) => "Pinged you".to_owned(),
            (1.., ..) => format!("Pinged you, {total} new messages"),
            (0, 0, 1) => "New image".to_owned(),
            (0, 0, images) => format!("{images} new images"),
            (0, 1, 0) => "New message".to_owned(),
            _ => format!("{total} new messages"),
        };
        let lieu = match &self.origines[..] {
            [Origine { nom: Some(nom), .. }] => format!(" in {nom}"),
            [] | [_] => String::new(),
            groupes => format!(" in {} groups", groupes.len()),
        };
        if self.suspecte() { format!("{quoi}{lieu}, unverified") } else { format!("{quoi}{lieu}") }
    }

    fn suspecte(&self) -> bool {
        self.expediteurs.iter().any(|e| e.usurpe)
    }

    fn fenetre(&self) -> ViewportBuilder {
        let fenetre = ViewportBuilder::default()
            .with_title("aparte notification")
            .with_inner_size(TAILLE)
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false)
            .with_active(false)
            .with_always_on_top()
            .with_window_type(X11WindowType::Notification);
        match self.place {
            Some(place) => fenetre.with_position(place),
            None => fenetre,
        }
    }

    pub fn peindre(&mut self, ui: &mut Ui) -> Geste {
        let (rect, reponse) = ui.allocate_exact_size(TAILLE, Sense::click());
        let croix = Rect::from_center_size(pos2(rect.right() - 22.0, rect.top() + 22.0), Vec2::splat(28.0));
        let fermer = ui.interact(croix, ui.scope_id().with("fermer"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let (titre, detail) = (self.titre(), self.detail());
        reponse.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{titre}: {detail}. Open aparte")));
        fermer.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Dismiss"));

        let maintenant = Instant::now();
        let souris = self.souris(ui.ctx()).map(|place| rect.min + place.to_vec2()).or(ui.input(|i| i.pointer.hover_pos())).filter(|place| rect.contains(*place));
        self.couverte |= capture_en_vue(ui.ctx());
        let croix_visee = souris.is_some_and(|place| croix.contains(place));
        if souris.is_some() {
            self.fin = self.fin.max(maintenant + SURSIS);
        }
        let reste = self.fin.saturating_duration_since(maintenant).as_secs_f32();
        let (entree, presence) = if ui.style().animation_time > 0.0 {
            (adoucir(self.depuis.elapsed().as_secs_f32() / ENTREE), (reste / SORTIE).min(1.0))
        } else {
            (1.0, 1.0)
        };
        if entree < 1.0 || presence < 1.0 {
            ui.ctx().request_repaint();
        } else {
            ui.ctx().request_repaint_after(Duration::from_secs_f32((reste - SORTIE).max(0.0)));
        }

        let force = entree * presence;
        let teinte = |couleur| NOIR.lerp_to_gamma(couleur, force);
        let survol = adoucir(ui.ctx().animate_bool(reponse.id.with("survol"), souris.is_some()));
        ui.painter().rect(rect, 0.0, NOIR, trait_net(ui.ctx(), teinte(TRAIT.lerp_to_gamma(BLANC, survol))), StrokeKind::Inside);

        let origine = rect.min + vec2(10.0 * (1.0 - entree), 0.0);
        if let Some(dernier) = self.expediteurs.first() {
            peindre_empreinte(ui.painter(), origine + vec2(18.0, 18.0), 32.0, &dernier.cle, teinte(BLANC));
        }
        let couleur = if self.suspecte() { ROUGE } else { BLANC };
        let largeur = croix.left() - rect.left() - 66.0;
        ecrire_ligne(ui, origine + vec2(66.0, 16.0), Align2::LEFT_TOP, &titre, gras(14.0), teinte(couleur), largeur);
        ecrire_ligne(ui, origine + vec2(66.0, 37.0), Align2::LEFT_TOP, &detail, mono(12.5), teinte(GRIS), rect.width() - 82.0);
        peindre_icone(ui, icone::fermer(), croix.center(), ICONE, teinte(if croix_visee { BLANC } else { GRIS }));

        self.peindre_apercu(ui, APERCU.translate(origine.to_vec2()), souris, force);

        if fermer.clicked() {
            Geste::Fermer
        } else if reponse.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            Geste::Ouvrir
        } else {
            Geste::Aucun
        }
    }
}

impl Annonce {
    fn peindre_apercu(&self, ui: &Ui, zone: Rect, souris: Option<Pos2>, force: f32) {
        // La loupe garde la dernière place de la souris pendant qu'elle se referme.
        let id = egui::Id::unique("loupe-annonce");
        let centre = souris.or_else(|| ui.data(|d| d.get_temp::<Pos2>(id)));
        if let Some(centre) = centre {
            ui.data_mut(|d| d.insert_temp(id, centre));
        }
        let duree = if ui.style().animation_time > 0.0 { OUVERTURE } else { 0.0 };
        let ouverture = adoucir(ui.ctx().animate_bool_with_time(id.with("rayon"), souris.is_some(), duree));
        let ouverture = if self.couverte { 0.0 } else { ouverture };
        let (texte, chiffre): (&str, &[u8]) = match &self.apercu {
            Some(apercu) => (&apercu.texte, &apercu.chiffre),
            None => ("Message deleted", &[]),
        };
        let une_ligne = Zeroizing::new(texte.split_whitespace().take(80).collect::<Vec<_>>().join(" "));
        let format = egui::TextFormat { font_id: mono(13.0), color: BLANC, line_height: Some(19.0), ..Default::default() };
        let mut travail = egui::text::LayoutJob::single_section(une_ligne.to_string(), format);
        travail.wrap = egui::text::TextWrapping { max_width: zone.width(), max_rows: 2, ..Default::default() };
        let galley = ui.painter().layout_job(travail);
        let loupe = centre.map(|centre| (centre, LOUPE * ouverture));
        peindre_couvert(ui.painter(), zone, &galley, chiffre, loupe, NOIR.lerp_to_gamma(BLANC, force), NOIR.lerp_to_gamma(GRIS, force));
    }

    /// macOS ne dit où est la souris qu'à la fenêtre active, et celle-ci ne doit surtout pas le devenir : il faut demander.
    #[cfg(target_os = "macos")]
    fn souris(&self, ctx: &egui::Context) -> Option<Pos2> {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSEvent, NSScreen};

        const ENTRE_DEUX_LECTURES: Duration = Duration::from_millis(33);
        if ctx.embed_viewports() {
            return None;
        }
        let fil_principal = MainThreadMarker::new()?;
        let place = ctx.input(|i| i.viewport().inner_rect).map(|fenetre| fenetre.min).or(self.place)?;
        ctx.request_repaint_after(ENTRE_DEUX_LECTURES);
        let souris = NSEvent::mouseLocation();
        let hauteur = NSScreen::screens(fil_principal).firstObject()?.frame().size.height;
        let absolue = pos2(souris.x as f32, (hauteur - souris.y) as f32) / ctx.zoom_factor();
        Some((absolue - place).to_pos2())
    }

    #[cfg(not(target_os = "macos"))]
    fn souris(&self, _: &egui::Context) -> Option<Pos2> {
        None
    }
}

/// Les raccourcis de capture de macOS commencent tous par Cmd et Maj. Un Mac récent peut passer outre le refus des captures :
/// le message se recouvre donc avant la photo, et le reste, car la zone se choisit une fois les touches relâchées.
#[cfg(target_os = "macos")]
fn capture_en_vue(ctx: &egui::Context) -> bool {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags};

    !ctx.embed_viewports() && NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Command | NSEventModifierFlags::Shift)
}

/// Windows retire la fenêtre de toutes ses captures, et Linux ne dit pas quelles touches sont enfoncées ailleurs.
#[cfg(not(target_os = "macos"))]
fn capture_en_vue(_: &egui::Context) -> bool {
    false
}

/// Le coin haut droit de l'écran, sous la barre de menus, en points d'egui.
fn coin(ctx: &egui::Context) -> Option<Pos2> {
    let ecran = zone_utile(ctx)?;
    Some(pos2(ecran.right() - TAILLE.x - MARGE, ecran.top() + MARGE))
}

/// L'écran où l'utilisateur travaille, sans la barre de menus. Celle-ci compte les hauteurs à partir du bas du premier écran.
#[cfg(target_os = "macos")]
pub fn zone_utile(ctx: &egui::Context) -> Option<Rect> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;

    let fil_principal = MainThreadMarker::new()?;
    let zone = NSScreen::mainScreen(fil_principal)?.visibleFrame();
    let hauteur = NSScreen::screens(fil_principal).firstObject()?.frame().size.height;
    let haut = hauteur - zone.origin.y - zone.size.height;
    let rect = Rect::from_min_size(pos2(zone.origin.x as f32, haut as f32), vec2(zone.size.width as f32, zone.size.height as f32));
    Some(rect / ctx.zoom_factor())
}

/// L'écran principal, sans la barre des tâches, qui peut être en haut.
#[cfg(windows)]
pub fn zone_utile(ctx: &egui::Context) -> Option<Rect> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};

    let mut zone = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY : Windows remplit un RECT, et `zone` en est un.
    let (lue, echelle) = unsafe { (SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut zone).cast(), 0), GetDpiForSystem() as f32 / 96.0) };
    let rect = Rect::from_min_max(pos2(zone.left as f32, zone.top as f32), pos2(zone.right as f32, zone.bottom as f32));
    (lue != 0 && echelle > 0.0).then(|| rect / (echelle * ctx.zoom_factor()))
}

#[cfg(target_os = "linux")]
pub fn zone_utile(ctx: &egui::Context) -> Option<Rect> {
    ctx.input(|i| i.viewport().monitor_size).map(|taille| Rect::from_min_size(Pos2::ZERO, taille))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apercu() -> Apercu {
        Apercu { numero: 1, texte: Zeroizing::new("Rendez-vous au canal".into()), chiffre: vec![1, 2, 3] }
    }

    fn annoncer(annonce: &mut Annonce, numero: u8, pseudo: &str, quoi: Quoi) {
        let de = Expediteur { cle: [numero; 32], pseudo: pseudo.into(), usurpe: pseudo == "Norman" };
        annonce.ajouter(Nouvelle { de, quoi, apercu: apercu() }, Origine { secret: [7; 32], nom: None });
    }

    #[test]
    fn dit_qui_et_combien() {
        let mut annonce = Annonce::new(None);
        annoncer(&mut annonce, 1, "Élise", Quoi::Message);
        assert_eq!((annonce.titre(), annonce.detail()), ("Élise".into(), "New message".into()));
        annoncer(&mut annonce, 2, "Zina", Quoi::Image);
        assert_eq!((annonce.titre(), annonce.detail()), ("Zina, Élise".into(), "2 new messages".into()));
        annoncer(&mut annonce, 3, "Karim", Quoi::Message);
        assert_eq!(annonce.titre(), "Karim, Zina and 1 other");
        annoncer(&mut annonce, 1, "Élise", Quoi::Ping);
        assert_eq!((annonce.titre(), annonce.detail()), ("Élise, Karim and 1 other".into(), "Pinged you, 4 new messages".into()));
        annoncer(&mut annonce, 4, "Norman", Quoi::Message);
        assert_eq!((annonce.titre(), annonce.detail()), ("Norman, Élise and 2 others".into(), "Pinged you, 5 new messages, unverified".into()));

        let mut images = Annonce::new(None);
        annoncer(&mut images, 1, "Élise", Quoi::Image);
        assert_eq!(images.detail(), "New image");
        annoncer(&mut images, 1, "Élise", Quoi::Image);
        assert_eq!((images.titre(), images.detail()), ("Élise".into(), "2 new images".into()));
    }

    #[test]
    fn couverte_elle_ne_se_lit_plus_meme_sous_la_souris() {
        let dessiner = |texte: &str, couverte: bool| {
            let ctx = egui::Context::default();
            installer(&ctx);
            let mut annonce = Annonce::new(None);
            annoncer(&mut annonce, 1, "Élise", Quoi::Message);
            annonce.apercu = Some(Apercu { texte: Zeroizing::new(texte.into()), ..apercu() });
            annonce.couverte = couverte;
            annonce.depuis -= Duration::from_secs(1);
            annonce.fin += Duration::from_secs(60);
            let mut formes = String::new();
            for image in 0..40 {
                let entree = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, TAILLE)),
                    time: Some(f64::from(image) / 20.0),
                    events: vec![egui::Event::PointerMoved(pos2(120.0, 72.0))],
                    ..Default::default()
                };
                let mut sortie = ctx.run_ui(entree, |ui| {
                    egui::Area::new(egui::Id::unique("essai")).fixed_pos(Pos2::ZERO).show(ui.ctx(), |ui| annonce.peindre(ui));
                });
                formes = format!("{:?}", sortie.shapes);
                sortie.textures_delta.clear();
            }
            formes
        };
        assert!(dessiner("Rendez-vous au canal", false) != dessiner("Non.", false), "la souris ne découvre rien");
        assert!(dessiner("Rendez-vous au canal", true) == dessiner("Non.", true), "le message se lit encore pendant une capture");
    }

    #[test]
    fn dit_dans_quel_groupe() {
        let (mut annonce, elise) = (Annonce::new(None), || Expediteur { cle: [1; 32], pseudo: "Élise".into(), usurpe: false });
        annonce.ajouter(Nouvelle { de: elise(), quoi: Quoi::Ping, apercu: apercu() }, Origine { secret: [1; 32], nom: Some("Canal".into()) });
        assert_eq!(annonce.detail(), "Pinged you in Canal");
        annonce.ajouter(Nouvelle { de: elise(), quoi: Quoi::Message, apercu: apercu() }, Origine { secret: [2; 32], nom: Some("Écluse".into()) });
        assert_eq!(annonce.detail(), "Pinged you, 2 new messages in 2 groups");
        assert_eq!(annonce.origines[0].secret, [2; 32], "un clic doit ouvrir le groupe du dernier message");
    }

    #[test]
    fn une_rafale_ne_sonne_qu_une_fois() {
        let (mut annonces, debut) = (Annonces::default(), Instant::now());
        let sons = (0..30).filter(|i| annonces.peut_sonner(debut + Duration::from_millis(i * 100))).count();
        assert_eq!(sons, 2);
    }
}
