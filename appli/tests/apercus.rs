//! Parcourt l'interface sans ouvrir de fenêtre. Avec APARTE_APERCUS=<dossier>, enregistre aussi les écrans en PNG.

mod commun;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aparte::adresse::Adresse;
use aparte::coffre::{Coffre, Contenu};
use aparte::reseau::{Evenement, Ordre, Reseau};
use aparte::salon::RELAIS_PAR_DEFAUT;
use aparte::ui::Ecran;
use aparte::vignette::indiquer_executable;
use commun::*;
use eframe::egui::{ColorImage, Event, Key};
use egui_kittest::kittest::Queryable;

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

fn suite(banc: &mut Banc) {
    banc.get_by_label("Continue").click();
    banc.run_steps(3);
}

fn finir(banc: &mut Banc) {
    banc.get_by_label("Set up drive").click();
    banc.run_steps(3);
}

#[test]
fn preparer_la_cle_puis_la_rouvrir() {
    let dossier = tempfile::tempdir().unwrap();
    let mut banc = lancer(dossier.path(), 980.0, 720.0);
    avancer(&mut banc, Duration::from_millis(1100));
    apercu(&mut banc, "01-creation-vide");
    suite(&mut banc);
    banc.get_by_label_contains("You need a name");
    taper(&mut banc, "Name", "Norman");
    suite(&mut banc);
    taper(&mut banc, "Passcode", "court");
    suite(&mut banc);
    banc.get_by_label("Too short: 5 of 8 characters.");
    apercu(&mut banc, "02-creation-erreur");
    remplacer(&mut banc, "Passcode", "12345678");
    suite(&mut banc);
    banc.get_by_label_contains("Too easy to guess");
    remplacer(&mut banc, "Passcode", CODE);
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    taper(&mut banc, "Same passcode again", "pluie tambour 43");
    finir(&mut banc);
    banc.get_by_label("The two passcodes don't match.");
    // Un code modifié après coup doit être confirmé de nouveau.
    banc.get_by_label("Edit: Passcode").click();
    banc.run_steps(3);
    remplacer(&mut banc, "Passcode", "canal portail lumiere");
    suite(&mut banc);
    remplacer(&mut banc, "Same passcode again", CODE);
    finir(&mut banc);
    banc.get_by_label("The two passcodes don't match.");
    banc.get_by_label("Edit: Passcode").click();
    banc.run_steps(3);
    remplacer(&mut banc, "Passcode", CODE);
    suite(&mut banc);
    remplacer(&mut banc, "Same passcode again", CODE);
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "03-creation-remplie");
    assert!(!dossier.path().join("coffre.aparte").exists());
    finir(&mut banc);
    avancer(&mut banc, Duration::from_millis(120));
    apercu(&mut banc, "03-creation-calcul");
    jusqua(&mut banc, |b| matches!(b.state().ecran, Ecran::Conversation(_)));
    banc.get_by_label("No one else is here yet");
    assert!(relire(dossier.path()).groupes.is_empty(), "une clé neuve ne parle encore à personne");
    avancer(&mut banc, Duration::from_millis(600));
    apercu(&mut banc, "04-cle-neuve");
    banc.get_by_label("Lock").click();
    jusqua(&mut banc, |b| matches!(b.state().ecran, Ecran::Deverrouillage(_)));
    avancer(&mut banc, Duration::from_millis(1100));
    apercu(&mut banc, "05-code-vide");

    taper(&mut banc, "Passcode", "mauvais");
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "06-code-tape");
    banc.key_press(Key::Enter);
    jusqua(&mut banc, |b| b.query_by_label("Wrong passcode.").is_some());
    apercu(&mut banc, "07-code-refuse");
    avancer(&mut banc, Duration::from_millis(600));
    taper(&mut banc, "Passcode", CODE);
    banc.get_by_label("Unlock").click();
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
    let Some((id, texte)) = ordres.try_iter().find_map(|o| if let Ordre::Envoyer { id, texte, .. } = o { Some((id, texte)) } else { None }) else { panic!("rien n'est parti") };
    assert_eq!(texte, "J'y suis dans dix minutes. Garde la lumière éteinte.");
    evenements.send(Evenement::Parti { id, chiffre: (0..=255).collect(), destinataires: vec![[1; 8], [2; 8]] }).unwrap();
    evenements.send(Evenement::Recu { de: [1; 8], id }).unwrap();
    evenements.send(message(2, "Reçu. Je coupe mon téléphone.")).unwrap();
    banc.run_steps(3);
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "12-conversation");

    banc.input_mut().focused = false;
    avancer(&mut banc, Duration::from_millis(500));
    apercu(&mut banc, "13-brouille");
    banc.input_mut().focused = true;
    avancer(&mut banc, Duration::from_millis(500));

    banc.get_by_label("Invite").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "14-inviter");
    banc.get_by_label("Back").click();
    avancer(&mut banc, Duration::from_millis(200));
    banc.get_by_label("Burn").hover();
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "15-bruler-survol");
    banc.get_by_label("Burn").click();
    avancer(&mut banc, Duration::from_millis(300));
    banc.get_by_label("Burn for everyone").hover();
    avancer(&mut banc, Duration::from_millis(700));
    apercu(&mut banc, "15-bruler");
    banc.get_by_label("Burn for everyone").click();
    banc.run_steps(3);
    assert!(matches!(ordres.try_recv(), Ok(Ordre::Effacer { chez }) if chez == [[1; 32], [2; 32]]));
    assert!(banc.query_by_label("Reçu. Je coupe mon téléphone.").is_none());
    banc.get_by_label("You burned the conversation. Not confirmed yet by Élise, Zina");
    for moment in 1..=4 {
        avancer(&mut banc, Duration::from_millis(400));
        apercu(&mut banc, &format!("15-en-feu-{moment}"));
    }
    avancer(&mut banc, Duration::from_millis(1600));
    apercu(&mut banc, "15-brule");
    evenements.send(Evenement::EffaceChez { cle: [1; 32] }).unwrap();
    evenements.send(Evenement::EffaceChez { cle: [2; 32] }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("You burned the conversation, for everyone");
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
    banc.get_by_label_contains("but a different address");
    evenements.send(message(9, "C'est moi, j'ai changé de clé.")).unwrap();
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "16-usurpation");
    banc.get_by_label("Lock").click();
    banc.run_steps(3);
    assert_eq!(relire(dossier.path()).connus.len(), 1, "l'imposteur ne doit pas remplacer Élise");
}

#[test]
fn reglages() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, _evenements, ordres) = converser(dossier.path(), 980.0, 720.0);
    banc.get_by_label("Settings").click();
    avancer(&mut banc, Duration::from_millis(400));
    apercu(&mut banc, "17-reglages-profil");
    taper(&mut banc, "Name", "2");
    banc.get_by_label("Save").click();
    banc.run_steps(3);
    banc.get_by_label("Name changed.");
    assert!(matches!(ordres.try_recv(), Ok(Ordre::Pseudo(p)) if p == "Norman2"));
    for section in ["Notifications", "Passcode", "About", "Privacy"] {
        banc.get_by_label(section).click();
        avancer(&mut banc, Duration::from_millis(500));
        apercu(&mut banc, &format!("17-reglages-{}", section.to_lowercase()));
    }
    banc.get_by_label("Block screenshots").hover();
    avancer(&mut banc, Duration::from_millis(1700));
    apercu(&mut banc, "17-reglages-carte");
    banc.get_by_label("Reduce motion").click();
    banc.run_steps(3);
    // La section ouverte se retrouve, un code à moitié tapé jamais.
    banc.get_by_label("Passcode").click();
    banc.run_steps(3);
    taper(&mut banc, "Current passcode", "brouillon");
    banc.get_by_label("Messages").click();
    banc.run_steps(3);
    banc.get_by_label("Settings").click();
    banc.run_steps(3);
    assert_eq!(champ(&banc, "Current passcode").value().unwrap_or_default(), "");
    let relu = Coffre::ouvrir(&dossier.path().join("coffre.aparte"), CODE).unwrap();
    assert!(relu.contenu.animations_reduites);
    assert_eq!(relu.contenu.pseudo, "Norman2");
}

#[test]
fn relais_des_prochaines_discussions() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, _evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    let garde = || Coffre::ouvrir(&dossier.path().join("coffre.aparte"), CODE).unwrap().contenu;
    let (ancien, du_groupe) = (garde().relais.clone(), garde().groupes[0].relais.clone());
    banc.get_by_label("Settings").click();
    banc.run_steps(3);
    banc.get_by_label("About").click();
    avancer(&mut banc, Duration::from_millis(400));
    remplacer(&mut banc, "Relay server", "ws://relais.exemple.fr");
    banc.get_by_label("Save").click();
    banc.run_steps(3);
    banc.get_by_label("Outside your local network, the relay address has to start with wss://");
    apercu(&mut banc, "17-reglages-relais-refuse");
    assert_eq!(garde().relais, ancien);

    remplacer(&mut banc, "Relay server", " wss://relais.exemple.fr/ ");
    banc.get_by_label("Save").click();
    banc.run_steps(3);
    banc.get_by_label("Relay changed for your next chats.");
    apercu(&mut banc, "17-reglages-relais");
    assert_eq!(garde().relais, "wss://relais.exemple.fr");
    assert_eq!(garde().groupes[0].relais, du_groupe, "une discussion déjà là garde son relais");

    banc.get_by_label("Messages").click();
    banc.run_steps(3);
    banc.get_by_label("Home").click();
    banc.run_steps(3);
    banc.get_all_by_label("Invite someone").next().unwrap().click();
    banc.run_steps(3);
    banc.get_by_label("Copy invite").click();
    banc.run_steps(3);
    assert_eq!(garde().groupes.last().unwrap().relais, "wss://relais.exemple.fr", "la nouvelle invitation passe par le nouveau");

    banc.get_by_label("Settings").click();
    banc.run_steps(3);
    remplacer(&mut banc, "Relay server", " ");
    banc.get_by_label("Save").click();
    banc.run_steps(3);
    assert_eq!(garde().relais, RELAIS_PAR_DEFAUT, "vide, on revient au relais d'origine");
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
    banc.get_by_label("Settings").click();
    avancer(&mut banc, Duration::from_millis(400));
    apercu(&mut banc, "22-petit-reglages");
    for section in ["Privacy", "Notifications", "Passcode", "About"] {
        banc.get_by_label(section).scroll_to_me();
        avancer(&mut banc, Duration::from_millis(300));
        banc.get_by_label(section).click();
        avancer(&mut banc, Duration::from_millis(500));
        apercu(&mut banc, &format!("22-petit-{}", section.to_lowercase()));
    }
    banc.get_by_label("Messages").click();
    avancer(&mut banc, Duration::from_millis(200));
    banc.get_by_label("Address: Élise").click();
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
    banc.get_by_label("Manage My group").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "29-fiche-du-groupe");
    banc.get_by_label("Élise, unverified").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "30-fiche-a-verifier");

    let bonne = Adresse::de_cle(&[1; 32]).to_string();
    taper(&mut banc, "Address they gave you", &bonne[..40]);
    banc.get_by_label("Verify").click();
    banc.run_steps(3);
    banc.get_by_label("This address is incomplete or has a typo.");
    remplacer(&mut banc, "Address they gave you", &Adresse::de_cle(&[2; 32]).to_string());
    banc.get_by_label("Verify").click();
    banc.run_steps(3);
    banc.get_by_label_contains("That's not the same address");
    assert!(banc.query_by_label_contains("I compared them").is_none());
    avancer(&mut banc, Duration::from_millis(200));
    apercu(&mut banc, "31-mauvaise-adresse");
    assert!(!relire(dossier.path()).verifie(&[1; 32]));

    remplacer(&mut banc, "Address they gave you", &bonne);
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    banc.get_by_label_contains("Address verified.");
    avancer(&mut banc, Duration::from_millis(200));
    apercu(&mut banc, "32-adresse-verifiee");
    assert!(relire(dossier.path()).verifie(&[1; 32]));
    banc.key_press(Key::Escape);
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "33-liste-verifiee");

    // La confiance survit à une déconnexion, mais pas à un changement de nom : la marque dirait sinon « c'est bien lui » d'un autre.
    evenements.send(Evenement::Depart { id: [1; 8] }).unwrap();
    evenements.send(arrivee(1, "Élise")).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Élise joined the group, address verified");
    evenements.send(Evenement::Depart { id: [1; 8] }).unwrap();
    evenements.send(arrivee(1, "Élise B")).unwrap();
    banc.run_steps(3);
    banc.get_by_label_contains("Élise B joined the group. You verified this address under another name, Élise.");
    assert!(!relire(dossier.path()).verifie(&[1; 32]));

    let moi = Adresse::de_cle(&relire(dossier.path()).cle_publique);
    banc.get_by_label(&format!("Me, {}", moi.courte())).click();
    avancer(&mut banc, Duration::from_millis(300));
    banc.get_by_label(&moi.to_string());
    apercu(&mut banc, "34-mon-adresse");
    banc.get_by_label("Copy my address").click();
    banc.run_steps(3);
    banc.get_by_label("Address copied");
}

#[test]
fn changer_de_code() {
    for (largeur, nom) in [(980.0, "18-code-change"), (375.0, "19-petit-code-change")] {
        let dossier = tempfile::tempdir().unwrap();
        let (mut banc, _evenements, _ordres) = converser(dossier.path(), largeur, 640.0);
        banc.get_by_label("Settings").click();
        avancer(&mut banc, Duration::from_millis(300));
        // Dans une petite fenêtre, la rangée des sections défile : « Passcode » n'y est pas encore à l'écran.
        banc.get_by_label("Passcode").scroll_to_me();
        avancer(&mut banc, Duration::from_millis(600));
        banc.get_by_label("Passcode").click();
        avancer(&mut banc, Duration::from_millis(300));
        let neuf = "hangar tambour pluie";
        let essayer = |banc: &mut Banc, ancien: &str, nouveau: &str, encore: &str| {
            for (champ, valeur) in [("Current passcode", ancien), ("New passcode", nouveau), ("New passcode again", encore)] {
                remplacer(banc, champ, valeur);
            }
            banc.get_by_label("Change passcode").click();
            banc.run_steps(3);
        };
        essayer(&mut banc, CODE, "soleil marseille", "soleil marseille");
        banc.get_by_label_contains("Too easy to guess. Use at least three random words");
        essayer(&mut banc, CODE, neuf, "hangar tambour");
        banc.get_by_label_contains("don't match");
        essayer(&mut banc, neuf, neuf, neuf);
        banc.get_by_label_contains("The current passcode is wrong");
        assert!(Coffre::ouvrir(&dossier.path().join("coffre.aparte"), CODE).is_ok());
        essayer(&mut banc, CODE, neuf, neuf);
        banc.get_by_label_contains("Any copy of this drive made before still opens with the old one");
        avancer(&mut banc, Duration::from_millis(300));
        apercu(&mut banc, nom);
        assert!(Coffre::ouvrir(&dossier.path().join("coffre.aparte"), neuf).is_ok());
    }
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
    banc.get_by_label("Address: Élise").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "35-fiche-usurpe");
    banc.get_by_label("I compared them, they match").click();
    banc.run_steps(3);
    assert!(relire(dossier.path()).verifie(&[9; 32]));
    banc.key_press(Key::Escape);
    banc.run_steps(3);
    assert!(banc.query_by_label("Élise, different address").is_none());
}

#[test]
fn celui_qui_invite_est_verifie_d_office() {
    let dossier = tempfile::tempdir().unwrap();
    let mut avec_invitation = contenu("Norman");
    avec_invitation.groupes[0].inviteur = Some(Adresse::de_cle(&[4; 32]));
    let coffre = Coffre::creer(&dossier.path().join("coffre.aparte"), CODE, avec_invitation).unwrap();
    let mut banc = lancer(dossier.path(), 980.0, 720.0);
    let (reseau, evenements, _ordres) = Reseau::factice();
    banc.state_mut().ecran = Ecran::Conversation(Box::new(discuter(&banc.ctx, coffre, vec![reseau])));
    evenements.send(arrivee(3, "Inconnu")).unwrap();
    evenements.send(arrivee(4, "Zina")).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Inconnu joined the group");
    banc.get_by_label("Zina joined the group. Their address is the one from your invite");
    let relu = relire(dossier.path());
    assert!(relu.verifie(&[4; 32]) && !relu.verifie(&[3; 32]) && relu.groupes[0].inviteur.is_none());
}

fn pixels(largeur: usize, hauteur: usize) -> Arc<ColorImage> {
    let octets: Vec<u8> = (0..largeur * hauteur)
        .flat_map(|i| {
            let (x, y) = (i % largeur, i / largeur);
            let canal = y > hauteur * 2 / 3;
            let fenetre = !canal && (x / 90).is_multiple_of(2) && (y / 70).is_multiple_of(2);
            if fenetre { [232, 190, 104] } else if canal { [26, 52, 66] } else { [92, 78, 70] }
        })
        .collect();
    Arc::new(ColorImage::from_rgb([largeur, hauteur], &octets))
}

fn enregistrer_image(chemin: &Path, largeur: u32, hauteur: u32) {
    let pixels = pixels(largeur as usize, hauteur as usize);
    let octets = pixels.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
    image::RgbImage::from_raw(largeur, hauteur, octets).unwrap().save(chemin).unwrap();
}

#[test]
fn choisir_et_envoyer_une_image() {
    indiquer_executable(env!("CARGO_BIN_EXE_aparte"));
    let dossier = tempfile::tempdir().unwrap();
    std::fs::create_dir(dossier.path().join("Vacances")).unwrap();
    std::fs::create_dir(dossier.path().join("vide")).unwrap();
    enregistrer_image(&dossier.path().join("portail du canal.png"), 1800, 1200);
    std::fs::write(dossier.path().join("fausse.jpg"), b"pas une image").unwrap();
    std::fs::write(dossier.path().join("notes.txt"), b"rien").unwrap();
    for n in 0..500 {
        std::fs::write(dossier.path().join("Vacances").join(format!("photo {n:03} avec un nom vraiment très long pour voir s'il se coupe bien.jpg")), b"").unwrap();
    }
    let (mut banc, evenements, ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(arrivee(2, "Zina")).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Send an image").click();
    jusqua(&mut banc, |b| b.query_by_label("portail du canal.png").is_some());
    assert!(banc.query_by_label("notes.txt").is_none() && banc.query_by_label("coffre.aparte").is_none());
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "40-image-choix");

    banc.get_by_label("Vacances").click();
    jusqua(&mut banc, |b| b.query_by_label_contains("photo 000").is_some());
    avancer(&mut banc, Duration::from_millis(200));
    apercu(&mut banc, "41-image-500-fichiers");
    assert!(banc.query_by_label_contains("photo 400").is_none(), "la liste ne doit dessiner que ce qui se voit");
    banc.get_by_label("Parent folder").click();
    jusqua(&mut banc, |b| b.query_by_label("vide").is_some());
    banc.get_by_label("vide").click();
    jusqua(&mut banc, |b| b.query_by_label("No images in this folder.").is_some());
    apercu(&mut banc, "42-image-dossier-vide");
    banc.get_by_label("Parent folder").click();
    jusqua(&mut banc, |b| b.query_by_label("fausse.jpg").is_some());
    banc.get_by_label("fausse.jpg").click();
    jusqua(&mut banc, |b| b.query_by_label_contains("Can't read this image").is_some());
    avancer(&mut banc, Duration::from_millis(200));
    apercu(&mut banc, "43-image-refusee");

    banc.get_by_label("portail du canal.png").click();
    jusqua(&mut banc, |b| b.query_by_label("Send image").is_some());
    avancer(&mut banc, Duration::from_millis(200));
    apercu(&mut banc, "44-image-relecture");
    banc.get_by_label("Send image").click();
    banc.run_steps(3);
    let Ok(Ordre::Image { id, jpeg }) = ordres.try_recv() else { panic!("aucune image n'est partie") };
    assert!(jpeg.starts_with(&[0xFF, 0xD8]));
    evenements.send(Evenement::Parti { id, chiffre: vec![], destinataires: vec![[1; 8], [2; 8]] }).unwrap();
    evenements.send(Evenement::Transfert { de: None, id, part: 0.4 }).unwrap();
    evenements.send(Evenement::Transfert { de: Some([1; 8]), id: 77, part: 0.55 }).unwrap();
    avancer(&mut banc, Duration::from_millis(400));
    apercu(&mut banc, "45-image-en-route");
    for de in [[1; 8], [2; 8]] {
        evenements.send(Evenement::Recu { de, id }).unwrap();
    }
    evenements.send(Evenement::Transfert { de: None, id, part: 1.0 }).unwrap();
    evenements.send(Evenement::Image { de: [1; 8], id: 77, pixels: Some(pixels(700, 1000)), chiffre: (0..=255).collect() }).unwrap();
    banc.run_steps(2);
    avancer(&mut banc, Duration::from_millis(110));
    apercu(&mut banc, "46-image-dechiffrement");
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "47-image-recue");
    banc.input_mut().focused = false;
    avancer(&mut banc, Duration::from_millis(500));
    apercu(&mut banc, "48-image-brouillee");
    banc.input_mut().focused = true;
    avancer(&mut banc, Duration::from_millis(500));

    banc.get_by_label("Enlarge the image from Élise").click();
    avancer(&mut banc, Duration::from_millis(300));
    banc.get_by_label("Close the image");
    apercu(&mut banc, "49-image-agrandie");
    // L'image ouverte en grand disparaît aussi quand quelqu'un brûle tout.
    evenements.send(Evenement::Efface { par: [2; 8] }).unwrap();
    banc.run_steps(3);
    assert!(banc.query_by_label("Close the image").is_none() && banc.query_by_label_contains("Enlarge the image").is_none());
}

#[test]
fn images_collees_interrompues_et_en_petit() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, ordres) = converser(dossier.path(), 375.0, 640.0);
    // Seul dans le salon, coller une image n'ouvre rien.
    banc.input_mut().events.push(Event::PasteImage(pixels(300, 200)));
    banc.run_steps(3);
    assert!(banc.query_by_label("Send image").is_none());
    evenements.send(arrivee(1, "Élise")).unwrap();
    banc.run_steps(3);
    banc.input_mut().events.push(Event::PasteImage(pixels(300, 200)));
    jusqua(&mut banc, |b| b.query_by_label("Send image").is_some());
    avancer(&mut banc, Duration::from_millis(200));
    apercu(&mut banc, "50-petit-relecture");
    banc.get_by_label("Pick another image").click();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "51-petit-choix");
    banc.input_mut().events.push(Event::PasteImage(pixels(900, 300)));
    jusqua(&mut banc, |b| b.query_by_label("Send image").is_some());
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    assert!(matches!(ordres.try_recv(), Ok(Ordre::Image { .. })));
    evenements.send(Evenement::Image { de: [1; 8], id: 5, pixels: Some(pixels(1600, 90)), chiffre: vec![] }).unwrap();
    evenements.send(Evenement::Image { de: [1; 8], id: 6, pixels: None, chiffre: vec![] }).unwrap();
    evenements.send(Evenement::Transfert { de: Some([1; 8]), id: 7, part: 0.3 }).unwrap();
    avancer(&mut banc, Duration::from_millis(900));
    banc.get_by_label("Unreadable image, rejected");
    apercu(&mut banc, "52-petit-images");
    evenements.send(Evenement::Depart { id: [1; 8] }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Image interrupted");

    evenements.send(arrivee(1, "Élise")).unwrap();
    for n in 100..130 {
        evenements.send(Evenement::Image { de: [1; 8], id: n, pixels: Some(pixels(40, 40)), chiffre: vec![] }).unwrap();
    }
    banc.run_steps(3);
    assert_eq!(banc.query_all_by_label("Enlarge the image from Élise").count(), 16, "trop d'images gardées en mémoire");
}
