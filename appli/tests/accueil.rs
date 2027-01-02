//! L'accueil, les discussions à deux et les invitations : ce qu'on voit, et ce que le réseau laisse passer.

mod commun;

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use aparte::adresse::Adresse;
use aparte::coffre::{Coffre, Contenu, Duo, GROUPES_MAX, Groupe, PERSONNES_MAX};
use aparte::reseau::{Acces, Evenement, Lien, Ordre, Place, Reseau};
use aparte::salon::Invitation;
use aparte::ui::Ecran;
use aparte::ui::accueil::Lieu;
use aparte::ui::conversation::Conversation;
use commun::*;
use eframe::egui::{Event, Key, Modifiers, PointerButton};
use egui_kittest::kittest::Queryable;

type Ligne = (Sender<Evenement>, Receiver<Ordre>);

/// Un relais local fermé : le test ne sort jamais de la machine.
const NULLE_PART: &str = "ws://127.0.0.1:9";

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

fn cliquer(banc: &mut Banc, nom: &str) {
    banc.get_by_label(nom).click();
    banc.run_steps(3);
}

fn relire(dossier: &Path) -> Contenu {
    Coffre::ouvrir(&dossier.join("coffre.aparte"), CODE).unwrap().contenu.clone()
}

fn lieu(banc: &Banc) -> Lieu {
    let Ecran::Conversation(conversation) = &banc.state().ecran else { panic!("pas dans la conversation") };
    conversation.lieu()
}

/// L'appli ouverte sur l'accueil, chaque discussion sur son faux réseau.
fn ouvrir(dossier: &Path, mut initial: Contenu, (largeur, hauteur): (f32, f32)) -> (Banc, Vec<Ligne>) {
    initial.relais = NULLE_PART.into();
    let combien = initial.groupes.len();
    let coffre = Coffre::creer(&dossier.join("coffre.aparte"), CODE, initial).unwrap();
    let mut banc = lancer(dossier, largeur, hauteur);
    let (mut reseaux, mut lignes) = (Vec::new(), Vec::new());
    for _ in 0..combien {
        let (reseau, evenements, ordres) = Reseau::factice();
        evenements.send(Evenement::Lien(Lien::Connecte)).unwrap();
        reseaux.push(reseau);
        lignes.push((evenements, ordres));
    }
    banc.state_mut().ecran = Ecran::Conversation(Box::new(Conversation::avec_reseaux(&banc.ctx, coffre, reseaux)));
    banc.input_mut().focused = true;
    banc.run_steps(4);
    (banc, lignes)
}

fn a_deux(secret: u8, cle: Option<u8>) -> Groupe {
    Groupe { nom: String::new(), secret: [secret; 32], relais: NULLE_PART.into(), inviteur: None, duo: Some(Duo { cle: cle.map(|n| [n; 32]) }) }
}

/// Des personnes, de clé 1, 2, 3… dont le nom finit par « ✓ » quand leur adresse est vérifiée, puis des groupes.
fn peupler(gens: &[&str], groupes: &[&str]) -> Contenu {
    let mut initial = contenu("Norman");
    initial.groupes.clear();
    for (n, nom) in (1..).zip(gens) {
        initial.retenir([n; 32], nom.trim_end_matches(" ✓"), Some(nom.ends_with('✓')));
        initial.groupes.push(a_deux(n, Some(n)));
    }
    initial.groupes.extend((100..).zip(groupes).map(|(n, nom)| groupe(nom, n)));
    initial
}

fn envois(ordres: &Receiver<Ordre>) -> Vec<String> {
    ordres.try_iter().filter_map(|o| if let Ordre::Envoyer { texte, .. } = o { Some(texte) } else { None }).collect()
}

#[test]
fn une_cle_neuve_invite_puis_annule() {
    for (taille, nom) in [((980.0, 720.0), "large"), ((375.0, 640.0), "petit")] {
        let dossier = tempfile::tempdir().unwrap();
        let (mut banc, _) = ouvrir(dossier.path(), peupler(&[], &[]), taille);
        avancer(&mut banc, Duration::from_millis(900));
        banc.get_by_label("No one else is here yet");
        apercu(&mut banc, &format!("90-accueil-vide-{nom}"));
        cliquer(&mut banc, "All groups");
        avancer(&mut banc, Duration::from_millis(600));
        banc.get_by_label("No groups yet");
        apercu(&mut banc, &format!("91-groupes-vides-{nom}"));
        cliquer(&mut banc, "Home");

        banc.get_all_by_label("Invite someone").last().unwrap().click();
        avancer(&mut banc, Duration::from_millis(600));
        assert_eq!(lieu(&banc), Lieu::Inviter);
        apercu(&mut banc, &format!("92-inviter-avant-{nom}"));
        banc.get_by_label("They'll show up here");
        assert!(relire(dossier.path()).groupes.is_empty(), "une invitation pas encore copiée n'existe pas");

        cliquer(&mut banc, "Copy invite");
        banc.get_by_label("Copied");
        assert_eq!(lieu(&banc), Lieu::Attente(0));
        let garde = relire(dossier.path());
        assert!(garde.groupes.len() == 1 && garde.groupes[0].en_attente());
        let invitation = Invitation::lire(&garde.invitation(&garde.groupes[0])).unwrap();
        assert!(invitation.a_deux && invitation.nom.is_none() && invitation.inviteur == Adresse::de_cle(&garde.cle_publique));
        taper(&mut banc, "Who is it for?", "Karim");
        banc.get_by_label("Waiting for Karim to join");
        avancer(&mut banc, Duration::from_millis(3200));
        apercu(&mut banc, &format!("93-inviter-apres-{nom}"));
        // Recopier la même invitation n'en crée pas une deuxième.
        cliquer(&mut banc, "Copy invite");
        assert_eq!(relire(dossier.path()).groupes.len(), 1);

        cliquer(&mut banc, "Back");
        assert_eq!(lieu(&banc), Lieu::Accueil);
        assert_eq!(relire(dossier.path()).groupes[0].nom, "Karim", "le nom donné se perd en quittant la page");
        banc.get_by_label_contains("Karim").click();
        banc.run_steps(3);
        assert_eq!(lieu(&banc), Lieu::Attente(0));
        cliquer(&mut banc, "Cancel invite");
        assert_eq!(lieu(&banc), Lieu::Accueil);
        assert!(relire(dossier.path()).groupes.is_empty(), "l'invitation annulée sert encore");
    }
}

#[test]
fn la_personne_attendue_arrive_et_garde_sa_place() {
    let dossier = tempfile::tempdir().unwrap();
    let mut initial = peupler(&[], &[]);
    initial.groupes.push(a_deux(7, None));
    let (mut banc, lignes) = ouvrir(dossier.path(), initial, (980.0, 720.0));
    cliquer(&mut banc, "New person, waiting to join");
    lignes[0].0.send(arrivee(7, "Karim")).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Karim is here");
    assert_eq!(relire(dossier.path()).groupes[0].correspondant(), Some([7; 32]), "une coupure à cet instant rendrait la place libre");
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "94-arrivee");
    cliquer(&mut banc, "Open chat");
    banc.get_by_label("online, unverified");
    // Une autre clé avec la même invitation n'entre pas.
    lignes[0].0.send(arrivee(8, "Mallory")).unwrap();
    lignes[0].0.send(message(8, "C'est moi, Karim")).unwrap();
    lignes[0].0.send(message(7, "Salut, je suis bien arrivé.")).unwrap();
    banc.run_steps(3);
    assert!(banc.query_by_label_contains("Mallory").is_none() && banc.query_by_label("C'est moi, Karim").is_none());
    banc.get_by_label("Salut, je suis bien arrivé.");
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "95-a-deux");

    lignes[0].0.send(Evenement::Intrus).unwrap();
    banc.run_steps(3);
    banc.get_by_label_contains("Someone else is using this invite");

    // Le nom donné ici remplace le sien, seulement sur cette clé.
    cliquer(&mut banc, "Manage Karim");
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "96-fiche-personne");
    remplacer(&mut banc, "Only on your side. Empty: the name they picked", "Le cousin");
    cliquer(&mut banc, "Rename");
    assert_eq!(relire(dossier.path()).groupes[0].nom, "Le cousin");
    banc.key_press(Key::Escape);
    banc.run_steps(3);
    banc.get_by_label("Le cousin, online");
    lignes[0].0.send(Evenement::Depart { id: [7; 8] }).unwrap();
    banc.run_steps(3);
    banc.get_by_label("Le cousin, offline");

    cliquer(&mut banc, "Manage Le cousin");
    banc.get_by_label("Delete chat").scroll_to_me();
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "96-fiche-personne-bas");
    cliquer(&mut banc, "Delete chat");
    assert_eq!(relire(dossier.path()).groupes.len(), 1, "un seul clic suffit à tout perdre");
    cliquer(&mut banc, "Delete for good");
    assert_eq!(lieu(&banc), Lieu::Accueil);
    assert!(relire(dossier.path()).groupes.is_empty());
}

#[test]
fn verifier_l_autre_dans_une_discussion() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, lignes) = ouvrir(dossier.path(), peupler(&["Élise"], &[]), (980.0, 720.0));
    lignes[0].0.send(arrivee(1, "Élise")).unwrap();
    banc.run_steps(3);
    cliquer(&mut banc, "Élise, online");
    avancer(&mut banc, Duration::from_millis(600));
    apercu(&mut banc, "97-a-deux-vide");
    cliquer(&mut banc, "Verify");
    taper(&mut banc, "Address they gave you", &Adresse::de_cle(&[1; 32]).to_string());
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    assert!(relire(dossier.path()).verifie(&[1; 32]));
    banc.key_press(Key::Escape);
    banc.run_steps(3);
    banc.get_by_label("online");
    assert!(banc.query_by_label("Verify").is_none(), "le bouton reste alors que l'adresse est vérifiée");
    taper(&mut banc, "Message", "@");
    assert!(banc.query_by_label("Ping everyone").is_none(), "à deux, il n'y a personne à désigner");
}

#[test]
fn inviter_dans_un_groupe() {
    for (taille, nom) in [((980.0, 720.0), "large"), ((375.0, 640.0), "petit"), ((700.0, 480.0), "bas")] {
        let dossier = tempfile::tempdir().unwrap();
        let (mut banc, lignes) = ouvrir(dossier.path(), peupler(&["Élise ✓", "Zina", "Inès", "Elio Martin ✓"], &["Night shift", "Family", "Lisbon trip"]), taille);
        for (n, pseudo) in [(1, "Élise"), (2, "Zina"), (3, "Inès")] {
            lignes[n as usize - 1].0.send(arrivee(n, pseudo)).unwrap();
        }
        for (n, pseudo) in [(1, "Élise"), (2, "Zina"), (9, "Karim")] {
            lignes[4].0.send(arrivee(n, pseudo)).unwrap();
        }
        lignes[5].0.send(arrivee(1, "Élise")).unwrap();
        lignes[5].0.send(message(1, "@Norman tu viens ?")).unwrap();
        for texte in ["T'es là ?", "Réponds"] {
            lignes[1].0.send(message(2, texte)).unwrap();
        }
        avancer(&mut banc, Duration::from_millis(900));
        banc.get_by_label("3 people online");
        banc.get_by_label("Groups, 3 groups, 1 unread, 1 ping");
        apercu(&mut banc, &format!("98-accueil-plein-{nom}"));
        if nom == "petit" {
            cliquer(&mut banc, "All groups, 1 unread, 1 ping");
        } else {
            cliquer(&mut banc, if taille.0 > 760.0 { "All groups" } else { "All groups, 1 unread, 1 ping" });
        }
        avancer(&mut banc, Duration::from_millis(600));
        banc.get_by_label("Open Family, 2 people here, 1 unread, 1 ping");
        apercu(&mut banc, &format!("99-groupes-{nom}"));
        cliquer(&mut banc, "Invite to Night shift");
        assert_eq!(lieu(&banc), Lieu::InviterDans { rang: 4, depuis_la_liste: true });
        banc.get_by_label("Élise, already here");
        banc.get_by_label("Zina, already here");
        avancer(&mut banc, Duration::from_millis(600));
        apercu(&mut banc, &format!("100-inviter-dans-{nom}"));
        cliquer(&mut banc, "Invite Inès");
        banc.get_by_label("Inès, invited");
        assert!(banc.query_by_label("Invite Inès").is_none(), "l'invitation peut partir deux fois");
        let garde = relire(dossier.path());
        assert_eq!(envois(&lignes[2].1), [garde.invitation(&garde.groupes[4]).as_str()]);
        assert!([0, 1, 3, 4, 5, 6].iter().all(|rang| envois(&lignes[*rang].1).is_empty()), "l'invitation est partie ailleurs");
        banc.get_by_label("Copy invite").scroll_to_me();
        avancer(&mut banc, Duration::from_millis(300));
        cliquer(&mut banc, "Copy invite");
        banc.get_by_label("Copied");
        cliquer(&mut banc, "Back");
        assert_eq!(lieu(&banc), Lieu::Groupes);
        cliquer(&mut banc, "Open Lisbon trip, No one else here");
        assert_eq!(lieu(&banc), Lieu::Fil(6));
    }
}

#[test]
fn une_invitation_recue_dans_une_discussion() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, lignes) = ouvrir(dossier.path(), peupler(&["Élise ✓"], &[]), (980.0, 720.0));
    let invitation = |secret: u8, relais: &str, nom: Option<&str>| Invitation { secret: [secret; 32], inviteur: Adresse::de_cle(&[1; 32]), relais: relais.into(), nom: nom.map(Into::into), a_deux: nom.is_none() }.ecrire();
    lignes[0].0.send(arrivee(1, "Élise")).unwrap();
    lignes[0].0.send(message(1, &invitation(50, NULLE_PART, Some("Harbor")))).unwrap();
    banc.run_steps(3);
    cliquer(&mut banc, "Élise, online, 1 unread");
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "101-carton");
    cliquer(&mut banc, "Join group");
    assert_eq!(lieu(&banc), Lieu::Fil(1));
    let garde = relire(dossier.path());
    assert_eq!((garde.groupes[1].nom.as_str(), garde.groupes[1].secret), ("Harbor", [50; 32]));
    cliquer(&mut banc, "Élise, online");
    avancer(&mut banc, Duration::from_millis(300));
    cliquer(&mut banc, "Open");
    assert_eq!((lieu(&banc), relire(dossier.path()).groupes.len()), (Lieu::Fil(1), 2), "le même groupe entre deux fois");

    // Un relais inconnu verrait l'adresse IP : rien ne part sans l'avoir lu.
    cliquer(&mut banc, "Élise, online");
    lignes[0].0.send(message(1, &invitation(51, "ws://127.0.0.1:10", Some("Ailleurs")))).unwrap();
    avancer(&mut banc, Duration::from_millis(600));
    cliquer(&mut banc, "Join group");
    banc.get_by_label_contains("“Ailleurs”. This group goes through ws://127.0.0.1:10");
    assert_eq!(relire(dossier.path()).groupes.len(), 2, "un relais inconnu est joint sans prévenir");
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "102-relais-inconnu");
    banc.key_press(Key::Escape);
    banc.run_steps(3);

    // Ce relais devient celui de l'utilisateur : la carte déjà là le sait.
    {
        let Ecran::Conversation(conversation) = &mut banc.state_mut().ecran else { panic!() };
        conversation.coffre.contenu.relais = "ws://127.0.0.1:10".into();
    }
    banc.run_steps(3);
    cliquer(&mut banc, "Join group");
    assert_eq!((lieu(&banc), relire(dossier.path()).groupes.len()), (Lieu::Fil(2), 3), "le relais est encore pris pour un inconnu");
    cliquer(&mut banc, "Élise, online");
    avancer(&mut banc, Duration::from_millis(300));

    // Une place à deux, elle, ne se prend jamais d'un clic.
    let seule = invitation(52, NULLE_PART, None);
    lignes[0].0.send(message(1, &seule)).unwrap();
    banc.run_steps(3);
    banc.get_by_label(&seule);
    assert_eq!(banc.query_all_by_label("Join group").count(), 0);
}

/// Celui qui envoie une carte y écrit l'adresse qu'il veut. Seule une invitation reçue hors d'aparte prouve la sienne.
#[test]
fn une_carte_ne_prouve_pas_l_adresse_de_son_expediteur() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, lignes) = ouvrir(dossier.path(), peupler(&["Élise"], &[]), (980.0, 720.0));
    let mallory = Adresse::de_cle(&[1; 32]);
    let invitation = |secret: u8, relais: &str| Invitation { secret: [secret; 32], inviteur: mallory, relais: relais.into(), nom: Some("Canal".into()), a_deux: false }.ecrire();
    lignes[0].0.send(arrivee(1, "Élise")).unwrap();
    lignes[0].0.send(message(1, &invitation(50, NULLE_PART))).unwrap();
    banc.run_steps(3);
    cliquer(&mut banc, "Élise, online, 1 unread");
    avancer(&mut banc, Duration::from_millis(600));
    cliquer(&mut banc, "Join group");
    assert_eq!(relire(dossier.path()).groupes[1].inviteur, None, "la carte prouve l'adresse de celui qui l'a écrite");

    // La même chose par la fenêtre qu'ouvre un relais inconnu.
    cliquer(&mut banc, "Élise, online");
    lignes[0].0.send(message(1, &invitation(51, "ws://127.0.0.1:10"))).unwrap();
    avancer(&mut banc, Duration::from_millis(600));
    cliquer(&mut banc, "Join group");
    cliquer(&mut banc, "Join");
    assert_eq!(relire(dossier.path()).groupes[2].inviteur, None, "la fenêtre oublie que l'invitation vient d'un message");

    cliquer(&mut banc, "Home");
    cliquer(&mut banc, "I have an invite");
    taper(&mut banc, "Invite", &invitation(52, NULLE_PART));
    cliquer(&mut banc, "Join");
    assert_eq!(relire(dossier.path()).groupes[3].inviteur, Some(mallory), "une invitation donnée en main propre ne prouve plus rien");
}

/// Le clic et Échap dans la même image : la discussion supprimée doit l'être partout, sinon les suivantes se décalent.
#[test]
fn echap_ne_mange_pas_un_clic() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, lignes) = ouvrir(dossier.path(), peupler(&["Élise ✓", "Zina ✓"], &[]), (980.0, 900.0));
    lignes[1].0.send(arrivee(2, "Zina")).unwrap();
    banc.run_steps(3);
    cliquer(&mut banc, "Élise, offline");
    cliquer(&mut banc, "Manage Élise");
    banc.get_by_label("Delete chat").scroll_to_me();
    avancer(&mut banc, Duration::from_millis(300));
    cliquer(&mut banc, "Delete chat");
    banc.get_by_label("Delete for good").scroll_to_me();
    avancer(&mut banc, Duration::from_millis(300));
    let place = banc.get_by_label("Delete for good").rect().center();
    let bouton = |pressed| Event::PointerButton { pos: place, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    banc.input_mut().events.extend([Event::PointerMoved(place), bouton(true)]);
    banc.step();
    banc.input_mut().events.extend([bouton(false), Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    banc.run_steps(3);
    assert_eq!(relire(dossier.path()).groupes.len(), 1);
    cliquer(&mut banc, "Zina, online");
    taper(&mut banc, "Message", "Rien que pour Zina");
    banc.key_press(Key::Enter);
    banc.run_steps(3);
    assert_eq!(envois(&lignes[1].1), ["Rien que pour Zina"], "le message est parti à quelqu'un d'autre");
}

/// La clé USB refuse d'écrire au moment où la place est prise : elle le sera dès que possible.
#[cfg(unix)]
#[test]
fn une_place_prise_finit_par_etre_ecrite() {
    use std::os::unix::fs::PermissionsExt;
    let dossier = tempfile::tempdir().unwrap();
    let droits = |mode| std::fs::set_permissions(dossier.path(), std::fs::Permissions::from_mode(mode)).unwrap();
    let mut initial = peupler(&[], &[]);
    initial.groupes.push(a_deux(7, None));
    let (mut banc, lignes) = ouvrir(dossier.path(), initial, (980.0, 720.0));
    droits(0o500);
    lignes[0].0.send(arrivee(7, "Karim")).unwrap();
    banc.run_steps(3);
    let garde = relire(dossier.path()).groupes[0].correspondant();
    droits(0o700);
    assert_eq!(garde, None, "le test ne vaut rien : l'écriture a réussi");
    drop(banc);
    assert_eq!(relire(dossier.path()).groupes[0].correspondant(), Some([7; 32]), "la place est encore à prendre");
}

/// Le nom écrit en invitant ne doit pas cacher celui que la personne se donne.
#[test]
fn le_nom_attendu_ne_cache_pas_le_vrai() {
    let dossier = tempfile::tempdir().unwrap();
    let mut initial = peupler(&["Élise ✓"], &[]);
    for (secret, nom) in [(7, "Karim"), (8, "Élise du lycée")] {
        let mut attendue = a_deux(secret, None);
        attendue.nom = nom.into();
        initial.groupes.push(attendue);
    }
    let (mut banc, lignes) = ouvrir(dossier.path(), initial, (980.0, 720.0));
    cliquer(&mut banc, "Karim, waiting to join");
    lignes[1].0.send(arrivee(7, "Bastien")).unwrap();
    avancer(&mut banc, Duration::from_millis(900));
    banc.get_by_label("Karim is here");
    banc.get_by_label_contains("They go by Bastien. It's just the two of you.");
    apercu(&mut banc, "110-autre-nom");
    cliquer(&mut banc, "Open chat");
    banc.get_by_label("Karim, who goes by Bastien, is here");

    cliquer(&mut banc, "Élise du lycée, waiting to join");
    lignes[2].0.send(arrivee(8, "Élise")).unwrap();
    avancer(&mut banc, Duration::from_millis(900));
    banc.get_by_label_contains("They go by Élise. You know someone else by that name, with a different address.");
    apercu(&mut banc, "111-nom-usurpe");
    cliquer(&mut banc, "Home");
    avancer(&mut banc, Duration::from_millis(600));
    banc.get_by_label("Open Élise du lycée, different address");
    apercu(&mut banc, "112-accueil-usurpe");
}

/// Dès qu'une autre fenêtre passe devant, l'invitation n'est plus lisible, ni à l'écran ni par un programme qui le lit.
#[test]
fn l_invitation_se_brouille_en_arriere_plan() {
    for (taille, nom) in [((980.0, 720.0), "large"), ((375.0, 640.0), "petit")] {
        let dossier = tempfile::tempdir().unwrap();
        let mut initial = peupler(&[], &["Canal"]);
        initial.groupes.push(a_deux(7, None));
        let (mut banc, _) = ouvrir(dossier.path(), initial, taille);
        let garde = relire(dossier.path());
        let secrete = garde.invitation(&garde.groupes[1]);
        banc.get_by_label_contains("New person").click();
        avancer(&mut banc, Duration::from_millis(600));
        assert_eq!(banc.query_by_label(&secrete).is_some(), taille.0 > 760.0);
        banc.input_mut().focused = false;
        avancer(&mut banc, Duration::from_millis(600));
        banc.get_by_label("Hidden invite");
        assert!(banc.query_by_label_contains(&secrete[..30]).is_none());
        apercu(&mut banc, &format!("113-invitation-brouillee-{nom}"));
        banc.input_mut().focused = true;
    }
}

#[test]
fn coller_une_invitation_a_deux() {
    let dossier = tempfile::tempdir().unwrap();
    let (mut banc, _) = ouvrir(dossier.path(), peupler(&[], &[]), (980.0, 720.0));
    let sienne = {
        let garde = relire(dossier.path());
        garde.invitation(&a_deux(60, None)).to_string()
    };
    cliquer(&mut banc, "I have an invite");
    taper(&mut banc, "Invite", &sienne);
    banc.get_by_label_contains("That's your own invite");
    let elise = Adresse::de_cle(&[1; 32]);
    remplacer(&mut banc, "Invite", &Invitation { secret: [61; 32], inviteur: elise, relais: NULLE_PART.into(), nom: None, a_deux: true }.ecrire());
    banc.get_by_label_contains(&format!("A private chat with {}. It goes through {NULLE_PART}", elise.courte()));
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "103-coller-a-deux");
    cliquer(&mut banc, "Join");
    let garde = relire(dossier.path());
    assert!(garde.groupes[0].a_deux() && !garde.groupes[0].en_attente() && garde.groupes[0].attendu() == Some(elise));
    assert_eq!(lieu(&banc), Lieu::Fil(0));
    avancer(&mut banc, Duration::from_millis(900));
    apercu(&mut banc, "104-pas-encore-la");
}

/// Deux discussions avec la même personne : sa venue dans l'une ne doit pas libérer la place de l'autre.
#[test]
fn une_deuxieme_invitation_de_la_meme_personne_reste_la_sienne() {
    let dossier = tempfile::tempdir().unwrap();
    let mut initial = peupler(&[], &[]);
    for secret in [70, 71] {
        let mut recue = a_deux(secret, None);
        recue.inviteur = Some(Adresse::de_cle(&[1; 32]));
        initial.groupes.push(recue);
    }
    let (mut banc, lignes) = ouvrir(dossier.path(), initial, (980.0, 720.0));
    lignes[0].0.send(arrivee(1, "Élise")).unwrap();
    banc.run_steps(3);
    let garde = relire(dossier.path());
    assert!(garde.groupes.iter().all(|g| !g.en_attente() && g.attendu() == Some(Adresse::de_cle(&[1; 32]))), "la deuxième place est à prendre");
}

#[test]
fn beaucoup_de_monde_et_des_noms_sans_fin() {
    let noms: Vec<String> = (0..PERSONNES_MAX).map(|n| if n % 3 == 0 { format!("{}{n:02}", "W".repeat(22)) } else { format!("Ami {n}") }).collect();
    let groupes: Vec<String> = (0..GROUPES_MAX).map(|n| if n == 2 { "M".repeat(24) } else { format!("Groupe {n}") }).collect();
    let (noms, groupes): (Vec<&str>, Vec<&str>) = (noms.iter().map(String::as_str).collect(), groupes.iter().map(String::as_str).collect());
    for (taille, nom) in [((980.0, 720.0), "large"), ((375.0, 640.0), "petit"), ((1600.0, 1000.0), "grand")] {
        let dossier = tempfile::tempdir().unwrap();
        let (mut banc, lignes) = ouvrir(dossier.path(), peupler(&noms, &groupes), taille);
        for (n, pseudo) in (1..).zip(&noms) {
            if n != 5 {
                lignes[n as usize - 1].0.send(arrivee(n, pseudo)).unwrap();
            }
            for groupe in &lignes[PERSONNES_MAX..PERSONNES_MAX + 3] {
                if n <= 11 {
                    groupe.0.send(arrivee(n, pseudo)).unwrap();
                }
            }
        }
        for n in 0..120 {
            lignes[0].0.send(numerote(1, n, "encore")).unwrap();
        }
        lignes[PERSONNES_MAX + 1].0.send(Evenement::Lien(Lien::Coupe { raison: "The relay isn't responding.".into(), reprise: Duration::from_secs(5) })).unwrap();
        avancer(&mut banc, Duration::from_millis(900));
        banc.get_by_label("19 people online");
        apercu(&mut banc, &format!("105-foule-accueil-{nom}"));
        let debut = Instant::now();
        banc.run_steps(20);
        assert!(debut.elapsed() / 20 < Duration::from_millis(60), "accueil trop lent : {:?}", debut.elapsed() / 20);
        banc.get_all_by_label("Invite someone").last().unwrap().click();
        avancer(&mut banc, Duration::from_millis(400));
        banc.get_by_label("No room left");
        apercu(&mut banc, &format!("106-foule-complet-{nom}"));
        banc.get_by_label_contains("All groups").click();
        avancer(&mut banc, Duration::from_millis(900));
        apercu(&mut banc, &format!("107-foule-groupes-{nom}"));
        cliquer(&mut banc, &format!("Invite to {}", "M".repeat(24)));
        avancer(&mut banc, Duration::from_millis(900));
        apercu(&mut banc, &format!("108-foule-inviter-{nom}"));
    }
}

fn entrer_a_deux(relais: &str, pseudo: &str, secret: [u8; 32], identite: &Contenu, attendu: Option<Adresse>) -> Reseau {
    let acces = Acces { relais: relais.into(), secret: secret.into(), cle_privee: identite.cle_privee.into(), pseudo: pseudo.into(), place: Some(Place { moi: identite.cle_publique, attendu }) };
    Reseau::demarrer(acces, || {})
}

fn jamais(reseau: &Reseau, interdit: impl Fn(&Evenement) -> bool) {
    let limite = Instant::now() + Duration::from_millis(900);
    while let Ok(evenement) = reseau.evenements.recv_timeout(limite.saturating_duration_since(Instant::now())) {
        assert!(!interdit(&evenement), "{evenement:?}");
    }
}

/// Une invitation volée, une fois la place prise : ni nom, ni message, et les deux autres continuent.
#[test]
fn l_invitation_ne_sert_qu_une_fois() {
    let (relais, secret) = (Relais::lancer(18841), [41; 32]);
    let (alice, bob) = (contenu("Alice"), contenu("Bob"));
    let chez_alice = entrer_a_deux(&relais.1, "Alice", secret, &alice, None);
    connecte(&chez_alice);
    let chez_bob = entrer_a_deux(&relais.1, "Bob", secret, &bob, Some(Adresse::de_cle(&alice.cle_publique)));
    attendre(&chez_alice, arrive("Bob"));
    attendre(&chez_bob, arrive("Alice"));

    let (mallory, cle_mallory) = entrer(&relais.1, "Mallory", secret);
    attendre(&chez_alice, |e| matches!(e, Evenement::Intrus).then_some(()));
    chez_alice.ordonner(Ordre::Envoyer { id: 1, texte: "rien que pour toi".into(), reponse: None });
    attendre(&chez_bob, |e| matches!(e, Evenement::Message { texte, .. } if texte == "rien que pour toi").then_some(()));
    mallory.ordonner(Ordre::Envoyer { id: 2, texte: "c'est Bob".into(), reponse: None });
    jamais(&mallory, |e| matches!(e, Evenement::Arrivee { .. } | Evenement::Message { .. }));
    jamais(&chez_alice, |e| matches!(e, Evenement::Arrivee { cle, .. } if *cle == cle_mallory) || matches!(e, Evenement::Message { .. }));
    jamais(&chez_bob, |e| matches!(e, Evenement::Arrivee { .. }));
}

/// Alice rouvre son coffre : la place est toujours celle de Bob, même si Mallory arrive avant lui.
#[test]
fn la_place_reste_prise_apres_une_reouverture() {
    let (relais, secret) = (Relais::lancer(18842), [42; 32]);
    let (alice, bob) = (contenu("Alice"), contenu("Bob"));
    let (mallory, _) = entrer(&relais.1, "Mallory", secret);
    connecte(&mallory);
    let chez_alice = entrer_a_deux(&relais.1, "Alice", secret, &alice, Some(Adresse::de_cle(&bob.cle_publique)));
    attendre(&chez_alice, |e| matches!(e, Evenement::Intrus).then_some(()));
    jamais(&mallory, |e| matches!(e, Evenement::Arrivee { .. }));
    let _chez_bob = entrer_a_deux(&relais.1, "Bob", secret, &bob, Some(Adresse::de_cle(&alice.cle_publique)));
    attendre(&chez_alice, arrive("Bob"));
}

/// Une copie de sa propre clé USB ne prend pas la place de l'autre, et n'affole personne.
#[test]
fn sa_propre_cle_ne_prend_pas_la_place() {
    let (relais, secret) = (Relais::lancer(18843), [43; 32]);
    let (alice, bob) = (contenu("Alice"), contenu("Bob"));
    let premiere = entrer_a_deux(&relais.1, "Alice", secret, &alice, None);
    connecte(&premiere);
    let copie = entrer_a_deux(&relais.1, "Alice", secret, &alice, None);
    connecte(&copie);
    jamais(&premiere, |e| matches!(e, Evenement::Arrivee { .. } | Evenement::Intrus));
    let _chez_bob = entrer_a_deux(&relais.1, "Bob", secret, &bob, Some(Adresse::de_cle(&alice.cle_publique)));
    attendre(&premiere, arrive("Bob"));
}

/// De bout en bout, deux applis et un vrai relais : inviter, coller, se parler, puis inviter dans un groupe.
#[test]
fn deux_applis_se_parlent_par_invitation() {
    let relais = Relais::lancer(18844);
    let (chez_alice, chez_bob) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let demarrer = |dossier: &Path, pseudo: &str| {
        let mut initial = contenu(pseudo);
        initial.groupes.clear();
        initial.relais = relais.1.clone();
        let coffre = Coffre::creer(&dossier.join("coffre.aparte"), CODE, initial).unwrap();
        let mut banc = lancer(dossier, 980.0, 720.0);
        banc.state_mut().ecran = Ecran::Conversation(Box::new(Conversation::new(&banc.ctx, coffre)));
        banc.input_mut().focused = true;
        banc.run_steps(4);
        banc
    };
    let (mut alice, mut bob) = (demarrer(chez_alice.path(), "Alice"), demarrer(chez_bob.path(), "Bob"));
    alice.get_all_by_label("Invite someone").last().unwrap().click();
    alice.run_steps(3);
    cliquer(&mut alice, "Copy invite");
    let garde = relire(chez_alice.path());
    let invitation = garde.invitation(&garde.groupes[0]).to_string();
    cliquer(&mut bob, "I have an invite");
    taper(&mut bob, "Invite", &invitation);
    cliquer(&mut bob, "Join");
    ensemble(&mut alice, &mut bob, |a, b| a.query_by_label("Bob is here").is_some() && b.query_by_label("Alice, online").is_some());
    assert!(relire(chez_bob.path()).verifie(&garde.cle_publique), "l'adresse vient de l'invitation : elle est prouvée");
    cliquer(&mut alice, "Open chat");
    taper(&mut alice, "Message", "Bien reçu ?");
    alice.key_press(Key::Enter);
    ensemble(&mut alice, &mut bob, |_, b| b.query_by_label("Bien reçu ?").is_some());

    // Alice crée un groupe et y fait entrer Bob, qui n'a qu'à cliquer.
    cliquer(&mut alice, "New group");
    taper(&mut alice, "Group name", "Canal");
    cliquer(&mut alice, "Create group");
    cliquer(&mut alice, "Invite");
    cliquer(&mut alice, "Invite Bob");
    ensemble(&mut alice, &mut bob, |_, b| b.query_by_label("Join group").is_some());
    cliquer(&mut bob, "Join group");
    ensemble(&mut alice, &mut bob, |a, b| a.query_by_label("Bob, already here").is_some() && b.query_by_label("2 people here").is_some());
    cliquer(&mut alice, "Back");
    taper(&mut alice, "Message", "Bienvenue ici");
    alice.key_press(Key::Enter);
    ensemble(&mut alice, &mut bob, |_, b| b.query_by_label("Bienvenue ici").is_some());
    avancer(&mut bob, Duration::from_millis(900));
    apercu(&mut bob, "109-bout-en-bout");

    // Bob envoie à son tour une carte. Alice ne l'a jamais vérifié, et entrer dans son groupe n'y change rien.
    cliquer(&mut bob, "New group");
    taper(&mut bob, "Group name", "Chez Bob");
    cliquer(&mut bob, "Create group");
    cliquer(&mut bob, "Invite");
    cliquer(&mut bob, "Invite Alice");
    ensemble(&mut alice, &mut bob, |a, _| a.query_by_label("Bob, online, 1 unread").is_some());
    cliquer(&mut alice, "Bob, online, 1 unread");
    ensemble(&mut alice, &mut bob, |a, _| a.query_by_label("Join group").is_some());
    cliquer(&mut alice, "Join group");
    ensemble(&mut alice, &mut bob, |a, _| a.query_by_label("Bob joined the group").is_some());
    assert!(!relire(chez_alice.path()).verifie(&relire(chez_bob.path()).cle_publique), "une carte suffit à passer pour vérifié");
}

fn ensemble(a: &mut Banc, b: &mut Banc, condition: impl Fn(&Banc, &Banc) -> bool) {
    let limite = Instant::now() + Duration::from_secs(20);
    while !condition(a, b) {
        assert!(Instant::now() < limite, "l'écran attendu n'est jamais venu");
        a.step();
        b.step();
        std::thread::sleep(Duration::from_millis(12));
    }
    a.run_steps(3);
    b.run_steps(3);
}
