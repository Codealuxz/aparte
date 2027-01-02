//! Plusieurs groupes, les réponses, la suppression d'un message, les « @ », et ce que voit une ancienne version.

mod commun;

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use aparte::coffre::{Coffre, GROUPES_MAX};
use aparte::reseau::{Evenement, Lien, Ordre, Reseau};
use aparte::session::{Paquet, Reference};
use aparte::ui::Ecran;
use commun::*;
use eframe::egui::Key;
use egui_kittest::kittest::{NodeT, Queryable};

type Ligne = (Sender<Evenement>, Receiver<Ordre>);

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

/// Plusieurs groupes déjà ouverts, chacun sur son faux réseau.
fn grouper(dossier: &Path, noms: &[&str], largeur: f32) -> (Banc, Vec<Ligne>) {
    let mut initial = contenu("Norman");
    initial.groupes = noms.iter().zip(1..).map(|(nom, secret)| groupe(nom, secret)).collect();
    let coffre = Coffre::creer(&dossier.join("coffre.aparte"), CODE, initial).unwrap();
    let mut banc = lancer(dossier, largeur, 720.0);
    let (mut reseaux, mut lignes) = (Vec::new(), Vec::new());
    for _ in noms {
        let (reseau, evenements, ordres) = Reseau::factice();
        evenements.send(Evenement::Lien(Lien::Connecte)).unwrap();
        reseaux.push(reseau);
        lignes.push((evenements, ordres));
    }
    banc.state_mut().ecran = Ecran::Conversation(Box::new(discuter(&banc.ctx, coffre, reseaux)));
    banc.input_mut().focused = true;
    banc.run_steps(4);
    (banc, lignes)
}

fn relire(dossier: &Path) -> Coffre {
    Coffre::ouvrir(&dossier.join("coffre.aparte"), CODE).unwrap()
}

fn saisie(banc: &Banc) -> String {
    champ(banc, "Message").accesskit_node().value().unwrap_or_default()
}

fn envois(ordres: &Receiver<Ordre>) -> Vec<(u64, String, Option<Reference>)> {
    ordres.try_iter().filter_map(|o| if let Ordre::Envoyer { id, texte, reponse } = o { Some((id, texte, reponse)) } else { None }).collect()
}

/// Le message, puis le bouton qui apparaît dessus au passage de la souris.
fn agir(banc: &mut Banc, texte: &str, action: &str) {
    banc.get_by_label(texte).hover();
    banc.run_steps(3);
    banc.get_by_label(action).click();
    banc.run_steps(3);
}

#[test]
fn chaque_groupe_garde_ses_messages_et_son_brouillon() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, lignes) = grouper(dossier.path(), &["Canal", "Famille", "Travail"], 980.0);
    lignes[0].0.send(arrivee(1, "Élise")).unwrap();
    lignes[1].0.send(arrivee(2, "Zina")).unwrap();
    lignes[0].0.send(message(1, "Le portail est ouvert")).unwrap();
    for n in 0..3 {
        lignes[1].0.send(numerote(2, n, if n == 2 { "@norman tu viens ?" } else { "On mange à quelle heure ?" })).unwrap();
    }
    banc.run_steps(3);
    banc.get_by_label("Le portail est ouvert");
    assert!(banc.query_by_label("@norman tu viens ?").is_none(), "un message d'un autre groupe s'affiche ici");
    banc.get_by_label("Group Famille, 3 unread, 1 ping");
    taper(&mut banc, "Message", "à moitié écrit");
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "60-groupes");

    banc.get_by_label("Group Famille, 3 unread, 1 ping").click();
    banc.run_steps(3);
    banc.get_by_label("Group Famille");
    banc.get_by_label("@norman tu viens ?");
    assert!(banc.query_by_label("Le portail est ouvert").is_none());
    assert_eq!(saisie(&banc), "", "le brouillon d'un groupe passe dans l'autre");
    taper(&mut banc, "Message", "J'arrive");
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    assert_eq!(envois(&lignes[1].1).len(), 1);
    assert!(envois(&lignes[0].1).is_empty() && envois(&lignes[2].1).is_empty(), "le message est parti dans un autre groupe");
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "61-groupe-ping");
    banc.get_by_label("Group Canal").click();
    banc.run_steps(3);
    assert_eq!(saisie(&banc), "à moitié écrit");

    // Brûler ne touche que le groupe à l'écran.
    banc.get_by_label("Burn").click();
    banc.run_steps(3);
    banc.get_by_label("Burn for everyone").click();
    banc.run_steps(3);
    assert!(banc.query_by_label("Le portail est ouvert").is_none());
    assert!(lignes[1].1.try_iter().all(|o| !matches!(o, Ordre::Effacer { .. })));
    banc.get_by_label("Group Famille").click();
    banc.run_steps(3);
    banc.get_by_label("@norman tu viens ?");
}

#[test]
fn creer_rejoindre_renommer_et_quitter() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, _lignes) = grouper(dossier.path(), &["Canal"], 980.0);
    banc.get_by_label("New group").click();
    banc.run_steps(3);
    // Un relais local fermé : le test ne sort jamais de la machine.
    remplacer(&mut banc, "Relay server", "ws://127.0.0.1:9");
    taper(&mut banc, "Group name", "canal");
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "62-groupe-nouveau");
    banc.get_by_label("Create group").click();
    banc.run_steps(3);
    let cree = relire(dossier.path());
    assert_eq!(cree.contenu.groupes.iter().map(|g| g.nom.as_str()).collect::<Vec<_>>(), ["Canal", "canal 2"]);
    assert_ne!(cree.contenu.groupes[0].secret, cree.contenu.groupes[1].secret);

    let invitation = aparte::salon::Invitation { secret: [9; 32], inviteur: aparte::adresse::Adresse([5; 20]), relais: "ws://127.0.0.1:9".into(), nom: Some("Les Tanneurs".into()), a_deux: false }.ecrire();
    for (bouton, attendu) in [("Join", 3), ("Open", 3)] {
        banc.get_by_label("All groups").click();
        banc.run_steps(3);
        banc.get_by_label("Join with an invite").click();
        banc.run_steps(3);
        taper(&mut banc, "Invite", &invitation);
        banc.get_by_label_contains(if bouton == "Join" { "“Les Tanneurs”. This group goes through ws://127.0.0.1:9" } else { "“Les Tanneurs”. You're already in this group." });
        avancer(&mut banc, Duration::from_millis(300));
        apercu(&mut banc, "63-groupe-rejoindre");
        banc.get_by_label(bouton).click();
        banc.run_steps(3);
        assert_eq!(relire(dossier.path()).contenu.groupes.len(), attendu, "la même invitation ne doit pas compter deux fois");
    }
    banc.get_by_label_contains("Group Les Tanneurs");
    assert!(relire(dossier.path()).contenu.groupes[2].inviteur.is_some());

    banc.get_by_label("Manage Les Tanneurs").click();
    banc.run_steps(3);
    remplacer(&mut banc, "Group name, only on your side", "les tanneurs");
    banc.get_by_label("Rename").click();
    avancer(&mut banc, Duration::from_millis(300));
    banc.get_by_label("Group renamed.");
    assert_eq!(relire(dossier.path()).contenu.groupes[2].nom, "les tanneurs");
    apercu(&mut banc, "64-groupe-fiche");
    banc.get_by_label("Leave group").click();
    banc.run_steps(3);
    assert_eq!(relire(dossier.path()).contenu.groupes.len(), 3, "un seul clic suffit à quitter");
    banc.get_by_label("Leave for good").click();
    banc.run_steps(3);
    assert_eq!(relire(dossier.path()).contenu.groupes.len(), 2);
    assert!(banc.query_by_label_contains("les tanneurs").is_none());

    banc.get_by_label_contains("Group canal 2").click();
    banc.run_steps(3);
    banc.get_by_label("Manage canal 2").click();
    banc.run_steps(3);
    banc.get_by_label("Leave group").click();
    banc.run_steps(3);
    banc.get_by_label("Leave for good").click();
    banc.run_steps(3);
    // Le dernier groupe se quitte comme les autres.
    banc.get_by_label("Group Canal").click();
    banc.run_steps(3);
    banc.get_by_label("Manage Canal").click();
    banc.run_steps(3);
    banc.get_by_label("Leave group").click();
    banc.run_steps(3);
    banc.get_by_label("Leave for good").click();
    banc.run_steps(3);
    banc.get_by_label("No groups yet");
    assert!(relire(dossier.path()).contenu.groupes.is_empty());
}

#[test]
fn dix_groupes_au_plus_et_en_petit() {
    let dossier = tempfile::tempdir().unwrap();
    let noms: Vec<String> = (0..GROUPES_MAX).map(|n| if n == 3 { "W".repeat(24) } else { format!("Groupe {n}") }).collect();
    let noms: Vec<&str> = noms.iter().map(String::as_str).collect();
    let (mut banc, lignes) = grouper(dossier.path(), &noms, 980.0);
    lignes[3].0.send(Evenement::Lien(Lien::Coupe { raison: "The relay isn't responding.".into(), reprise: Duration::from_secs(5) })).unwrap();
    for n in 1..=11 {
        lignes[0].0.send(arrivee(n, &format!("WWWWWWWWWWWWWWWWWWWWWW{n:02}"))).unwrap();
        lignes[3].0.send(arrivee(n, "Zina")).unwrap();
    }
    for n in 0..140 {
        lignes[3].0.send(numerote(11, n, "encore")).unwrap();
    }
    avancer(&mut banc, Duration::from_millis(600));
    apercu(&mut banc, "65-dix-groupes");
    banc.get_by_label("New group").click();
    banc.run_steps(3);
    banc.get_by_label_contains("You're in 10 groups");

    let petit = tempfile::tempdir().unwrap();
    let (mut banc, lignes) = grouper(petit.path(), &noms, 375.0);
    for n in 1..=3 {
        lignes[0].0.send(arrivee(n, ["Élise", "Zina", "Karim"][n as usize - 1])).unwrap();
    }
    lignes[1].0.send(arrivee(1, "Élise")).unwrap();
    lignes[1].0.send(message(1, "@everyone venez")).unwrap();
    lignes[0].0.send(message(1, "Le portail côté canal est ouvert jusqu'à 21 h.")).unwrap();
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "66-petit-groupes");
    banc.get_by_label("Manage Groupe 0");
    banc.get_by_label("4 people here");
    banc.get_by_label("Groupe 1, 1 unread, 1 ping").click();
    banc.run_steps(3);
    banc.get_by_label("@everyone venez");
    banc.get_by_label("Manage Groupe 1");
    banc.get_by_label("2 people here");
    // Derrière un autre onglet, même le groupe ouvert garde ses messages non lus.
    banc.get_by_label("Settings").click();
    banc.run_steps(3);
    lignes[1].0.send(message(1, "alors ?")).unwrap();
    banc.run_steps(3);
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "67-petit-non-lus");
    banc.get_by_label("Messages, 1 unread").click();
    banc.run_steps(3);
    banc.get_by_label("alors ?");
    banc.get_by_label("Messages");
}

#[test]
fn repondre_et_retrouver_le_message() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(arrivee(2, "Zina")).unwrap();
    evenements.send(numerote(1, 50, "On se retrouve où ?")).unwrap();
    // Le même numéro chez quelqu'un d'autre ne doit pas tromper la citation.
    evenements.send(numerote(2, 50, "Rien à voir")).unwrap();
    banc.run_steps(3);
    agir(&mut banc, "On se retrouve où ?", "Reply");
    avancer(&mut banc, Duration::from_millis(900));
    taper(&mut banc, "Message", "À l'écluse");
    apercu(&mut banc, "70-repondre");
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    let [(mien, _, reponse)] = envois(&ordres)[..] else { panic!("rien n'est parti") };
    assert_eq!(reponse, Some(Reference { auteur: [1; 32], id: 50 }));
    banc.get_by_label("In reply to Élise: On se retrouve où ?");
    assert!(banc.query_by_label("Cancel reply").is_none(), "la réponse reste accrochée à la saisie");

    let cle = relire(dossier.path()).contenu.cle_publique;
    let repond = |id, auteur, cible| Evenement::Message { de: [2; 8], id, texte: format!("réponse {id}"), reponse: Some(Reference { auteur, id: cible }), chiffre: vec![1, 2, 3] };
    evenements.send(repond(51, cle, mien)).unwrap();
    evenements.send(repond(52, [1; 32], 999)).unwrap();
    for n in 0..40 {
        evenements.send(numerote(2, 100 + n, "du bruit")).unwrap();
    }
    banc.run_steps(3);
    banc.get_by_label("In reply to Me: À l'écluse");
    banc.get_by_label("In reply to Élise: a message you don't have").scroll_to_me();
    avancer(&mut banc, Duration::from_millis(500));
    banc.get_by_label("In reply to Élise: a message you don't have").click();
    avancer(&mut banc, Duration::from_millis(500));
    banc.get_by_label("In reply to Me: À l'écluse").click();
    avancer(&mut banc, Duration::from_millis(600));
    apercu(&mut banc, "71-citation-retrouvee");

    // Le message cité disparaît : la citation ne garde pas son texte.
    evenements.send(Evenement::Supprime { par: [1; 8], ids: vec![50] }).unwrap();
    banc.run_steps(3);
    assert!(banc.query_by_label_contains("On se retrouve où").is_none(), "un message supprimé se lit encore dans sa citation");
    banc.get_by_label("In reply to Élise: Message deleted");

    banc.get_by_label("réponse 51").scroll_to_me();
    avancer(&mut banc, Duration::from_millis(500));
    agir(&mut banc, "réponse 51", "Reply");
    banc.get_by_label("Cancel reply");
    banc.key_press(Key::Escape);
    banc.run_steps(3);
    assert!(banc.query_by_label("Cancel reply").is_none());
}

#[test]
fn supprimer_ses_messages_et_seulement_les_siens() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, ordres) = converser(dossier.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    evenements.send(arrivee(2, "Zina")).unwrap();
    for n in 1..=4 {
        evenements.send(numerote(1, n, &format!("Élise {n}"))).unwrap();
    }
    evenements.send(numerote(2, 1, "Zina 1")).unwrap();
    banc.run_steps(3);

    // Zina prétend supprimer les messages d'Élise : seul le sien disparaît.
    evenements.send(Evenement::Supprime { par: [2; 8], ids: vec![1, 2, 3, 4] }).unwrap();
    banc.run_steps(3);
    assert!(banc.query_by_label("Zina 1").is_none());
    banc.get_by_label("Élise 1");
    banc.get_by_label("Message deleted");

    evenements.send(Evenement::Supprime { par: [1; 8], ids: vec![1, 2, 3] }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("3 messages deleted");
    banc.get_by_label("Élise 4");
    assert!(banc.query_by_label("Élise 2").is_none());

    for texte in ["mon secret", "mon autre secret"] {
        taper(&mut banc, "Message", texte);
        banc.key_press(Key::Enter);
        banc.run_steps(3);
    }
    let miens = envois(&ordres);
    for (id, ..) in &miens {
        evenements.send(Evenement::Parti { id: *id, chiffre: (0..=255).collect(), destinataires: vec![[1; 8], [2; 8]] }).unwrap();
    }
    banc.run_steps(3);
    agir(&mut banc, "mon secret", "Delete for everyone");
    assert!(matches!(ordres.try_recv(), Ok(Ordre::Supprimer { id }) if id == miens[0].0));
    assert!(banc.query_by_label("mon secret").is_none());
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "72-supprimes");
    evenements.send(Evenement::SupprimeChez { cle: [1; 32], ids: vec![miens[0].0] }).unwrap();
    avancer(&mut banc, Duration::from_millis(100));
    apercu(&mut banc, "73-suppression-confirmee");

    // Chez un autre, on ne supprime que sa propre copie.
    agir(&mut banc, "Élise 4", "Delete for me");
    assert!(ordres.try_iter().all(|o| !matches!(o, Ordre::Supprimer { .. })));
    banc.get_by_label("4 messages deleted");
    agir(&mut banc, "mon autre secret", "Delete for everyone");
    banc.get_by_label("2 messages deleted");
}

#[test]
fn les_arobases_proposent_et_previennent() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, ordres) = converser(dossier.path(), 980.0, 720.0);
    for (n, pseudo) in [(1, "Élise"), (2, "Elio Martin"), (3, "Zina")] {
        evenements.send(arrivee(n, pseudo)).unwrap();
    }
    banc.run_steps(3);
    taper(&mut banc, "Message", "salut @el");
    banc.run_steps(3);
    avancer(&mut banc, Duration::from_millis(200));
    apercu(&mut banc, "74-pings");
    assert!(banc.query_by_label("Ping Zina").is_none());
    banc.get_by_label("Ping Élise");
    banc.key_press(Key::ArrowDown);
    banc.run_steps(2);
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    assert_eq!(saisie(&banc), "salut @Elio Martin ");
    assert!(envois(&ordres).is_empty(), "choisir un nom ne doit pas envoyer le message");
    taper(&mut banc, "Message", "et @");
    banc.run_steps(3);
    banc.get_by_label("Ping everyone").click();
    banc.run_steps(3);
    assert_eq!(saisie(&banc), "salut @Elio Martin et @everyone ");
    taper(&mut banc, "Message", "@");
    banc.run_steps(2);
    banc.key_press(Key::Escape);
    banc.run_steps(3);
    assert!(banc.query_by_label("Ping Élise").is_none(), "la liste revient après Échap");
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    assert_eq!(envois(&ordres)[0].1, "salut @Elio Martin et @everyone @");

    evenements.send(numerote(3, 9, "@NORMAN et @Élise, 21 h")).unwrap();
    evenements.send(numerote(3, 10, "normandie@exemple.fr")).unwrap();
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "75-pinge");
}

#[test]
fn quelqu_un_ecrit() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, evenements, ordres) = converser(dossier.path(), 980.0, 720.0);
    taper(&mut banc, "Message", "tout seul");
    assert!(ordres.try_iter().next().is_none(), "personne n'est là pour le savoir");
    for (n, pseudo) in [(1, "Élise"), (2, "Zina"), (3, "Karim")] {
        evenements.send(arrivee(n, pseudo)).unwrap();
    }
    banc.run_steps(3);
    for lettre in ["a", "b", "c", "d"] {
        taper(&mut banc, "Message", lettre);
    }
    assert_eq!(ordres.try_iter().filter(|o| matches!(o, Ordre::Ecrit)).count(), 1, "une frappe ne doit pas envoyer un paquet par touche");

    evenements.send(Evenement::Ecrit { par: [1; 8] }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Élise is typing");
    avancer(&mut banc, Duration::from_millis(400));
    apercu(&mut banc, "76-ecrit");
    evenements.send(Evenement::Ecrit { par: [2; 8] }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Élise and Zina are typing");
    evenements.send(Evenement::Ecrit { par: [3; 8] }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("3 people are typing");
    evenements.send(message(1, "voilà")).unwrap();
    evenements.send(Evenement::Depart { id: [3; 8] }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Zina is typing");
    avancer(&mut banc, Duration::from_millis(5200));
    assert!(banc.query_by_label_contains("is typing").is_none(), "l'indication ne s'arrête jamais");

    // Coupé dans les réglages, rien ne part.
    banc.get_by_label("Settings").click();
    banc.run_steps(3);
    banc.get_by_label("Privacy").click();
    banc.run_steps(3);
    banc.get_by_label("Show when I'm typing").click();
    banc.run_steps(3);
    banc.get_by_label("Messages").click();
    avancer(&mut banc, Duration::from_millis(3200));
    taper(&mut banc, "Message", "e");
    assert!(ordres.try_iter().all(|o| !matches!(o, Ordre::Ecrit)));
    assert!(!relire(dossier.path()).contenu.frappe);
}

#[test]
fn suppression_et_reponse_par_le_vrai_relais() {
    let (relais, secret) = (Relais::lancer(18831), [31; 32]);
    let (alice, cle_alice) = entrer(&relais.1, "Alice", secret);
    connecte(&alice);
    let (bob, cle_bob) = entrer(&relais.1, "Bob", secret);
    attendre(&alice, arrive("Bob"));
    attendre(&bob, arrive("Alice"));
    let reponse = Some(Reference { auteur: cle_bob, id: 3 });
    alice.ordonner(Ordre::Envoyer { id: 1, texte: "à supprimer".into(), reponse });
    let recue = attendre(&bob, |e| if let Evenement::Message { id: 1, reponse, .. } = e { Some(*reponse) } else { None });
    assert_eq!(recue, reponse);
    alice.ordonner(Ordre::Ecrit);
    attendre(&bob, |e| matches!(e, Evenement::Ecrit { .. }).then_some(()));
    alice.ordonner(Ordre::Supprimer { id: 1 });
    attendre(&bob, |e| matches!(e, Evenement::Supprime { ids, .. } if *ids == [1]).then_some(()));
    attendre(&alice, |e| matches!(e, Evenement::SupprimeChez { cle, ids } if *cle == cle_bob && *ids == [1]).then_some(()));

    // Bob est coupé pendant la suppression : elle l'attend à son retour.
    alice.ordonner(Ordre::Envoyer { id: 2, texte: "encore".into(), reponse: None });
    attendre(&bob, |e| matches!(e, Evenement::Message { id: 2, .. }).then_some(()));
    let adresse = relais.1.clone();
    drop(relais);
    attendre(&alice, |e| matches!(e, Evenement::Lien(Lien::Coupe { .. })).then_some(()));
    alice.ordonner(Ordre::Supprimer { id: 2 });
    let _relais = Relais::lancer(18831);
    assert!(adresse.ends_with("18831"));
    let (par, ids) = attendre(&bob, |e| if let Evenement::Supprime { par, ids } = e { Some((*par, ids.clone())) } else { None });
    assert!(ids.contains(&2), "{par:?} {ids:?}");
    attendre(&alice, |e| matches!(e, Evenement::SupprimeChez { ids, .. } if ids.contains(&2)).then_some(()));
    assert_ne!(cle_alice, cle_bob);
}

#[test]
fn la_1_1_ne_recoit_rien_qu_elle_ne_connait_pas() {
    let (relais, secret) = (Relais::lancer(18832), [32; 32]);
    let (recente, _) = entrer(&relais.1, "Récente", secret);
    connecte(&recente);
    let mut ancienne = Pirate::entrer(&relais.1, secret, &contenu("Ancienne").cle_privee);
    ancienne.dire(&Paquet::Bonjour { pseudo: "Ancienne".into(), images: true, gestes: false });
    attendre(&recente, arrive("Ancienne"));
    recente.ordonner(Ordre::Envoyer { id: 1, texte: "bonjour".into(), reponse: None });
    recente.ordonner(Ordre::Ecrit);
    recente.ordonner(Ordre::Supprimer { id: 1 });
    let mut recus = Vec::new();
    while let Some(paquet) = ancienne.ecouter(Duration::from_millis(500)) {
        recus.push(paquet);
    }
    assert!(recus.iter().any(|p| matches!(p, Paquet::Message { id: 1, .. })), "{recus:?}");
    assert!(!recus.iter().any(|p| matches!(p, Paquet::Supprimer { .. } | Paquet::Ecrit)), "{recus:?}");
}
