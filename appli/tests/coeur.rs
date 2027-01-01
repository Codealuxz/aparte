use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use aparte::coffre::{Coffre, Contenu, ErreurCoffre};
use aparte::emplacement::dossier_de;
use aparte::reseau::{Acces, Evenement, Lien, Ordre, Reseau, nettoyer_pseudo};
use aparte::adresse::Adresse;
use aparte::salon::{Invitation, cle_partagee, identifiant, verifier_relais};
use aparte::session::{Paquet, Recu, Session, nouvelle_identite};

fn contenu() -> Contenu {
    let (cle_privee, cle_publique) = nouvelle_identite().unwrap();
    Contenu {
        pseudo: "Élodie".into(),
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

#[test]
fn coffre_ouvre_refuse_et_change_de_code() {
    let dossier = tempfile::tempdir().unwrap();
    let chemin = dossier.path().join("coffre.aparte");
    let mut coffre = Coffre::creer(&chemin, "pluie-d'été-42", contenu()).unwrap();
    assert_eq!(Coffre::creer(&chemin, "autre-code", contenu()).err(), Some(ErreurCoffre::DejaPresent));

    let octets = std::fs::read(&chemin).unwrap();
    for secret in [&b"lodie"[..], b"relais.exemple", &[7; 16]] {
        assert!(!octets.windows(secret.len()).any(|f| f == secret), "le fichier laisse voir son contenu");
    }

    assert_eq!(Coffre::ouvrir(&chemin, "mauvais").err(), Some(ErreurCoffre::CodeRefuse));
    assert_eq!(Coffre::ouvrir(&chemin, "pluie-d'été-42").unwrap().contenu.pseudo, "Élodie");
    coffre.changer_code("nouveau-code").unwrap();
    assert!(coffre.code_correct("nouveau-code") && !coffre.code_correct("pluie-d'été-42"));
    assert_eq!(Coffre::ouvrir(&chemin, "pluie-d'été-42").err(), Some(ErreurCoffre::CodeRefuse));
    assert!(Coffre::ouvrir(&chemin, "nouveau-code").is_ok());
}

#[test]
fn coffre_abime_ou_trafique() {
    let dossier = tempfile::tempdir().unwrap();
    let chemin = dossier.path().join("coffre.aparte");
    std::fs::write(&chemin, b"").unwrap();
    assert_eq!(Coffre::ouvrir(&chemin, "x").err(), Some(ErreurCoffre::Abime));
    std::fs::remove_file(&chemin).unwrap();
    Coffre::creer(&chemin, "bon-code-1", contenu()).unwrap();

    let sain = std::fs::read(&chemin).unwrap();
    let mut gourmand = sain.clone();
    gourmand[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    std::fs::write(&chemin, gourmand).unwrap();
    assert_eq!(Coffre::ouvrir(&chemin, "bon-code-1").err(), Some(ErreurCoffre::Abime));
    let mut retouche = sain;
    *retouche.last_mut().unwrap() ^= 1;
    std::fs::write(&chemin, retouche).unwrap();
    assert_eq!(Coffre::ouvrir(&chemin, "bon-code-1").err(), Some(ErreurCoffre::CodeRefuse));
}

#[test]
fn invitation_aller_retour_et_refus() {
    let texte = Invitation { secret: [9; 32], inviteur: Adresse([5; 20]), relais: "wss://relais.exemple.fr".into() }.ecrire();
    let (debut, fin) = texte.split_at(20);
    let relue = Invitation::lire(&format!("  {debut}\n {fin} ")).unwrap();
    assert_eq!((relue.secret, relue.inviteur, relue.relais.as_str()), ([9; 32], Adresse([5; 20]), "wss://relais.exemple.fr"));
    for mauvaise in ["", "bonjour", "aparte-", "aparte-é", &texte[..texte.len() - 1], &texte.replacen('J', "K", 1)] {
        if mauvaise != texte {
            assert!(Invitation::lire(mauvaise).is_err(), "{mauvaise}");
        }
    }
}

#[test]
fn relais_chiffre_obligatoire_hors_reseau_local() {
    for bonne in ["wss://a.fr", "wss://a.fr:444/chat/", "ws://localhost:8787", "ws://192.168.1.20:8787"] {
        assert!(verifier_relais(bonne).is_ok(), "{bonne}");
    }
    for mauvaise in ["", "a.fr", "ws://a.fr", "ws://8.8.8.8", "https://a.fr", "wss://"] {
        assert!(verifier_relais(mauvaise).is_err(), "{mauvaise}");
    }
}

#[test]
fn pseudo_nettoye() {
    assert_eq!(nettoyer_pseudo("  Norman\u{200B}\n ").as_deref(), Some("Norman"));
    assert_eq!(nettoyer_pseudo(" \u{202E} "), None);
    assert_eq!(nettoyer_pseudo(&"é".repeat(80)).unwrap().chars().count(), 24);
}

#[test]
fn dossier_de_la_cle() {
    let mac = dossier_de("/Volumes/CLE/aparte.app/Contents/MacOS/aparte".as_ref()).unwrap();
    assert_eq!(mac, std::path::Path::new("/Volumes/CLE"));
    assert_eq!(dossier_de("/media/cle/aparte-linux-x64".as_ref()).unwrap(), std::path::Path::new("/media/cle"));
}

#[test]
fn session_complete_puis_trame_modifiee() {
    let (alice, bob) = (contenu(), contenu());
    let partagee = cle_partagee(&[7; 32]);
    let (mut a, appel) = Session::appeler(&alice.cle_privee, &partagee).unwrap();
    let mut b = Session::attendre(&bob.cle_privee, &partagee).unwrap();
    let Recu::Poignee { reponse: Some(deux), ouverte: false } = b.recevoir(&appel).unwrap() else { panic!() };
    let Recu::Poignee { reponse: Some(trois), ouverte: true } = a.recevoir(&deux).unwrap() else { panic!() };
    let Recu::Poignee { reponse: None, ouverte: true } = b.recevoir(&trois).unwrap() else { panic!() };
    assert_eq!(a.cle_distante(), Some(bob.cle_publique));
    assert_eq!(b.cle_distante(), Some(alice.cle_publique));

    let court = a.envoyer(&Paquet::Message { id: 1, texte: "oui".into() }).unwrap();
    let long = a.envoyer(&Paquet::Message { id: 2, texte: "é".repeat(80) }).unwrap();
    assert_eq!(court.len(), long.len(), "la taille trahit le contenu");
    assert!(matches!(b.recevoir(&court), Ok(Recu::Paquet(Paquet::Message { id: 1, .. }))));
    let mut modifiee = long;
    modifiee[10] ^= 1;
    assert!(b.recevoir(&modifiee).is_err());
}

#[test]
fn sans_le_secret_pas_de_poignee() {
    let (alice, espion) = (contenu(), contenu());
    let (_, appel) = Session::appeler(&espion.cle_privee, &cle_partagee(&[8; 32])).unwrap();
    assert!(Session::attendre(&alice.cle_privee, &cle_partagee(&[7; 32])).unwrap().recevoir(&appel).is_err());
}

struct Relais(Child, String);

impl Relais {
    fn lancer(port: u16) -> Self {
        let mut processus = Command::new("node")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../relais/serveur.js"))
            .envs([("PORT", port.to_string()), ("HOTE", "127.0.0.1".into())])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        BufReader::new(processus.stdout.take().unwrap()).read_line(&mut String::new()).unwrap();
        Self(processus, format!("ws://127.0.0.1:{port}"))
    }
}

impl Drop for Relais {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

fn entrer(relais: &str, pseudo: &str, secret: [u8; 32]) -> (Reseau, [u8; 32]) {
    let identite = contenu();
    let acces = Acces { relais: relais.into(), secret: secret.into(), cle_privee: identite.cle_privee.into(), pseudo: pseudo.into() };
    (Reseau::demarrer(acces, || {}), identite.cle_publique)
}

fn attendre<T>(reseau: &Reseau, voulu: impl Fn(&Evenement) -> Option<T>) -> T {
    let limite = Instant::now() + Duration::from_secs(10);
    loop {
        let reste = limite.saturating_duration_since(Instant::now());
        let evenement = reseau.evenements.recv_timeout(reste).expect("événement jamais arrivé");
        if let Some(trouve) = voulu(&evenement) {
            return trouve;
        }
    }
}

#[test]
fn conversation_a_trois_par_le_vrai_relais() {
    let relais = Relais::lancer(18787);
    conversation_a_trois(&relais.1, [3; 32]);
}

/// À lancer à la main après un déploiement : APARTE_RELAIS=wss://… cargo test -- --ignored
#[test]
#[ignore = "passe par le relais en ligne"]
fn conversation_a_trois_en_ligne() {
    let relais = std::env::var("APARTE_RELAIS").expect("APARTE_RELAIS manque");
    conversation_a_trois(&relais, aparte::coffre::hasard().unwrap());
}

fn conversation_a_trois(relais: &str, secret: [u8; 32]) {
    let (alice, cle_alice) = entrer(relais, "Alice", secret);
    attendre(&alice, |e| (*e == Evenement::Lien(Lien::Connecte)).then_some(()));
    let (bob, _) = entrer(relais, "Bob", secret);
    let arrive = |nom: &'static str| move |e: &Evenement| match e {
        Evenement::Arrivee { cle, pseudo, id } if pseudo == nom => Some((*id, *cle)),
        _ => None,
    };
    attendre(&alice, arrive("Bob"));
    assert_eq!(attendre(&bob, arrive("Alice")).1, cle_alice);
    let (espion, _) = entrer(relais, "Espion", [4; 32]);
    let (chloe, _) = entrer(relais, "Chloé", secret);
    attendre(&alice, arrive("Chloé"));
    attendre(&bob, arrive("Chloé"));

    alice.ordonner(Ordre::Envoyer { id: 42, texte: "Rendez-vous à l'écluse, 21 h".into() });
    for membre in [&bob, &chloe] {
        let texte = attendre(membre, |e| match e {
            Evenement::Message { id: 42, texte, .. } => Some(texte.clone()),
            _ => None,
        });
        assert_eq!(texte, "Rendez-vous à l'écluse, 21 h");
    }
    let partis = attendre(&alice, |e| match e {
        Evenement::Parti { id: 42, destinataires, .. } => Some(*destinataires),
        _ => None,
    });
    assert_eq!(partis, 2);
    attendre(&alice, |e| (*e == Evenement::Recu { id: 42 }).then_some(()));
    attendre(&alice, |e| (*e == Evenement::Recu { id: 42 }).then_some(()));

    bob.ordonner(Ordre::Pseudo("Robert".into()));
    attendre(&alice, arrive("Robert"));
    chloe.ordonner(Ordre::Effacer);
    attendre(&alice, |e| matches!(e, Evenement::Efface { .. }).then_some(()));
    drop(bob);
    attendre(&alice, |e| matches!(e, Evenement::Depart { .. }).then_some(()));
    assert!(espion.evenements.try_iter().all(|e| matches!(e, Evenement::Lien(_))), "l'espion a vu quelque chose");
    assert_ne!(identifiant(&secret), identifiant(&[4; 32]));
}

#[test]
fn reprise_apres_coupure_du_relais() {
    let relais = Relais::lancer(18788);
    let adresse = relais.1.clone();
    let (alice, _) = entrer(&adresse, "Alice", [5; 32]);
    attendre(&alice, |e| (*e == Evenement::Lien(Lien::Connecte)).then_some(()));
    drop(relais);
    attendre(&alice, |e| matches!(e, Evenement::Lien(Lien::Coupe { .. })).then_some(()));
    let _relais = Relais::lancer(18788);
    attendre(&alice, |e| (*e == Evenement::Lien(Lien::Connecte)).then_some(()));
}

#[test]
fn adresse_aller_retour_et_fautes() {
    let (_, cle) = nouvelle_identite().unwrap();
    let adresse = Adresse::de_cle(&cle);
    let texte = adresse.to_string();
    assert!(texte.starts_with("aparte1") && texte.len() == 45, "{texte}");
    let groupee = adresse.groupes().join(" ");
    assert!(groupee.starts_with("aparte1 ") && groupee.replace(' ', "") == texte, "{groupee}");
    assert_eq!(Adresse::lire(&format!(" {groupee}\n")), Ok(adresse));
    assert_eq!(Adresse::lire(&texte.to_uppercase()), Ok(adresse));
    assert_ne!(Adresse::de_cle(&nouvelle_identite().unwrap().1), adresse);
    // Une seule lettre fausse, n'importe où, doit toujours se voir.
    for i in 7..texte.len() {
        let autre = if texte.as_bytes()[i] == b'q' { "p" } else { "q" };
        let fautive = format!("{}{autre}{}", &texte[..i], &texte[i + 1..]);
        assert!(Adresse::lire(&fautive).is_err(), "faute non vue en position {i}");
    }
    for mauvaise in ["", "aparte1", "bonjour", &texte[..44], "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq", "aparté1"] {
        assert!(Adresse::lire(mauvaise).is_err(), "{mauvaise}");
    }
}

#[test]
fn ancien_coffre_encore_lisible() {
    let mut json = serde_json::to_value(contenu()).unwrap();
    json["connus"] = serde_json::json!([{ "cle": vec![3u8; 32], "pseudo": "Zina" }]);
    json.as_object_mut().unwrap().remove("inviteur");
    let relu: Contenu = serde_json::from_value(json).unwrap();
    assert!(!relu.verifie(&[3; 32]) && relu.inviteur.is_none());
}
