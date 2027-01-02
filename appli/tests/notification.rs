//! La notification dessinée par aparte. Sans vraie fenêtre, elle se pose dans le coin de l'appli.

mod commun;

use std::path::Path;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use aparte::coffre::{Coffre, Contenu};
use aparte::reseau::{Evenement, Lien, Reseau};
use aparte::ui::Ecran;
use aparte::ui::annonce::TAILLE;
use aparte::ui::conversation::Conversation;
use commun::*;
use eframe::egui::{Event, Pos2, Rect, pos2, vec2};
use egui_kittest::kittest::Queryable;

const LARGEUR: f32 = 980.0;
/// Le rayon découvert par la souris, plus la largeur d'une lettre à cheval dessus.
const LOUPE: f32 = 46.0 + 8.0;

fn avancer(banc: &mut Banc, duree: Duration) {
    let fin = Instant::now() + duree;
    while Instant::now() < fin {
        banc.step();
        std::thread::sleep(Duration::from_millis(12));
    }
}

/// Une conversation en arrière-plan, où Élise et Zina sont là.
fn absent(dossier: &Path, regler: impl Fn(&mut Contenu)) -> (Banc, Sender<Evenement>) {
    let mut initial = contenu("Norman");
    initial.animations_reduites = true;
    initial.son = false;
    regler(&mut initial);
    let coffre = Coffre::creer(&dossier.join("coffre.aparte"), CODE, initial).unwrap();
    let mut banc = lancer(dossier, LARGEUR, 720.0);
    let (reseau, evenements, _) = Reseau::factice();
    banc.state_mut().ecran = Ecran::Conversation(Box::new(Conversation::avec_reseaux(&banc.ctx, coffre, vec![reseau])));
    evenements.send(Evenement::Lien(Lien::Connecte)).unwrap();
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(arrivee(2, "Zina")).unwrap();
    banc.input_mut().focused = false;
    banc.run_steps(4);
    (banc, evenements)
}

fn zone() -> Rect {
    Rect::from_min_size(pos2(LARGEUR - 12.0 - TAILLE.x, 12.0), TAILLE)
}

fn pointer(banc: &mut Banc, place: Option<Pos2>) {
    banc.input_mut().events.push(place.map_or(Event::PointerGone, Event::PointerMoved));
    banc.run_steps(4);
}

/// Les points de la notification, sans ce qui l'entoure.
fn photographier(banc: &mut Banc, nom: &str) -> image::RgbaImage {
    let image = banc.render().unwrap();
    let (place, taille) = (zone().min * 2.0, TAILLE * 2.0);
    let notification = image::imageops::crop_imm(&image, place.x as u32, place.y as u32, taille.x as u32, taille.y as u32).to_image();
    if let Ok(dossier) = std::env::var("APARTE_APERCUS") {
        notification.save(Path::new(&dossier).join(format!("{nom}.png"))).unwrap();
    }
    notification
}

fn visible(banc: &Banc) -> bool {
    banc.query_by_label_contains("Open aparte").is_some()
}

#[test]
fn le_message_ne_se_lit_qu_autour_de_la_souris() {
    let textes = ["Rendez-vous au portail du canal à 21 h, viens avec les clés du hangar et personne d'autre.", "Non."];
    let souris = zone().min + vec2(120.0, 72.0);
    let [long, court] = textes.map(|texte| {
        let dossier = tempfile::tempdir().unwrap();
        let (mut banc, evenements) = absent(dossier.path(), |_| {});
        evenements.send(message(1, texte)).unwrap();
        banc.run_steps(4);
        banc.get_by_label("Élise: New message. Open aparte");
        assert!(banc.query_all_by_label_contains(&texte[..3]).all(|n| !zone().contains(n.rect().center())), "la notification dit le message en clair");
        let nom = if texte.len() > 10 { "long" } else { "court" };
        let cachee = photographier(&mut banc, &format!("80-notification-{nom}"));
        pointer(&mut banc, Some(souris));
        let survolee = photographier(&mut banc, &format!("81-notification-{nom}-souris"));
        pointer(&mut banc, None);
        let recachee = photographier(&mut banc, &format!("82-notification-{nom}-apres"));
        (cachee, survolee, recachee)
    });
    assert!(long.0 == court.0, "sans la souris, l'image dépend du message");
    assert!(long.2 == court.2, "la souris partie, l'image dépend encore du message");
    assert!(long.1 != court.1, "la souris ne découvre rien");
    let centre = (souris - zone().min.to_vec2()) * 2.0;
    for (x, y, point) in long.1.enumerate_pixels() {
        if centre.distance(pos2(x as f32, y as f32)) > LOUPE * 2.0 {
            assert_eq!(point, court.1.get_pixel(x, y), "le message se devine hors de la loupe, en {x} {y}");
        }
    }
}

#[test]
fn un_message_supprime_ou_brule_ne_se_lit_plus() {
    for evenement in [Evenement::Supprime { par: [1; 8], ids: vec![1] }, Evenement::Efface { par: [2; 8] }] {
        let souris = zone().min + vec2(120.0, 72.0);
        let images = ["Rendez-vous au portail du canal", "Non."].map(|texte| {
            let dossier = tempfile::tempdir().unwrap();
            let (mut banc, evenements) = absent(dossier.path(), |_| {});
            evenements.send(message(1, texte)).unwrap();
            banc.run_steps(3);
            evenements.send(evenement.clone()).unwrap();
            banc.run_steps(3);
            pointer(&mut banc, Some(souris));
            photographier(&mut banc, "83-notification-supprimee")
        });
        assert!(images[0] == images[1], "le message se lit encore après {evenement:?}");
    }
}

#[test]
fn plusieurs_messages_et_noms_longs() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements) = absent(dossier.path(), |_| {});
    for n in 0..120 {
        evenements.send(numerote(1, n, "Encore un message, assez long pour prendre toute la place des deux lignes de la notification.")).unwrap();
    }
    banc.run_steps(3);
    banc.get_by_label("Élise: 120 new messages. Open aparte");
    evenements.send(arrivee(3, "WWWWWWWWWWWWWWWWWWWWWWWW")).unwrap();
    evenements.send(numerote(3, 1, "@norman regarde")).unwrap();
    banc.run_steps(3);
    pointer(&mut banc, Some(zone().min + vec2(90.0, 72.0)));
    photographier(&mut banc, "84-notification-noms-longs");
    banc.get_by_label_contains("Pinged you, 121 new messages");
}

#[test]
fn elle_part_seule_au_clic_ou_au_retour() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements) = absent(dossier.path(), |_| {});
    evenements.send(message(1, "un")).unwrap();
    banc.run_steps(3);
    assert!(visible(&banc));
    banc.get_by_label("Dismiss").click();
    banc.run_steps(3);
    assert!(!visible(&banc), "la croix ne ferme rien");
    evenements.send(numerote(1, 2, "deux")).unwrap();
    banc.run_steps(3);
    assert!(visible(&banc));
    banc.input_mut().focused = true;
    banc.run_steps(3);
    assert!(!visible(&banc), "elle reste alors qu'on lit la conversation");
    banc.input_mut().focused = false;
    evenements.send(numerote(1, 3, "trois")).unwrap();
    pointer(&mut banc, None);
    avancer(&mut banc, Duration::from_millis(6500));
    assert!(!visible(&banc), "elle ne part jamais");
}

#[test]
fn rien_si_coupee_devant_ou_verrouillee() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements) = absent(dossier.path(), |reglages| reglages.notification = false);
    evenements.send(message(1, "un")).unwrap();
    banc.run_steps(3);
    assert!(!visible(&banc), "affichée alors qu'elle est coupée");

    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements) = absent(dossier.path(), |_| {});
    banc.input_mut().focused = true;
    evenements.send(message(1, "un")).unwrap();
    banc.run_steps(3);
    assert!(!visible(&banc), "affichée alors qu'aparte est devant");
    banc.input_mut().focused = false;
    evenements.send(numerote(1, 2, "deux")).unwrap();
    banc.run_steps(3);
    assert!(visible(&banc));
    // Ici la notification couvre le bouton, ce qu'une vraie fenêtre à part ne fait pas.
    banc.get_by_label("Lock").click_accesskit();
    jusqua(&mut banc, |b| matches!(b.state().ecran, Ecran::Deverrouillage(_)));
    assert!(!visible(&banc), "encore là après le verrouillage");
}
