mod commun;

use aparte::adresse::Adresse;
use aparte::coffre::{Coffre, ErreurCoffre, code_trop_facile};
use aparte::emplacement::dossier_de;
use aparte::reseau::{Evenement, Lien, Ordre};
use aparte::salon::{Invitation, cle_partagee, identifiant, verifier_relais};
use aparte::session::{MORCEAU, Paquet, Recu, Session, nouvelle_identite};
use base64::Engine;
use commun::{CODE, Relais, arrive, attendre, connecte, contenu, entrer};

#[test]
fn coffre_ouvre_refuse_et_change_de_code() {
    let dossier = tempfile::tempdir().unwrap();
    let chemin = dossier.path().join("coffre.aparte");
    let mut coffre = Coffre::creer(&chemin, "pluie-d'été-42", contenu("Élodie")).unwrap();
    assert_eq!(Coffre::creer(&chemin, "autre-code", contenu("Élodie")).err(), Some(ErreurCoffre::DejaPresent));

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
    Coffre::creer(&chemin, "bon-code-1", contenu("Élodie")).unwrap();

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
    let texte = Invitation { secret: [9; 32], inviteur: Adresse([5; 20]), relais: "wss://relais.exemple.fr".into(), nom: None, a_deux: false }.ecrire();
    let (debut, fin) = texte.split_at(20);
    let relue = Invitation::lire(&format!("  {debut}\n {fin} ")).unwrap();
    assert_eq!((relue.secret, relue.inviteur, relue.relais.as_str()), ([9; 32], Adresse([5; 20]), "wss://relais.exemple.fr"));
    for mauvaise in ["", "bonjour", "aparte-", "aparte-é", &texte[..texte.len() - 1], &texte.replacen('J', "K", 1)] {
        if mauvaise != *texte {
            assert!(Invitation::lire(mauvaise).is_err(), "{mauvaise}");
        }
    }
}

#[test]
fn relais_chiffre_obligatoire_hors_reseau_local() {
    for bonne in ["wss://a.fr", "wss://a.fr:444/chat/", "ws://localhost:8787", "ws://192.168.1.20:8787"] {
        assert!(verifier_relais(bonne).is_ok(), "{bonne}");
    }
    for mauvaise in ["", "a.fr", "ws://a.fr", "ws://8.8.8.8", "https://a.fr", "wss://", "wss://aparte.codealuxz.fr@b.fr", "wss://a:b@b.fr", "wss://a.fr?x=1", "wss://a.fr#x", "ws://192.168.1.1/reboot", "ws://192.168.1.1/?x="] {
        assert!(verifier_relais(mauvaise).is_err(), "{mauvaise}");
    }
}

#[test]
fn dossier_de_la_cle() {
    let mac = dossier_de("/Volumes/CLE/aparte.app/Contents/MacOS/aparte".as_ref()).unwrap();
    assert_eq!(mac, std::path::Path::new("/Volumes/CLE"));
    assert_eq!(dossier_de("/media/cle/aparte-linux-x64".as_ref()).unwrap(), std::path::Path::new("/media/cle"));
}

#[test]
fn session_complete_puis_trame_modifiee() {
    let (alice, bob) = (contenu("Élodie"), contenu("Élodie"));
    let partagee = cle_partagee(&[7; 32]);
    let (mut a, appel) = Session::appeler(&alice.cle_privee, &partagee).unwrap();
    let mut b = Session::attendre(&bob.cle_privee, &partagee).unwrap();
    let Recu::Poignee { reponse: Some(deux), ouverte: false } = b.recevoir(&appel).unwrap() else { panic!() };
    let Recu::Poignee { reponse: Some(trois), ouverte: true } = a.recevoir(&deux).unwrap() else { panic!() };
    let Recu::Poignee { reponse: None, ouverte: true } = b.recevoir(&trois).unwrap() else { panic!() };
    assert_eq!(a.cle_distante(), Some(bob.cle_publique));
    assert_eq!(b.cle_distante(), Some(alice.cle_publique));

    let court = a.envoyer(&Paquet::Message { id: 1, texte: "oui".into(), reponse: None }).unwrap();
    let long = a.envoyer(&Paquet::Message { id: 2, texte: "é".repeat(80), reponse: None }).unwrap();
    assert_eq!(court.len(), long.len(), "la taille trahit le contenu");
    assert!(matches!(b.recevoir(&court), Ok(Recu::Paquet(Paquet::Message { id: 1, .. }))));
    let mut modifiee = long;
    modifiee[10] ^= 1;
    assert!(b.recevoir(&modifiee).is_err());
}

#[test]
fn un_morceau_d_image_tient_dans_une_trame_du_relais() {
    let (alice, bob) = (contenu("Alice"), contenu("Bob"));
    let partagee = cle_partagee(&[7; 32]);
    let (mut a, appel) = Session::appeler(&alice.cle_privee, &partagee).unwrap();
    let mut b = Session::attendre(&bob.cle_privee, &partagee).unwrap();
    let Recu::Poignee { reponse: Some(deux), .. } = b.recevoir(&appel).unwrap() else { panic!() };
    a.recevoir(&deux).unwrap();
    let donnees = base64::engine::general_purpose::STANDARD.encode(vec![255; MORCEAU]);
    let trame = a.envoyer(&Paquet::Image { id: u64::MAX, indice: u32::MAX, taille: u32::MAX, donnees }).unwrap();
    assert!(trame.len() + 8 <= 40 * 1024, "{} octets", trame.len());
}

#[test]
fn codes_faciles_refuses() {
    for facile in ["12345678", "aaaaaaaaaaaa", "password1", "azertyuiop", "20102010", "aparte2027", "abcdefgh", "soleil2024", "soleil marseille", "SoleilMarseille13!", "marseille marseille marseille", commun::ANCIEN_CODE] {
        assert!(code_trop_facile(facile), "{facile}");
    }
    for bon in [commun::CODE, "pluie tambour hangar", "pluie-tambour-hangar", "PluieTambourHangar", "h7!kQz2-vR", "xkqzvbnwtrpl", "8374 0192 5563 97"] {
        assert!(!code_trop_facile(bon), "{bon}");
    }
}

#[test]
fn coffre_interrompu_pendant_le_remplacement() {
    let dossier = tempfile::tempdir().unwrap();
    let chemin = dossier.path().join("coffre.aparte");
    Coffre::creer(&chemin, commun::CODE, contenu("Élodie")).unwrap();
    std::fs::rename(&chemin, dossier.path().join("coffre.nouveau")).unwrap();
    Coffre::recuperer(&chemin);
    assert_eq!(Coffre::ouvrir(&chemin, commun::CODE).unwrap().contenu.pseudo, "Élodie");
    // Un coffre présent n'est jamais remplacé par une copie.
    std::fs::write(dossier.path().join("coffre.nouveau"), b"APARTE1\0 autre chose").unwrap();
    Coffre::recuperer(&chemin);
    assert!(Coffre::ouvrir(&chemin, commun::CODE).is_ok());
}

#[test]
fn creer_n_ecrase_pas_une_copie_encore_bonne() {
    let dossier = tempfile::tempdir().unwrap();
    let chemin = dossier.path().join("coffre.aparte");
    Coffre::creer(&chemin, CODE, contenu("Norman")).unwrap();
    let copie = chemin.with_extension("nouveau");
    std::fs::rename(&chemin, &copie).unwrap();
    assert_eq!(Coffre::creer(&chemin, CODE, contenu("Intrus")).err(), Some(ErreurCoffre::DejaPresent));
    Coffre::recuperer(&chemin);
    assert_eq!(Coffre::ouvrir(&chemin, CODE).unwrap().contenu.pseudo, "Norman");
}

/// Deux fenêtres sur la même clé : la seconde à enregistrer effaçait le travail de l'autre, même un changement de code.
#[test]
fn une_fenetre_n_ecrase_pas_le_travail_d_une_autre() {
    let dossier = tempfile::tempdir().unwrap();
    let chemin = dossier.path().join("coffre.aparte");
    let mut premiere = Coffre::creer(&chemin, CODE, contenu("Norman")).unwrap();
    let seconde = Coffre::ouvrir(&chemin, CODE).unwrap();
    premiere.enregistrer().unwrap();
    premiere.changer_code("hangar tambour pluie").unwrap();
    assert_eq!(seconde.enregistrer().err(), Some(ErreurCoffre::Change));
    assert!(Coffre::ouvrir(&chemin, "hangar tambour pluie").is_ok(), "l'ancien code est revenu");
    // Supprimé par erreur pendant que l'appli est ouverte, le coffre se remet en place.
    std::fs::remove_file(&chemin).unwrap();
    premiere.enregistrer().unwrap();
    assert!(Coffre::ouvrir(&chemin, "hangar tambour pluie").is_ok());
}

/// Un lien posé sur la clé ferait lire, ou écraser, un fichier de l'ordinateur.
#[cfg(unix)]
#[test]
fn aucun_lien_n_est_suivi_autour_du_coffre() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let dossier = tempfile::tempdir().unwrap();
    let (chemin, victime) = (dossier.path().join("coffre.aparte"), dossier.path().join("victime"));
    std::fs::write(&victime, b"important").unwrap();
    symlink(&victime, dossier.path().join("coffre.nouveau")).unwrap();
    let coffre = Coffre::creer(&chemin, CODE, contenu("Norman")).unwrap();
    assert_eq!(std::fs::read(&victime).unwrap(), b"important");
    assert_eq!(chemin.symlink_metadata().unwrap().mode() & 0o777, 0o600, "un autre compte peut lire le coffre");
    drop(coffre);

    let ailleurs = dossier.path().join("ailleurs");
    std::fs::rename(&chemin, &ailleurs).unwrap();
    symlink(&ailleurs, &chemin).unwrap();
    assert_eq!(Coffre::ouvrir(&chemin, CODE).err(), Some(ErreurCoffre::Abime));
    std::fs::remove_file(&ailleurs).unwrap();
    assert_eq!(Coffre::creer(&chemin, CODE, contenu("Intrus")).err(), Some(ErreurCoffre::DejaPresent), "un lien cassé passe pour une clé neuve");
}

#[test]
fn sans_le_secret_pas_de_poignee() {
    let (alice, espion) = (contenu("Élodie"), contenu("Élodie"));
    let (_, appel) = Session::appeler(&espion.cle_privee, &cle_partagee(&[8; 32])).unwrap();
    assert!(Session::attendre(&alice.cle_privee, &cle_partagee(&[7; 32])).unwrap().recevoir(&appel).is_err());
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
    connecte(&alice);
    let (bob, _) = entrer(relais, "Bob", secret);
    let (bob_vu, _) = attendre(&alice, arrive("Bob"));
    assert_eq!(attendre(&bob, arrive("Alice")).1, cle_alice);
    let (espion, _) = entrer(relais, "Espion", [4; 32]);
    let (chloe, _) = entrer(relais, "Chloé", secret);
    let (chloe_vue, _) = attendre(&alice, arrive("Chloé"));
    attendre(&bob, arrive("Chloé"));

    alice.ordonner(Ordre::Envoyer { id: 42, texte: "Rendez-vous à l'écluse, 21 h".into(), reponse: None });
    for membre in [&bob, &chloe] {
        let texte = attendre(membre, |e| match e {
            Evenement::Message { id: 42, texte, .. } => Some(texte.clone()),
            _ => None,
        });
        assert_eq!(texte, "Rendez-vous à l'écluse, 21 h");
    }
    let partis = attendre(&alice, |e| match e {
        Evenement::Parti { id: 42, destinataires, .. } => Some(destinataires.clone()),
        _ => None,
    });
    let accuse = |e: &Evenement| match e {
        Evenement::Recu { de, id: 42 } => Some(*de),
        _ => None,
    };
    let (mut attendus, mut partis, mut recus) = (vec![bob_vu, chloe_vue], partis, vec![attendre(&alice, accuse), attendre(&alice, accuse)]);
    for liste in [&mut attendus, &mut partis, &mut recus] {
        liste.sort();
    }
    assert_eq!((&partis, &recus), (&attendus, &attendus));

    bob.ordonner(Ordre::Pseudo("Robert".into()));
    attendre(&alice, arrive("Robert"));
    chloe.ordonner(Ordre::Effacer { chez: vec![cle_alice] });
    attendre(&alice, |e| matches!(e, Evenement::Efface { .. }).then_some(()));
    attendre(&chloe, |e| (*e == Evenement::EffaceChez { cle: cle_alice }).then_some(()));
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
    connecte(&alice);
    drop(relais);
    attendre(&alice, |e| matches!(e, Evenement::Lien(Lien::Coupe { .. })).then_some(()));
    let _relais = Relais::lancer(18788);
    connecte(&alice);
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
fn une_invitation_donne_le_nom_du_groupe() {
    let invitation = |nom: Option<&str>| Invitation { secret: [9; 32], inviteur: Adresse([5; 20]), relais: "wss://relais.exemple.fr".into(), nom: nom.map(Into::into), a_deux: false };
    for nom in [None, Some("Canal"), Some("É"), Some("日本語日本語日本語日本語日本語日本語日本語日本語")] {
        let relue = Invitation::lire(&invitation(nom).ecrire()).unwrap();
        assert_eq!((relue.nom.as_deref(), relue.relais.as_str(), relue.secret), (nom, "wss://relais.exemple.fr", [9; 32]), "{nom:?}");
    }
    // Sans nom, le texte reste celui que la 1.1 sait lire.
    let ancien = invitation(None).ecrire();
    assert!(invitation(Some("Canal")).ecrire().len() > ancien.len());
}

#[test]
fn deux_groupes_n_ont_jamais_le_meme_nom() {
    let mut contenu = contenu("Élodie");
    for attendu in ["Canal", "Canal 2", "Canal 3"] {
        let nom = contenu.nom_libre("Canal");
        assert_eq!(nom, attendu);
        contenu.groupes.push(commun::groupe(&nom, 1));
    }
    assert_eq!(contenu.nom_libre("canal"), "canal 4");
    contenu.groupes.push(commun::groupe(&"W".repeat(24), 2));
    let long = contenu.nom_libre(&"W".repeat(24));
    assert!(long.chars().count() <= 24 && long.ends_with(" 2"), "{long}");
}
