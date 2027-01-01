//! Parcourt l'interface sans ouvrir de fenêtre. Avec APARTE_APERCUS=<dossier>, enregistre aussi les écrans en PNG.

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use aparte::adresse::Adresse;
use aparte::coffre::{Coffre, Contenu};
use aparte::reseau::{Evenement, Lien, Ordre, Reseau};
use aparte::session::nouvelle_identite;
use aparte::ui::conversation::Conversation;
use aparte::ui::{Appli, Ecran};
use eframe::egui::{Key, Modifiers, Role, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const CODE: &str = "pluie tambour 42";

type Banc = Harness<'static, Appli>;

fn lancer(dossier: &Path, largeur: f32, hauteur: f32) -> Banc {
    let coffre = dossier.join("coffre.aparte");
    let mut banc = Harness::builder()
        .with_size(vec2(largeur, hauteur))
        .with_pixels_per_point(2.0)
        .with_step_dt(1.0 / 60.0)
        .allow_missing_glyphs()
        .wgpu()
        .build_eframe(move |cc| Appli::new(&cc.egui_ctx, coffre, false));
    banc.run_steps(4);
    banc
}

fn apercu(banc: &mut Banc, nom: &str) {
    if let Ok(dossier) = std::env::var("APARTE_APERCUS") {
        banc.render().unwrap().save(Path::new(&dossier).join(format!("{nom}.png"))).unwrap();
    }
}

fn avancer(banc: &mut Banc, duree: Duration) {
    let fin = Instant::now() + duree;
    while Instant::now() < fin {
        banc.step();
        std::thread::sleep(Duration::from_millis(12));
    }
}

fn jusqua(banc: &mut Banc, condition: impl Fn(&Banc) -> bool) {
    let limite = Instant::now() + Duration::from_secs(20);
    while !condition(banc) {
        assert!(Instant::now() < limite, "l'écran attendu n'est jamais venu");
        banc.step();
        std::thread::sleep(Duration::from_millis(12));
    }
    banc.run_steps(3);
}

/// Le champ et son titre portent le même nom : seul le champ se remplit.
fn champ<'a>(banc: &'a Banc, nom: &'a str) -> egui_kittest::Node<'a> {
    [Role::TextInput, Role::PasswordInput, Role::MultilineTextInput]
        .into_iter()
        .find_map(|role| banc.query_by_role_and_label(role, nom))
        .unwrap_or_else(|| panic!("champ « {nom} » introuvable"))
}

fn taper(banc: &mut Banc, nom: &str, texte: &str) {
    champ(banc, nom).focus();
    banc.run_steps(2);
    champ(banc, nom).type_text(texte);
    banc.run_steps(2);
}

fn remplacer(banc: &mut Banc, nom: &str, texte: &str) {
    champ(banc, nom).focus();
    banc.run_steps(2);
    banc.key_press_modifiers(Modifiers::COMMAND, Key::A);
    banc.run_steps(2);
    taper(banc, nom, texte);
}

fn suite(banc: &mut Banc) {
    banc.get_by_label("Continuer").click();
    banc.run_steps(3);
}

fn contenu(pseudo: &str) -> Contenu {
    let (cle_privee, cle_publique) = nouvelle_identite().unwrap();
    Contenu {
        pseudo: pseudo.into(),
        cle_privee,
        cle_publique,
        secret_salon: [7; 32],
        relais: "wss://relais.exemple.fr".into(),
        connus: vec![],
        inviteur: None,
        animations_reduites: false,
        brouiller_en_arriere_plan: true,
    }
}

/// Une conversation déjà ouverte, branchée sur un faux réseau.
fn converser(dossier: &Path, largeur: f32, hauteur: f32) -> (Banc, Sender<Evenement>, Receiver<Ordre>) {
    let coffre = Coffre::creer(&dossier.join("coffre.aparte"), CODE, contenu("Norman")).unwrap();
    let mut banc = lancer(dossier, largeur, hauteur);
    let (reseau, evenements, ordres) = Reseau::factice();
    let conversation = Conversation::avec_reseau(&banc.ctx, coffre, reseau);
    banc.state_mut().ecran = Ecran::Conversation(Box::new(conversation));
    evenements.send(Evenement::Lien(Lien::Connecte)).unwrap();
    banc.input_mut().focused = true;
    banc.run_steps(4);
    (banc, evenements, ordres)
}

fn arrivee(n: u8, pseudo: &str) -> Evenement {
    Evenement::Arrivee { id: [n; 8], cle: [n; 32], pseudo: pseudo.into() }
}

fn message(n: u8, texte: &str) -> Evenement {
    let chiffre = (0..=255u8).map(|i| i.wrapping_mul(167).wrapping_add(n * 13)).collect();
    Evenement::Message { de: [n; 8], id: 1, texte: texte.into(), chiffre }
}

fn presents(banc: &Banc) -> usize {
    match &banc.state().ecran {
        Ecran::Conversation(c) => c.presents.len(),
        _ => panic!("pas dans la conversation"),
    }
}

#[test]
fn preparer_la_cle_puis_la_rouvrir() {
    let dossier = tempfile::tempdir().unwrap();
    let mut banc = lancer(dossier.path(), 980.0, 720.0);
    avancer(&mut banc, Duration::from_millis(1100));
    apercu(&mut banc, "01-creation-vide");
    suite(&mut banc);
    banc.get_by_label("Il faut un pseudo.");
    taper(&mut banc, "Pseudo", "Norman");
    suite(&mut banc);
    taper(&mut banc, "Code d'accès", "court");
    suite(&mut banc);
    banc.get_by_label("Trop court : 5 sur 8 caractères.");
    apercu(&mut banc, "02-creation-erreur");
    remplacer(&mut banc, "Code d'accès", CODE);
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    taper(&mut banc, "Le même code, encore une fois", "pluie tambour 43");
    suite(&mut banc);
    banc.get_by_label("Les deux codes sont différents.");
    remplacer(&mut banc, "Le même code, encore une fois", CODE);
    suite(&mut banc);
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "03-creation-salon");
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    // Un code modifié après coup doit être confirmé de nouveau.
    banc.get_by_label("Modifier : Code d'accès").click();
    banc.run_steps(3);
    remplacer(&mut banc, "Code d'accès", "un autre code");
    suite(&mut banc);
    suite(&mut banc);
    banc.get_by_label("Les deux codes sont différents.");
    banc.get_by_label("Modifier : Code d'accès").click();
    banc.run_steps(3);
    remplacer(&mut banc, "Code d'accès", CODE);
    for _ in 0..3 {
        suite(&mut banc);
    }
    // Un relais local fermé : le test ne sort jamais de la machine.
    remplacer(&mut banc, "Serveur relais", "ws://127.0.0.1:9");
    apercu(&mut banc, "03-creation-remplie");
    assert!(!dossier.path().join("coffre.aparte").exists());
    banc.get_by_label("Préparer la clé").click();
    avancer(&mut banc, Duration::from_millis(120));
    apercu(&mut banc, "03-creation-calcul");
    jusqua(&mut banc, |b| matches!(b.state().ecran, Ecran::Conversation(_)));
    jusqua(&mut banc, |b| b.query_by_label_contains("Le relais ne répond pas").is_some());
    apercu(&mut banc, "04-relais-absent");
    banc.get_by_label("Verrouiller").click();
    jusqua(&mut banc, |b| matches!(b.state().ecran, Ecran::Deverrouillage(_)));
    avancer(&mut banc, Duration::from_millis(1100));
    apercu(&mut banc, "05-code-vide");

    taper(&mut banc, "Code d'accès", "mauvais");
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "06-code-tape");
    banc.key_press(Key::Enter);
    jusqua(&mut banc, |b| b.query_by_label("Code refusé.").is_some());
    apercu(&mut banc, "07-code-refuse");
    avancer(&mut banc, Duration::from_millis(600));
    taper(&mut banc, "Code d'accès", CODE);
    banc.get_by_label("Ouvrir").click();
    jusqua(&mut banc, |b| matches!(b.state().ecran, Ecran::Conversation(_)));
}

#[test]
fn discuter_brouiller_bruler() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, ordres) = converser(dossier.path(), 980.0, 720.0);
    apercu(&mut banc, "10-salon-vide");
    for (n, pseudo) in [(1, "Élise"), (2, "Zina")] {
        evenements.send(arrivee(n, pseudo)).unwrap();
    }
    banc.run_steps(2);
    evenements.send(message(1, "T'es passé à l'écluse ?")).unwrap();
    evenements.send(message(1, "Le portail côté canal est ouvert jusqu'à 21 h, après il faut faire le tour par la rue des Tanneurs.")).unwrap();
    banc.run_steps(2);
    avancer(&mut banc, Duration::from_millis(330));
    apercu(&mut banc, "11-dechiffrement");
    avancer(&mut banc, Duration::from_millis(900));

    taper(&mut banc, "Message", "J'y suis dans dix minutes. Garde la lumière éteinte.");
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    let Ok(Ordre::Envoyer { id, texte }) = ordres.try_recv() else { panic!("rien n'est parti") };
    assert_eq!(texte, "J'y suis dans dix minutes. Garde la lumière éteinte.");
    evenements.send(Evenement::Parti { id, chiffre: (0..=255).collect(), destinataires: 2 }).unwrap();
    evenements.send(Evenement::Recu { id }).unwrap();
    evenements.send(message(2, "Reçu. Je coupe mon téléphone.")).unwrap();
    banc.run_steps(3);
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "12-conversation");

    banc.input_mut().focused = false;
    avancer(&mut banc, Duration::from_millis(500));
    apercu(&mut banc, "13-brouille");
    banc.input_mut().focused = true;
    avancer(&mut banc, Duration::from_millis(500));

    banc.get_by_label("Inviter").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "14-inviter");
    banc.key_press(Key::Escape);
    avancer(&mut banc, Duration::from_millis(200));
    banc.get_by_label("Brûler").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "15-bruler");
    banc.get_by_label("Brûler pour tout le monde").click();
    banc.run_steps(3);
    assert!(matches!(ordres.try_recv(), Ok(Ordre::Effacer)));
    assert!(banc.query_by_label("Reçu. Je coupe mon téléphone.").is_none());
}

#[test]
fn usurpation_signalee_et_depart() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(Evenement::Depart { id: [1; 8] }).unwrap();
    evenements.send(arrivee(9, "élise")).unwrap();
    banc.run_steps(3);
    assert_eq!(presents(&banc), 1);
    banc.get_by_label_contains("avec une clé inconnue");
    evenements.send(message(9, "C'est moi, j'ai changé de clé.")).unwrap();
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "16-usurpation");
    let relu = Coffre::ouvrir(&dossier.path().join("coffre.aparte"), CODE).unwrap();
    assert_eq!(relu.contenu.connus.len(), 1, "l'imposteur ne doit pas remplacer Élise");
}

#[test]
fn reglages() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, _evenements, ordres) = converser(dossier.path(), 980.0, 720.0);
    banc.get_by_label("Réglages").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "17-reglages");
    taper(&mut banc, "Pseudo", "2");
    banc.get_by_label("Changer le pseudo").click();
    banc.run_steps(3);
    assert!(matches!(ordres.try_recv(), Ok(Ordre::Pseudo(p)) if p == "Norman2"));
    banc.get_by_label("Réduire les animations").scroll_to_me();
    avancer(&mut banc, Duration::from_millis(400));
    apercu(&mut banc, "17-reglages-bas");
    banc.get_by_label("Réduire les animations").click();
    banc.run_steps(3);
    let relu = Coffre::ouvrir(&dossier.path().join("coffre.aparte"), CODE).unwrap();
    assert!(relu.contenu.animations_reduites);
    assert_eq!(relu.contenu.pseudo, "Norman2");
}

#[test]
fn contenus_extremes() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    for n in 1..=11 {
        evenements.send(arrivee(n, &format!("WWWWWWWWWWWWWWWWWWWWWW{n:02}"))).unwrap();
    }
    for i in 0..520u32 {
        evenements.send(message((i % 11) as u8 + 1, &format!("Message {i}"))).unwrap();
    }
    evenements.send(message(3, &"motsansaucunespace".repeat(40))).unwrap();
    evenements.send(message(4, &"Une phrase normale qui se répète. ".repeat(118))).unwrap();
    evenements.send(message(5, "Fin 😀 日本語")).unwrap();
    banc.run_steps(5);
    avancer(&mut banc, Duration::from_millis(1000));
    apercu(&mut banc, "18-extremes");
    let debut = Instant::now();
    banc.run_steps(20);
    let par_image = debut.elapsed() / 20;
    assert!(par_image < Duration::from_millis(60), "trop lent avec 500 messages : {par_image:?}");
}

#[test]
fn petite_fenetre() {
    let dossier = tempfile::tempdir().unwrap();
    let mut banc = lancer(dossier.path(), 375.0, 640.0);
    avancer(&mut banc, Duration::from_millis(1100));
    apercu(&mut banc, "20-petit-creation");
    let autre = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(autre.path(), 375.0, 640.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(arrivee(2, "Un pseudo vraiment long")).unwrap();
    evenements.send(message(1, "Le portail côté canal est ouvert jusqu'à 21 h, après il faut faire le tour.")).unwrap();
    avancer(&mut banc, Duration::from_millis(1100));
    apercu(&mut banc, "21-petit-conversation");
    banc.get_by_label("Réglages").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "22-petit-reglages");
    banc.key_press(Key::Escape);
    avancer(&mut banc, Duration::from_millis(200));
    banc.get_by_label("Adresse : Élise").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "23-petit-fiche");
}

fn relire(dossier: &Path) -> Contenu {
    Coffre::ouvrir(&dossier.join("coffre.aparte"), CODE).unwrap().contenu.clone()
}

#[test]
fn verifier_une_adresse() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(arrivee(2, "Zina")).unwrap();
    evenements.send(message(1, "Salut, c'est Élise.")).unwrap();
    avancer(&mut banc, Duration::from_millis(900));
    banc.get_by_label("Élise, à vérifier").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "30-fiche-a-verifier");

    let bonne = Adresse::de_cle(&[1; 32]).to_string();
    taper(&mut banc, "Adresse reçue", &bonne[..40]);
    banc.get_by_label("Vérifier").click();
    banc.run_steps(3);
    banc.get_by_label("Cette adresse est incomplète ou contient une faute.");
    remplacer(&mut banc, "Adresse reçue", &Adresse::de_cle(&[2; 32]).to_string());
    banc.get_by_label("Vérifier").click();
    banc.run_steps(3);
    banc.get_by_label_contains("Ce n'est pas la même adresse");
    assert!(banc.query_by_label_contains("Comparée à l'œil").is_none());
    avancer(&mut banc, Duration::from_millis(200));
    apercu(&mut banc, "31-mauvaise-adresse");
    assert!(!relire(dossier.path()).verifie(&[1; 32]));

    remplacer(&mut banc, "Adresse reçue", &bonne);
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    banc.get_by_label_contains("Adresse vérifiée.");
    avancer(&mut banc, Duration::from_millis(200));
    apercu(&mut banc, "32-adresse-verifiee");
    assert!(relire(dossier.path()).verifie(&[1; 32]));
    banc.key_press(Key::Escape);
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "33-liste-verifiee");

    // La confiance suit la clé, pas le pseudo, et survit à une déconnexion.
    evenements.send(Evenement::Depart { id: [1; 8] }).unwrap();
    evenements.send(arrivee(1, "Élise B")).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Élise B a rejoint le salon, adresse vérifiée");

    let moi = Adresse::de_cle(&relire(dossier.path()).cle_publique);
    banc.get_by_label(&format!("Norman, {}", moi.courte())).click();
    avancer(&mut banc, Duration::from_millis(300));
    banc.get_by_label(&moi.to_string());
    apercu(&mut banc, "34-mon-adresse");
    banc.get_by_label("Copier mon adresse").click();
    banc.run_steps(3);
    banc.get_by_label("Adresse copiée");
}

#[test]
fn pseudo_vole_puis_blanchi() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(Evenement::Depart { id: [1; 8] }).unwrap();
    evenements.send(arrivee(9, "Élise")).unwrap();
    evenements.send(message(9, "J'ai changé de clé.")).unwrap();
    avancer(&mut banc, Duration::from_millis(900));
    banc.get_by_label("Adresse : Élise").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "35-fiche-usurpe");
    banc.get_by_label("Comparée à l'œil, c'est la même").click();
    banc.run_steps(3);
    assert!(relire(dossier.path()).verifie(&[9; 32]));
    banc.key_press(Key::Escape);
    banc.run_steps(3);
    assert!(banc.query_by_label("Élise, clé inconnue").is_none());
}

#[test]
fn celui_qui_invite_est_verifie_d_office() {
    let dossier = tempfile::tempdir().unwrap();
    let mut avec_invitation = contenu("Norman");
    avec_invitation.inviteur = Some(Adresse::de_cle(&[4; 32]));
    let coffre = Coffre::creer(&dossier.path().join("coffre.aparte"), CODE, avec_invitation).unwrap();
    let mut banc = lancer(dossier.path(), 980.0, 720.0);
    let (reseau, evenements, _ordres) = Reseau::factice();
    banc.state_mut().ecran = Ecran::Conversation(Box::new(Conversation::avec_reseau(&banc.ctx, coffre, reseau)));
    evenements.send(arrivee(3, "Inconnu")).unwrap();
    evenements.send(arrivee(4, "Zina")).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Inconnu a rejoint le salon");
    banc.get_by_label("Zina a rejoint le salon, adresse vérifiée");
    let relu = relire(dossier.path());
    assert!(relu.verifie(&[4; 32]) && !relu.verifie(&[3; 32]) && relu.inviteur.is_none());
}
