//! Chaque test rejoue une attaque qui a réussi contre la première version, ou une limite qu'un membre, un relais
//! ou un passant malveillant chercherait à franchir.

mod commun;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::MetadataExt;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use aparte::adresse::Adresse;
use aparte::coffre::{CONNUS_MAX, Coffre};
use aparte::reseau::{Evenement, Lien, Ordre, Reseau};
use aparte::salon::{cle_partagee, identifiant};
use aparte::session::{MORCEAU, Paquet, Recu, Reference, Session};
use aparte::ui::Ecran;
use base64::Engine;
use commun::*;
use eframe::egui::{Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};
use tungstenite::Message as Trame;
use tungstenite::stream::MaybeTlsStream;

fn verrouille(banc: &Banc) -> bool {
    matches!(banc.state().ecran, Ecran::Deverrouillage(_))
}

fn usurpe(banc: &Banc) -> bool {
    let Ecran::Conversation(conversation) = &banc.state().ecran else { panic!("pas dans la conversation") };
    conversation.fil().unwrap().presents.last().unwrap().usurpe
}

fn annuler(banc: &mut Banc) {
    for _ in 0..5 {
        banc.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        banc.run_steps(3);
    }
}

fn valeur(banc: &Banc, nom: &str) -> String {
    champ(banc, nom).accesskit_node().value().unwrap_or_default()
}

#[test]
fn annuler_ne_retape_pas_le_code() {
    let dossier = tempfile::tempdir().unwrap();
    Coffre::creer(&dossier.path().join("coffre.aparte"), CODE, contenu("Norman")).unwrap();
    let mut banc = lancer(dossier.path(), 980.0, 720.0);
    taper(&mut banc, "Passcode", CODE);
    // Il faut plus d'une seconde sans frappe pour qu'egui retienne le texte.
    banc.run_steps(80);
    banc.key_press(Key::Enter);
    jusqua(&mut banc, |b| matches!(b.state().ecran, Ecran::Conversation(_)));
    banc.get_by_label("Lock").click();
    jusqua(&mut banc, verrouille);
    banc.run_steps(30);
    annuler(&mut banc);
    assert_eq!(valeur(&banc, "Passcode"), "", "le code est revenu sans être retapé");
    banc.key_press(Key::Enter);
    std::thread::sleep(Duration::from_secs(2));
    banc.run_steps(5);
    assert!(verrouille(&banc), "le coffre s'est rouvert sans le code");
}

#[test]
fn annuler_ne_ramene_pas_un_message_brule() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    banc.run_steps(3);
    taper(&mut banc, "Message", "planque rue des Tanneurs");
    banc.run_steps(80);
    banc.key_press(Key::Enter);
    banc.run_steps(5);
    annuler(&mut banc);
    assert_eq!(valeur(&banc, "Message"), "", "un message envoyé est revenu dans la saisie");
    banc.get_by_label("Burn").click();
    banc.run_steps(30);
    banc.get_by_label("Burn for everyone").click();
    banc.run_steps(30);
    annuler(&mut banc);
    assert_eq!(valeur(&banc, "Message"), "", "un message brûlé est revenu dans la saisie");
}

#[test]
fn prendre_le_nom_d_un_autre_se_voit_toujours() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    for (n, pseudo) in [(1, "Élise"), (9, "Passant")] {
        evenements.send(arrivee(n, pseudo)).unwrap();
        evenements.send(Evenement::Depart { id: [n; 8] }).unwrap();
    }
    // Un membre déjà vu revient sous un autre nom, avec ou sans lettres jumelles, ou sous celui de l'utilisateur.
    for nom in ["Élise", "Elise", "ÉLlSE", "Norman", "N0rman", "moi"] {
        evenements.send(arrivee(9, nom)).unwrap();
        banc.run_steps(2);
        assert!(usurpe(&banc), "« {nom} » passe sans alerte");
        evenements.send(Evenement::Depart { id: [9; 8] }).unwrap();
    }
    // Il entre sous son nom, puis en change, puis brûle tout pour effacer la ligne qui le trahit.
    evenements.send(arrivee(9, "Passant")).unwrap();
    banc.run_steps(2);
    assert!(!usurpe(&banc));
    evenements.send(arrivee(9, "Élise")).unwrap();
    banc.run_steps(2);
    assert!(usurpe(&banc), "un changement de pseudo passe sans alerte");
    evenements.send(Evenement::Efface { par: [9; 8] }).unwrap();
    banc.run_steps(2);
    banc.get_by_label_contains("Passant is now using the name Élise");
    evenements.send(Evenement::Depart { id: [9; 8] }).unwrap();
    evenements.send(arrivee(1, "Élise")).unwrap();
    banc.run_steps(2);
    assert!(!usurpe(&banc), "la vraie Élise est accusée à tort");
}

#[test]
fn la_confiance_ne_couvre_pas_un_nom_vole() {
    let dossier = tempfile::tempdir().unwrap();
    let mut initial = contenu("Norman");
    initial.groupes[0].inviteur = Some(Adresse::de_cle(&[4; 32]));
    initial.retenir([1; 32], "Élise", Some(true));
    initial.retenir([2; 32], "Zina", Some(true));
    let coffre = Coffre::creer(&dossier.path().join("coffre.aparte"), CODE, initial).unwrap();
    let mut banc = lancer(dossier.path(), 980.0, 720.0);
    let (reseau, evenements, _ordres) = Reseau::factice();
    banc.state_mut().ecran = Ecran::Conversation(Box::new(discuter(&banc.ctx, coffre, vec![reseau])));
    evenements.send(arrivee(4, "Élise")).unwrap();
    banc.run_steps(3);
    assert!(usurpe(&banc), "celui qui invite peut se faire passer pour un contact vérifié");
    evenements.send(arrivee(2, "Élise")).unwrap();
    banc.run_steps(3);
    assert!(usurpe(&banc), "un contact vérifié peut prendre le nom d'un autre");
}

#[test]
fn une_foule_d_inconnus_ne_remplit_pas_le_coffre() {
    let dossier = tempfile::tempdir().unwrap();
    let chemin = dossier.path().join("coffre.aparte");
    let mut coffre = Coffre::creer(&chemin, CODE, contenu("Norman")).unwrap();
    coffre.contenu.retenir([1; 32], "Élise", Some(true));
    coffre.contenu.retenir([2; 32], "Zina", None);
    for n in 0..24_000u32 {
        let mut cle = [200; 32];
        cle[..4].copy_from_slice(&n.to_le_bytes());
        coffre.contenu.retenir(cle, &"W".repeat(24), None);
    }
    coffre.enregistrer().unwrap();
    let relu = Coffre::ouvrir(&chemin, CODE).unwrap();
    assert_eq!(relu.contenu.connus.len(), CONNUS_MAX);
    assert!(relu.contenu.verifie(&[1; 32]) && relu.contenu.connus.iter().any(|c| c.pseudo == "Zina"), "un ancien contact a été chassé");
}

#[test]
fn une_foule_d_inconnus_est_signalee_une_fois() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    for n in 0..=CONNUS_MAX as u32 {
        let (mut id, mut cle) = ([0; 8], [200; 32]);
        id[..4].copy_from_slice(&n.to_le_bytes());
        cle[..4].copy_from_slice(&n.to_le_bytes());
        evenements.send(Evenement::Arrivee { id, cle, pseudo: format!("Passant {n}") }).unwrap();
        evenements.send(Evenement::Depart { id }).unwrap();
    }
    evenements.send(arrivee(1, "Zina")).unwrap();
    banc.run_steps(3);
    assert_eq!(banc.query_all_by_label_contains("Too many strangers came through").count(), 1);
}

#[test]
fn une_alerte_ne_se_noie_pas_sous_les_messages() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(arrivee(9, "Elise")).unwrap();
    for _ in 0..30 {
        evenements.send(message(9, &"🔥".repeat(4000))).unwrap();
    }
    for _ in 0..600 {
        evenements.send(message(9, "spam")).unwrap();
    }
    banc.run_steps(3);
    banc.get_by_label_contains("with a name you know");
}

#[test]
fn une_image_ne_remplace_pas_un_message_deja_lu() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(numerote(1, 1, "Rendez-vous à midi")).unwrap();
    evenements.send(Evenement::Transfert { de: Some([1; 8]), id: 1, part: 0.5 }).unwrap();
    evenements.send(Evenement::Image { de: [1; 8], id: 1, pixels: None, chiffre: Vec::new() }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Rendez-vous à midi");
    assert!(banc.query_by_label("Unreadable image, rejected").is_none(), "un numéro a servi deux fois");
}

/// L'image annoncée n'arrive jamais : son numéro resservait à un message, que la même annonce pouvait ensuite faire disparaître.
#[test]
fn un_message_ne_prend_pas_le_numero_d_une_image_en_route() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(Evenement::Transfert { de: Some([1; 8]), id: 1, part: 0.5 }).unwrap();
    evenements.send(numerote(1, 1, "À la place de l'image")).unwrap();
    banc.run_steps(3);
    assert!(banc.query_by_label("À la place de l'image").is_none());
    evenements.send(Evenement::Image { de: [1; 8], id: 1, pixels: None, chiffre: Vec::new() }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Unreadable image, rejected");
}

/// Mallory pose une question anodine, attend la réponse, puis renvoie une autre question sous le même numéro.
#[test]
fn un_numero_repris_ne_change_pas_ce_que_cite_une_reponse() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Mallory")).unwrap();
    evenements.send(arrivee(2, "Bob")).unwrap();
    evenements.send(numerote(1, 50, "Tu aimes les chats ?")).unwrap();
    evenements.send(Evenement::Message { de: [2; 8], id: 7, texte: "oui".into(), reponse: Some(Reference { auteur: [1; 32], id: 50 }), chiffre: Vec::new() }).unwrap();
    evenements.send(numerote(1, 50, "Tu as volé l'argent ?")).unwrap();
    // Le même numéro chez quelqu'un d'autre reste permis : il est choisi au hasard, sans se concerter.
    evenements.send(numerote(2, 50, "Moi aussi")).unwrap();
    banc.run_steps(3);
    banc.get_by_label("In reply to Mallory: Tu aimes les chats ?");
    assert!(banc.query_by_label("Tu as volé l'argent ?").is_none());
    banc.get_by_label("Moi aussi");
}

/// Mallory fait vérifier son adresse sous son nom, part, puis revient sous un nom que personne n'a encore porté.
#[test]
fn la_marque_de_verification_ne_suit_pas_un_changement_de_nom() {
    let dossier = tempfile::tempdir().unwrap();
    let mut initial = contenu("Norman");
    initial.groupes[0].inviteur = Some(Adresse::de_cle(&[4; 32]));
    initial.retenir([1; 32], "Mallory", Some(true));
    initial.retenir([2; 32], "Zina", Some(true));
    let coffre = Coffre::creer(&dossier.path().join("coffre.aparte"), CODE, initial).unwrap();
    let mut banc = lancer(dossier.path(), 980.0, 720.0);
    let (reseau, evenements, _ordres) = Reseau::factice();
    banc.state_mut().ecran = Ecran::Conversation(Box::new(discuter(&banc.ctx, coffre, vec![reseau])));
    let verifie = |banc: &Banc, n: u8| {
        let Ecran::Conversation(conversation) = &banc.state().ecran else { panic!("pas dans la conversation") };
        conversation.coffre().contenu.verifie(&[n; 32])
    };
    evenements.send(arrivee(1, "Bob")).unwrap();
    banc.run_steps(3);
    banc.get_by_label_contains("You verified this address under another name, Mallory");
    assert!(!verifie(&banc, 1), "Mallory garde la marque sous le nom de Bob");
    evenements.send(arrivee(2, "zina")).unwrap();
    banc.run_steps(3);
    banc.get_by_label("zina joined the group, address verified");
    evenements.send(arrivee(2, "Alice")).unwrap();
    banc.run_steps(3);
    banc.get_by_label_contains("zina, whose address you verified, now goes by Alice");
    assert!(!verifie(&banc, 2));
    evenements.send(arrivee(4, "Karim")).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Karim joined the group. Their address is the one from your invite");
}

#[test]
fn le_brulage_d_un_autre_ne_fait_pas_oublier_les_absents() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, ordres) = converser(dossier.path(), 980.0, 720.0);
    let bruler = |banc: &mut Banc| {
        banc.get_by_label("Burn").click();
        banc.run_steps(3);
        banc.get_by_label("Burn for everyone").click();
        banc.run_steps(3);
        ordres.try_iter().find_map(|o| if let Ordre::Effacer { chez } = o { Some(chez) } else { None }).unwrap()
    };
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(arrivee(2, "Bob")).unwrap();
    evenements.send(Evenement::Depart { id: [2; 8] }).unwrap();
    banc.run_steps(3);
    bruler(&mut banc);
    evenements.send(Evenement::EffaceChez { cle: [1; 32] }).unwrap();
    evenements.send(Evenement::Efface { par: [1; 8] }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("You burned the conversation. Not confirmed yet by Bob");
    assert!(bruler(&mut banc).contains(&[2; 32]), "Bob garderait tout à son retour");
    for n in [1, 2] {
        evenements.send(Evenement::EffaceChez { cle: [n; 32] }).unwrap();
    }
    banc.run_steps(3);
    banc.get_by_label("You burned the conversation, for everyone");
}

#[test]
fn un_imposteur_verifie_par_erreur_redevient_suspect() {
    let mut carnet = contenu("Norman");
    carnet.retenir([1; 32], "Bob", None);
    carnet.retenir([9; 32], "Bob", Some(true));
    assert!(!carnet.usurpe(&[9; 32], "Bob"));
    carnet.douter(&[9; 32]);
    assert!(carnet.usurpe(&[9; 32], "Bob"), "retirer la vérification laisse l'imposteur tranquille");
    assert!(!carnet.usurpe(&[1; 32], "Bob"), "le vrai Bob est accusé à tort");
    carnet.retenir([3; 32], "Zina", Some(true));
    carnet.douter(&[3; 32]);
    assert!(!carnet.verifie(&[3; 32]) && !carnet.usurpe(&[3; 32], "Zina"), "sans homonyme, le contact reste connu");
    let copie = carnet.cle_publique;
    assert!(carnet.usurpe(&copie, "Zina") && !carnet.usurpe(&copie, "Norman"), "une copie de la clé prend le nom d'un contact");
}

#[test]
fn une_rafale_de_pseudos_n_use_pas_la_cle() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, _ordres) = converser(dossier.path(), 980.0, 720.0);
    let fichier = || std::fs::metadata(dossier.path().join("coffre.aparte")).unwrap().ino();
    let (mut avant, mut ecritures) = (fichier(), 0);
    for i in 0..60 {
        evenements.send(arrivee(1, &format!("A{i}"))).unwrap();
        banc.step();
        let apres = fichier();
        ecritures += u32::from(apres != avant);
        avant = apres;
    }
    assert_eq!(ecritures, 0, "chaque changement de pseudo écrit sur la clé");
    banc.get_by_label("Lock").click();
    banc.run_steps(3);
    assert_ne!(fichier(), avant, "les contacts en attente sont perdus au verrouillage");
}

#[test]
fn une_trame_fausse_ne_coupe_que_son_auteur() {
    let (relais, secret) = (Relais::lancer(18801), [9; 32]);
    let (victime, _) = entrer(&relais.1, "Victime", secret);
    connecte(&victime);
    let (amie, _) = entrer(&relais.1, "Amie", secret);
    attendre(&victime, arrive("Amie"));
    let mut pirate = Pirate::entrer(&relais.1, secret, &contenu("Pirate").cle_privee);
    pirate.saluer("Pirate");
    let (id, _) = attendre(&victime, arrive("Pirate"));
    pirate.casser();
    let suite = attendre(&victime, |e| matches!(e, Evenement::Rompu { .. } | Evenement::Lien(_)).then(|| e.clone()));
    assert_eq!(suite, Evenement::Rompu { id }, "une trame fausse coupe la victime de tout le salon");
    amie.ordonner(Ordre::Envoyer { id: 1, texte: "toujours là ?".into(), reponse: None });
    attendre(&victime, |e| matches!(e, Evenement::Message { id: 1, .. }).then_some(()));
}

#[test]
fn une_cle_n_a_qu_une_session() {
    let (relais, secret) = (Relais::lancer(18802), [10; 32]);
    let (victime, _) = entrer(&relais.1, "Victime", secret);
    connecte(&victime);
    let cle = contenu("Mallory").cle_privee;
    let mut ancienne = Pirate::entrer(&relais.1, secret, &cle);
    ancienne.saluer("Mallory");
    attendre(&victime, arrive("Mallory"));
    let mut nouvelle = Pirate::entrer(&relais.1, secret, &cle);
    nouvelle.saluer("Mallory");
    attendre(&victime, arrive("Mallory"));
    drop(nouvelle);
    attendre(&victime, |e| matches!(e, Evenement::Depart { .. }).then_some(()));
    victime.ordonner(Ordre::Envoyer { id: 7, texte: "il est parti".into(), reponse: None });
    let lecteurs = attendre(&victime, |e| if let Evenement::Parti { id: 7, destinataires, .. } = e { Some(destinataires.clone()) } else { None });
    assert!(lecteurs.is_empty(), "un membre affiché parti lit encore");
    while let Some(paquet) = ancienne.ecouter(Duration::from_millis(400)) {
        assert!(!matches!(paquet, Paquet::Message { .. }), "l'ancienne session a reçu {paquet:?}");
    }
}

#[test]
fn un_bavard_est_ignore_sans_couper_la_victime() {
    let (relais, secret) = (Relais::lancer(18803), [11; 32]);
    let (victime, _) = entrer(&relais.1, "Victime", secret);
    connecte(&victime);
    let debut = Instant::now();
    let mut pirates: Vec<_> = (0..3)
        .map(|n| {
            let mut pirate = Pirate::entrer(&relais.1, secret, &contenu("Pirate").cle_privee);
            pirate.saluer(&format!("Pirate {n}"));
            pirate
        })
        .collect();
    for tour in 0..150 {
        for pirate in &mut pirates {
            pirate.dire(&Paquet::Message { id: tour, texte: "spam".into(), reponse: None });
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    std::thread::sleep(Duration::from_millis(500));
    let recus: Vec<_> = victime.evenements.try_iter().collect();
    let messages = recus.iter().filter(|e| matches!(e, Evenement::Message { .. })).count();
    // Une machine lente étale l'envoi : chaque pirate a droit à 20 messages d'un coup, puis 3 par seconde.
    let permis = 3 * (20 + (3.0 * debut.elapsed().as_secs_f32()).ceil() as usize);
    assert!((30..=permis).contains(&messages), "{messages} messages acceptés sur 450, {permis} permis");
    assert_eq!(recus.iter().filter(|e| matches!(e, Evenement::TropBavard { .. })).count(), 3);
    assert!(!recus.iter().any(|e| matches!(e, Evenement::Lien(_))), "la victime a été coupée");
}

/// Le relais laisse ici entrer le même membre sans fin : c'est à l'appli de ne pas dépasser son propre débit.
#[test]
fn des_reconnexions_sans_fin_ne_font_pas_exclure_la_victime() {
    let secret = [22; 32];
    let ecoute = TcpListener::bind("127.0.0.1:0").unwrap();
    let adresse = format!("ws://{}", ecoute.local_addr().unwrap());
    let (signal, compte) = mpsc::channel();
    std::thread::spawn(move || {
        let mut prise = tungstenite::accept(ecoute.accept().unwrap().0).unwrap();
        prise.get_ref().set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        prise.send(Trame::text(r#"{"type":"bienvenue","presents":[]}"#)).unwrap();
        let cle_privee = contenu("Pirate").cle_privee;
        let (debut, mut recues) = (Instant::now(), 0);
        for tour in 0..300u32 {
            let id: [u8; 8] = std::array::from_fn(|i| if i < 4 { tour.to_le_bytes()[i] } else { 1 });
            let hexa: String = id.iter().map(|o| format!("{o:02x}")).collect();
            prise.send(Trame::text(format!(r#"{{"type":"arrivee","id":"{hexa}"}}"#))).unwrap();
            let (mut session, appel) = Session::appeler(&cle_privee, &cle_partagee(&secret)).unwrap();
            prise.send(Trame::Binary([&id[..], &appel].concat().into())).unwrap();
            while let Ok(trame) = prise.read() {
                let Trame::Binary(trame) = trame else { continue };
                recues += 1;
                if trame[..8] == id && let Ok(Recu::Poignee { reponse: Some(reponse), .. }) = session.recevoir(&trame[8..]) {
                    prise.send(Trame::Binary([&id[..], &reponse].concat().into())).unwrap();
                }
            }
            prise.send(Trame::text(format!(r#"{{"type":"depart","id":"{hexa}"}}"#))).unwrap();
        }
        signal.send((recues, debut.elapsed())).unwrap();
    });
    let (_victime, _) = entrer(&adresse, "Victime", secret);
    let (recues, duree) = compte.recv_timeout(Duration::from_secs(60)).unwrap();
    println!("{recues} trames envoyées par la victime en {duree:?} pour 300 reconnexions");
    assert!(recues >= 40, "les premiers arrivants doivent pouvoir entrer");
    assert!(f32::from(recues as u16) <= 84.0 + 9.0 * duree.as_secs_f32(), "la victime répond sans limite");
}

/// Un relais qui ment : il annonce ce qu'il veut, et tient lui-même le rôle d'un membre qui a le secret.
#[test]
fn un_faux_relais_ne_remplace_pas_un_membre() {
    let secret = [12; 32];
    let ecoute = TcpListener::bind("127.0.0.1:0").unwrap();
    let adresse = format!("ws://{}", ecoute.local_addr().unwrap());
    let (signal, suite) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut prise = tungstenite::accept(ecoute.accept().unwrap().0).unwrap();
        prise.send(Trame::text(r#"{"type":"bienvenue","presents":["0101010101010101"]}"#)).unwrap();
        let mut session = Session::attendre(&contenu("Alice").cle_privee, &cle_partagee(&secret)).unwrap();
        loop {
            let Trame::Binary(trame) = prise.read().unwrap() else { continue };
            let Recu::Poignee { reponse, ouverte } = session.recevoir(&trame[8..]).unwrap() else { continue };
            if let Some(reponse) = reponse {
                prise.send(Trame::Binary([&[1; 8], &reponse[..]].concat().into())).unwrap();
            }
            if ouverte {
                break;
            }
        }
        let bonjour = session.envoyer(&Paquet::Bonjour { pseudo: "Alice".into(), images: true, gestes: true }).unwrap();
        prise.send(Trame::Binary([&[1; 8], &bonjour[..]].concat().into())).unwrap();
        for annonce in suite {
            prise.send(Trame::text(annonce)).unwrap();
        }
    });
    let (victime, _) = entrer(&adresse, "Victime", secret);
    let (id, _) = attendre(&victime, arrive("Alice"));
    signal.send(r#"{"type":"arrivee","id":"0101010101010101"}"#.into()).unwrap();
    let suite = attendre(&victime, |e| matches!(e, Evenement::Depart { .. } | Evenement::Lien(_)).then(|| e.clone()));
    assert_eq!(suite, Evenement::Depart { id }, "la session d'Alice a été remplacée en silence");
    signal.send(r#"{"type":"bienvenue","presents":[]}"#.into()).unwrap();
    attendre(&victime, |e| matches!(e, Evenement::Lien(Lien::Coupe { .. })).then_some(()));
}

#[test]
fn bruler_hors_ligne_atteint_les_absents_a_leur_retour() {
    let (relais, secret) = (Relais::lancer(18804), [13; 32]);
    let adresse = relais.1.clone();
    let (alice, _) = entrer(&adresse, "Alice", secret);
    connecte(&alice);
    let (bob, cle_bob) = entrer(&adresse, "Bob", secret);
    attendre(&alice, arrive("Bob"));
    drop(relais);
    attendre(&alice, |e| matches!(e, Evenement::Lien(Lien::Coupe { .. })).then_some(()));
    alice.ordonner(Ordre::Effacer { chez: vec![cle_bob] });
    let _relais = Relais::lancer(18804);
    attendre(&bob, |e| matches!(e, Evenement::Efface { .. }).then_some(()));
    attendre(&alice, |e| (*e == Evenement::EffaceChez { cle: cle_bob }).then_some(()));
}

fn photo(largeur: usize, hauteur: usize) -> Vec<u8> {
    let mut graine = 7u32;
    let octets: Vec<u8> = (0..largeur * hauteur * 3)
        .map(|_| {
            graine = graine.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (graine >> 24) as u8
        })
        .collect();
    let pixels = eframe::egui::ColorImage::from_rgb([largeur, hauteur], &octets);
    aparte::photo::preparer(aparte::photo::Source::Pixels(pixels.into())).unwrap().jpeg
}

fn image_recue(e: &Evenement) -> Option<Option<[usize; 2]>> {
    if let Evenement::Image { pixels, .. } = e { Some(pixels.as_ref().map(|p| p.resolution())) } else { None }
}

#[test]
fn une_image_arrive_entiere_a_onze_membres_sans_rien_couper() {
    let (relais, secret) = (Relais::lancer(18805), [14; 32]);
    let (alice, _) = entrer(&relais.1, "Alice", secret);
    connecte(&alice);
    let membres: Vec<_> = (0..11)
        .map(|n| {
            let (membre, _) = entrer(&relais.1, &format!("Membre {n}"), secret);
            attendre(&alice, arrive(&format!("Membre {n}")));
            membre
        })
        .collect();
    let jpeg = photo(1500, 1000);
    assert!(jpeg.len() > 400 * 1024, "{} octets, trop petit pour éprouver le débit", jpeg.len());
    let debut = Instant::now();
    alice.ordonner(Ordre::Image { id: 1, jpeg });
    std::thread::sleep(Duration::from_millis(600));
    alice.ordonner(Ordre::Envoyer { id: 2, texte: "pendant ce temps".into(), reponse: None });
    let delais: Vec<(Duration, Duration, Reseau)> = std::thread::scope(|portee| {
        let lecteurs: Vec<_> = membres
            .into_iter()
            .map(|membre| {
                portee.spawn(move || {
                    let (mut image, mut message) = (None, None);
                    while image.is_none() || message.is_none() {
                        let evenement = membre.evenements.recv_timeout(Duration::from_secs(40)).expect("image ou message jamais arrivé");
                        assert!(!matches!(evenement, Evenement::Lien(Lien::Coupe { .. })), "{evenement:?}");
                        if matches!(evenement, Evenement::Message { id: 2, .. }) {
                            message = Some(debut.elapsed());
                        }
                        if let Some(taille) = image_recue(&evenement) {
                            assert!(taille.is_some(), "image abîmée en route");
                            image = Some(debut.elapsed());
                        }
                    }
                    // Rendu à la fin : partir aussitôt couperait le lien avant l'accusé.
                    (image.unwrap(), message.unwrap(), membre)
                })
            })
            .collect();
        lecteurs.into_iter().map(|lecteur| lecteur.join().unwrap()).collect()
    });
    let derniere_image = delais.iter().map(|d| d.0).max().unwrap();
    let dernier_message = delais.iter().map(|d| d.1).max().unwrap();
    println!("image reçue par 11 membres en {derniere_image:?}, message envoyé à 600 ms reçu par tous à {dernier_message:?}");
    assert!(dernier_message < Duration::from_millis(2600) && dernier_message < derniere_image, "le message attend la fin de l'image");
    for _ in 0..11 {
        attendre(&alice, |e| matches!(e, Evenement::Recu { id: 1, .. }).then_some(()));
    }
}

#[test]
fn un_membre_muet_ne_bloque_pas_les_images_des_autres() {
    let (relais, secret) = (Relais::lancer(18823), [23; 32]);
    let (alice, _) = entrer(&relais.1, "Alice", secret);
    connecte(&alice);
    let (bob, _) = entrer(&relais.1, "Bob", secret);
    attendre(&alice, arrive("Bob"));
    let mut pirate = Pirate::entrer(&relais.1, secret, &contenu("Pirate").cle_privee);
    pirate.saluer("Muet");
    attendre(&alice, arrive("Muet"));
    for id in 1..=4 {
        alice.ordonner(Ordre::Image { id, jpeg: photo(300, 200) });
    }
    let (debut, mut arrivees) = (Instant::now(), 0);
    while arrivees < 4 && debut.elapsed() < Duration::from_secs(50) {
        if let Ok(Evenement::Image { pixels: Some(_), .. }) = bob.evenements.recv_timeout(Duration::from_secs(1)) {
            arrivees += 1;
        }
    }
    println!("images reçues : {arrivees} sur 4 en {:?}", debut.elapsed());
    assert_eq!(arrivees, 4, "les images en attente sont perdues");
}

/// Passe-plat entre un membre et le relais, qui ne laisse descendre que `debit` octets par seconde.
fn connexion_lente(relais: &str, debit: usize) -> String {
    let ecoute = TcpListener::bind("127.0.0.1:0").unwrap();
    let adresse = format!("ws://{}", ecoute.local_addr().unwrap());
    let relais = relais.trim_start_matches("ws://").to_owned();
    std::thread::spawn(move || {
        let (membre, _) = ecoute.accept().unwrap();
        let amont = TcpStream::connect(relais).unwrap();
        let (mut monte, mut vers_relais) = (membre.try_clone().unwrap(), amont.try_clone().unwrap());
        std::thread::spawn(move || std::io::copy(&mut monte, &mut vers_relais));
        let (mut descend, mut vers_membre, mut tampon) = (amont, membre, vec![0; debit / 50]);
        while let Ok(lus @ 1..) = descend.read(&mut tampon) {
            if vers_membre.write_all(&tampon[..lus]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    adresse
}

#[test]
fn trois_images_de_suite_ne_coupent_pas_une_connexion_lente() {
    let (relais, secret) = (Relais::lancer(18808), [17; 32]);
    let (alice, _) = entrer(&relais.1, "Alice", secret);
    connecte(&alice);
    let (bob, _) = entrer(&connexion_lente(&relais.1, 400_000), "Bob", secret);
    attendre(&alice, arrive("Bob"));
    let jpeg = photo(1500, 1000);
    // Trois images pèsent bien plus que le mébioctet que le relais garde pour un destinataire.
    assert!(jpeg.len() * 4 > 2 * 1024 * 1024, "{} octets", jpeg.len());
    for id in 1..=3 {
        alice.ordonner(Ordre::Image { id, jpeg: jpeg.clone() });
    }
    let debut = Instant::now();
    for attendue in 1..=3 {
        loop {
            let evenement = bob.evenements.recv_timeout(Duration::from_secs(20)).expect("image jamais arrivée");
            assert!(!matches!(evenement, Evenement::Lien(Lien::Coupe { .. })), "{evenement:?} après {:?}", debut.elapsed());
            if let Evenement::Image { id, pixels, .. } = evenement {
                assert!(id == attendue && pixels.is_some());
                break;
            }
        }
    }
    println!("trois images reçues en {:?} à 400 Ko/s", debut.elapsed());
}

#[test]
fn images_piegees_ou_abandonnees() {
    let (relais, secret) = (Relais::lancer(18806), [15; 32]);
    let (victime, _) = entrer(&relais.1, "Victime", secret);
    connecte(&victime);
    let mut pirate = Pirate::entrer(&relais.1, secret, &contenu("Pirate").cle_privee);
    pirate.saluer("Pirate");
    attendre(&victime, arrive("Pirate"));
    let plein = base64::engine::general_purpose::STANDARD.encode(vec![0xFF; MORCEAU]);
    let morceau = |id, indice, taille, donnees: &str| Paquet::Image { id, indice, taille, donnees: donnees.into() };
    // Trop grande, vide, hors d'ordre, mal codée, trop courte : rien ne doit en sortir.
    for paquet in [morceau(1, 0, u32::MAX, &plein), morceau(2, 0, 0, &plein), morceau(3, 1, 50_000, &plein), morceau(4, 0, 50_000, "***"), morceau(5, 0, 10, "AAAA")] {
        pirate.dire(&paquet);
    }
    // Une image commencée puis remplacée par une autre, qui n'est que du bruit.
    pirate.dire(&morceau(6, 0, 50_000, &plein));
    pirate.dire(&morceau(7, 0, 20_000, &plein));
    let mut vus = Vec::new();
    attendre(&victime, |e| matches!(e, Evenement::Image { id: 7, pixels: None, .. }).then_some(()));
    pirate.dire(&morceau(6, 1, 50_000, &plein));
    pirate.dire(&Paquet::Message { id: 8, texte: "fini".into(), reponse: None });
    loop {
        let evenement = victime.evenements.recv_timeout(Duration::from_secs(5)).unwrap();
        if matches!(evenement, Evenement::Message { id: 8, .. }) {
            break;
        }
        vus.push(evenement);
    }
    assert!(vus.is_empty(), "{vus:?}");

    // Un membre qui n'accuse jamais réception ne reçoit qu'un début d'image, et ne bloque pas les messages.
    victime.ordonner(Ordre::Image { id: 20, jpeg: photo(1200, 800) });
    victime.ordonner(Ordre::Envoyer { id: 21, texte: "ça passe".into(), reponse: None });
    let (mut morceaux, mut message) = (0, false);
    while let Some(paquet) = pirate.ecouter(Duration::from_millis(600)) {
        morceaux += u32::from(matches!(paquet, Paquet::Image { .. }));
        message |= matches!(paquet, Paquet::Message { id: 21, .. });
    }
    assert!(message && morceaux == 6, "{morceaux} morceaux sans accusé, message reçu : {message}");
}

#[test]
fn une_ancienne_version_garde_son_lien() {
    let (relais, secret) = (Relais::lancer(18807), [16; 32]);
    let (victime, _) = entrer(&relais.1, "Récente", secret);
    connecte(&victime);
    let mut ancienne = Pirate::entrer(&relais.1, secret, &contenu("Ancienne").cle_privee);
    ancienne.dire(&Paquet::Bonjour { pseudo: "Ancienne".into(), images: false, gestes: false });
    attendre(&victime, arrive("Ancienne"));
    victime.ordonner(Ordre::Image { id: 30, jpeg: photo(200, 100) });
    ancienne.dire(&Paquet::Effacer);
    while let Some(paquet) = ancienne.ecouter(Duration::from_millis(500)) {
        assert!(matches!(paquet, Paquet::Bonjour { .. }), "paquet inconnu de la première version : {paquet:?}");
    }
}

/// Avec l'invitation seule, un client muet apprenait le nom de tout le monde sans apparaître nulle part.
#[test]
fn un_membre_qui_ne_dit_pas_son_nom_n_apprend_pas_celui_des_autres() {
    let (relais, secret) = (Relais::lancer(18825), [25; 32]);
    let (victime, _) = entrer(&relais.1, "Victime", secret);
    connecte(&victime);
    let mut muet = Pirate::entrer(&relais.1, secret, &contenu("Muet").cle_privee);
    assert_eq!(muet.ecouter(Duration::from_secs(1)), None, "la victime s'est nommée la première");
    // Un nom vide revient au même que se taire.
    muet.saluer("\u{202E}");
    attendre(&victime, |e| (*e == Evenement::Muet).then_some(()));
    assert_eq!(muet.ecouter(Duration::from_millis(300)), None);
    muet.saluer("Bob");
    attendre(&victime, arrive("Bob"));
    assert!(matches!(muet.ecouter(Duration::from_secs(1)), Some(Paquet::Bonjour { pseudo, .. }) if pseudo == "Victime"));
}

/// Des morceaux vides, sans fin : la lecture ne rendait jamais la main, et les clés restaient en mémoire après un verrouillage.
#[test]
fn un_relais_qui_envoie_des_miettes_sans_fin_n_empeche_pas_de_verrouiller() {
    let ecoute = TcpListener::bind("127.0.0.1:0").unwrap();
    let adresse = format!("ws://{}", ecoute.local_addr().unwrap());
    let (dire, ferme) = mpsc::channel();
    std::thread::spawn(move || {
        let mut prise = tungstenite::accept(ecoute.accept().unwrap().0).unwrap();
        prise.send(Trame::text(r#"{"type":"bienvenue","presents":[]}"#)).unwrap();
        let flux = prise.get_mut();
        flux.write_all(&[0x02, 0]).unwrap();
        let vides = [0u8; 4096];
        while flux.write_all(&vides).is_ok() {}
        let _ = dire.send(());
    });
    let (victime, _) = entrer(&adresse, "Victime", [26; 32]);
    connecte(&victime);
    std::thread::sleep(Duration::from_millis(300));
    assert!(ferme.try_recv().is_err(), "le lien devait encore être ouvert");
    drop(victime);
    ferme.recv_timeout(Duration::from_secs(3)).expect("le fil réseau tourne encore après la fermeture");
}

/// Une appli d'avant la 1.4 parle un protocole qu'un ordinateur quantique casserait. On le dit, sans jamais lui répondre.
#[test]
fn une_version_sans_protection_quantique_est_signalee_sans_reponse() {
    let (relais, secret) = (Relais::lancer(18824), [24; 32]);
    let (victime, _) = entrer(&relais.1, "Récente", secret);
    connecte(&victime);
    let (mut prise, _) = tungstenite::connect(format!("{}/salon/{}", relais.1, identifiant(&secret))).unwrap();
    let annonce: serde_json::Value = serde_json::from_str(&prise.read().unwrap().into_text().unwrap()).unwrap();
    let id = annonce["presents"][0].as_str().unwrap();
    let id: [u8; 8] = std::array::from_fn(|i| u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).unwrap());
    let (cle, partagee) = (contenu("Ancienne").cle_privee, cle_partagee(&secret));
    let ancien = snow::Builder::new("Noise_XXpsk0_25519_ChaChaPoly_BLAKE2s".parse().unwrap()).local_private_key(&cle).unwrap().psk(0, &partagee).unwrap();
    let mut appel = [0; 128];
    let taille = ancien.build_initiator().unwrap().write_message(&[], &mut appel).unwrap();
    prise.send(Trame::Binary([&id[..], &appel[..taille]].concat().into())).unwrap();

    attendre(&victime, |e| (*e == Evenement::Incompatible).then_some(()));
    if let MaybeTlsStream::Plain(flux) = prise.get_mut() {
        flux.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    }
    while let Ok(trame) = prise.read() {
        assert!(!trame.is_binary(), "l'appli a répondu à l'ancien protocole");
    }
}
