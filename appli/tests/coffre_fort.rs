//! Le coffre-fort vu de l'écran. Avec APARTE_APERCUS=<dossier>, enregistre aussi les écrans en PNG.

mod commun;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aparte::coffre::{Coffre, ErreurCoffre};
use aparte::fichiers::{Reserve, Suivi};
use aparte::ui::{Appli, Ecran};
use aparte::vignette::indiquer_executable;
use commun::*;
use eframe::egui::{DroppedFile, HoveredFile, Key, pos2};
use egui_kittest::kittest::Queryable;

#[derive(Debug)]
struct Glisse(PathBuf);

impl DroppedFile for Glisse {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        panic!("le coffre-fort ne doit jamais charger un fichier en entier")
    }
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

fn voir(banc: &mut Banc, texte: &str) {
    jusqua(banc, |b| b.query_by_label_contains(texte).is_some());
    avancer(banc, Duration::from_millis(300));
}

fn ouvrir(banc: &mut Banc) {
    indiquer_executable(env!("CARGO_BIN_EXE_aparte"));
    banc.get_by_label("Vault").click();
    jusqua(banc, |b| b.query_by_label("Add files").is_some());
    avancer(banc, Duration::from_millis(300));
}

fn lacher(banc: &mut Banc, chemins: &[PathBuf]) {
    for chemin in chemins {
        banc.input_mut().dropped_files.push(Arc::new(Glisse(chemin.clone())));
    }
    banc.run_steps(2);
}

fn cliquer(banc: &mut Banc, nom: &str) {
    banc.get_by_label(nom).click();
    banc.run_steps(3);
}

/// Les fichiers rangés, et ceux qu'un dépôt n'a pas finis. Pas leurs aperçus.
fn chiffres(cle: &Path) -> Vec<PathBuf> {
    let fichiers = std::fs::read_dir(cle.join("coffre-fort")).into_iter().flatten().map(|e| e.unwrap().path());
    fichiers.filter(|chemin| chemin.extension().is_none_or(|fin| fin != "vignette")).collect()
}

fn enregistrer_image(chemin: &Path, largeur: u32, hauteur: u32) {
    image::RgbImage::from_fn(largeur, hauteur, |x, y| {
        let canal = y > hauteur * 2 / 3;
        let fenetre = !canal && (x / 90) % 2 == 0 && (y / 70) % 2 == 0;
        image::Rgb(if fenetre { [232, 190, 104] } else if canal { [26, 52, 66] } else { [92, 78, 70] })
    })
    .save(chemin)
    .unwrap();
}

/// Remplit le coffre-fort sans passer par l'écran : dix vrais dépôts, puis des copies sous d'autres noms.
fn remplir(cle: &Path, nombre: usize) {
    let noms = [
        "invoice.pdf",
        "portal at night.png",
        "a really long file name that nobody should ever write but somebody always does, final version 3 (edited).docx",
        "passwords.kdbx",
        "sansaucunespace".repeat(12).leak(),
        "été à l'écluse 😀 日本語.mov",
        "backup.tar.gz",
        "README",
        "notes.txt",
        "plan.svg",
    ];
    let reserve = Reserve::ouvrir(&Coffre::ouvrir(&cle.join("coffre.aparte"), CODE).unwrap());
    let sources = tempfile::tempdir().unwrap();
    for (i, nom) in noms.iter().enumerate().take(nombre) {
        let source = sources.path().join(nom);
        std::fs::write(&source, vec![7; 3usize.pow(i as u32 + 3)]).unwrap();
        reserve.deposer(&source, &Suivi::default()).unwrap();
    }
    // Copier un fichier chiffré sous un autre nom ne marche plus : chacun est vraiment déposé, plusieurs à la fois.
    let reste: Vec<usize> = (noms.len()..nombre).collect();
    std::thread::scope(|fils| {
        for part in reste.chunks(reste.len().div_ceil(8).max(1)) {
            let (reserve, noms) = (&reserve, &noms);
            fils.spawn(move || {
                let sources = tempfile::tempdir().unwrap();
                for i in part {
                    let source = sources.path().join(noms[i % noms.len()]);
                    std::fs::write(&source, vec![7; 3usize.pow((i % noms.len()) as u32 + 3)]).unwrap();
                    reserve.deposer(&source, &Suivi::default()).unwrap();
                }
            });
        }
    });
}

#[test]
fn vide_puis_depots_par_glisser() {
    let (cle, ordinateur) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mut banc, evenements, ordres) = converser(cle.path(), 980.0, 720.0);
    evenements.send(arrivee(1, "Élise")).unwrap();
    banc.run_steps(3);
    ouvrir(&mut banc);
    banc.get_by_label("Your vault is empty");
    apercu(&mut banc, "60-vault-empty");
    assert!(!cle.path().join("coffre-fort").exists(), "ouvrir la page ne doit rien créer");

    let chemin = |nom: &str| ordinateur.path().join(nom);
    banc.input_mut().hovered_files.push(HoveredFile { path: Some(chemin("x.pdf")), mime: String::new() });
    banc.run_steps(3);
    apercu(&mut banc, "61-vault-hover");
    banc.input_mut().hovered_files.clear();

    enregistrer_image(&chemin("portal.png"), 600, 400);
    std::fs::write(chemin("notes.txt"), "à l'abri").unwrap();
    std::fs::create_dir(chemin("Holidays")).unwrap();
    lacher(&mut banc, &[chemin("portal.png")]);
    voir(&mut banc, "1 file encrypted. The original is still where it was");
    apercu(&mut banc, "62-vault-one-file");
    lacher(&mut banc, &[chemin("notes.txt"), chemin("Holidays"), chemin("gone.txt")]);
    voir(&mut banc, "Holidays: This is a folder. Zip it first.");
    banc.get_by_label("gone.txt: This file is no longer there.");
    banc.get_by_label_contains("2 files, ");
    apercu(&mut banc, "63-vault-refused");

    assert_eq!(chiffres(cle.path()).len(), 2);
    assert!(chemin("portal.png").exists() && chemin("notes.txt").exists(), "un original a disparu");
    assert!(ordres.try_recv().is_err(), "le fichier est parti dans la discussion");

    // De retour dans la discussion, une image glissée est pour elle.
    cliquer(&mut banc, "Messages");
    avancer(&mut banc, Duration::from_millis(200));
    lacher(&mut banc, &[chemin("portal.png")]);
    avancer(&mut banc, Duration::from_millis(300));
    assert!(banc.query_by_label_contains("files, ").is_none());
    assert_eq!(chiffres(cle.path()).len(), 2);
}

#[test]
fn de_trois_a_cinq_cents_fichiers() {
    for nombre in [3, 10, 50, 500] {
        let cle = tempfile::tempdir().unwrap();
        let (mut banc, _evenements, _ordres) = converser(cle.path(), 980.0, 720.0);
        remplir(cle.path(), nombre);
        if nombre == 10 {
            std::fs::write(cle.path().join("coffre-fort").join(format!("{}.aparte", "e".repeat(32))), b"casse").unwrap();
            let gros = chiffres(cle.path()).into_iter().max_by_key(|c| c.metadata().unwrap().len()).unwrap();
            std::fs::File::options().write(true).open(gros).unwrap().set_len(4200).unwrap();
        }
        ouvrir(&mut banc);
        voir(&mut banc, &format!("{nombre} files, "));
        assert!(banc.query_all_by_label_contains(", 2").count() < 20, "la liste ne doit dessiner que ce qui se voit");
        if nombre == 10 {
            banc.get_by_label_contains(", damaged, ");
            banc.get_by_label_contains("1 file can't be read");
        }
        apercu(&mut banc, &format!("64-vault-{nombre:03}"));
        let debut = Instant::now();
        banc.run_steps(20);
        assert!(debut.elapsed() / 20 < Duration::from_millis(60), "trop lent avec {nombre} fichiers");

        banc.input_mut().focused = false;
        avancer(&mut banc, Duration::from_millis(500));
        apercu(&mut banc, &format!("65-vault-{nombre:03}-blurred"));
    }
}

#[test]
fn choisir_regarder_ressortir_supprimer() {
    let cle = tempfile::tempdir().unwrap();
    let chemin = |nom: &str| cle.path().join(nom);
    std::fs::create_dir(chemin("Documents de Norman")).unwrap();
    enregistrer_image(&chemin("portal.png"), 2400, 1600);
    std::fs::write(chemin("fake.jpg"), b"pas une image").unwrap();
    std::fs::write(chemin("notes.txt"), "à l'abri").unwrap();
    let (mut banc, _evenements, _ordres) = converser(cle.path(), 980.0, 720.0);
    ouvrir(&mut banc);
    cliquer(&mut banc, "Add files");
    voir(&mut banc, "portal.png");
    for nom in ["portal.png", "fake.jpg", "notes.txt", "coffre.aparte", "coffre.aparte"] {
        cliquer(&mut banc, nom);
    }
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "66-vault-choose");
    cliquer(&mut banc, "Encrypt 3 files");
    voir(&mut banc, "3 files encrypted.");
    assert_eq!(chiffres(cle.path()).len(), 3);

    banc.get_by_label_contains("fake.jpg, ").click();
    voir(&mut banc, "View image");
    cliquer(&mut banc, "View image");
    voir(&mut banc, "Can't read this image");
    cliquer(&mut banc, "Back");
    banc.get_by_label_contains("portal.png, ").click();
    voir(&mut banc, "View image");
    apercu(&mut banc, "67-vault-file");
    let avant = lister_tout(cle.path());
    cliquer(&mut banc, "View image");
    jusqua(&mut banc, |b| b.query_all_by_label_contains("Close the image").count() > 0);
    avancer(&mut banc, Duration::from_millis(300));
    apercu(&mut banc, "68-vault-image");
    assert_eq!(lister_tout(cle.path()), avant, "regarder une image a écrit sur le disque");
    banc.key_press(Key::Escape);
    avancer(&mut banc, Duration::from_millis(200));
    banc.get_by_label("View image");

    cliquer(&mut banc, "Save a copy");
    voir(&mut banc, "Save in the USB drive");
    assert!(banc.query_by_label("notes.txt").is_none(), "seuls les dossiers comptent ici");
    cliquer(&mut banc, "Documents de Norman");
    voir(&mut banc, "Save in Documents de Norman");
    apercu(&mut banc, "69-vault-save");
    for attendu in ["portal.png", "portal (2).png"] {
        cliquer(&mut banc, "Save here");
        voir(&mut banc, &format!("Saved as {attendu} in Documents de Norman."));
        assert!(std::fs::read(chemin("Documents de Norman").join(attendu)).unwrap() == std::fs::read(chemin("portal.png")).unwrap());
        if attendu == "portal.png" {
            cliquer(&mut banc, "Save a copy");
            voir(&mut banc, "Save in the USB drive");
            cliquer(&mut banc, "Documents de Norman");
            voir(&mut banc, "Save in Documents de Norman");
        }
    }
    apercu(&mut banc, "70-vault-saved");

    cliquer(&mut banc, "Delete");
    // Un double-clic ne doit pas suffire.
    cliquer(&mut banc, "Delete for good");
    assert_eq!(chiffres(cle.path()).len(), 3);
    avancer(&mut banc, Duration::from_millis(600));
    apercu(&mut banc, "71-vault-delete");
    cliquer(&mut banc, "Keep it");
    assert!(banc.query_by_label("Delete for good").is_none());
    cliquer(&mut banc, "Delete");
    avancer(&mut banc, Duration::from_millis(600));
    cliquer(&mut banc, "Delete for good");
    voir(&mut banc, "File deleted from the vault.");
    banc.get_by_label_contains("2 files, ");
    assert!(banc.query_by_label_contains("portal.png, ").is_none());
    assert_eq!(chiffres(cle.path()).len(), 2);
    assert!(chemin("portal.png").exists());
}

fn lister_tout(dossier: &Path) -> Vec<PathBuf> {
    let mut chemins = Vec::new();
    for entree in std::fs::read_dir(dossier).unwrap() {
        let chemin = entree.unwrap().path();
        if chemin.is_dir() {
            chemins.extend(lister_tout(&chemin));
        }
        chemins.push(chemin);
    }
    chemins.sort();
    chemins
}

/// 8 Gio annoncés, presque rien sur le disque : le dépôt dure assez pour être interrompu.
fn fichier_enorme(dossier: &Path) -> PathBuf {
    let chemin = dossier.join("the whole family archive.zip");
    std::fs::File::create(&chemin).unwrap().set_len(8 << 30).unwrap();
    chemin
}

#[test]
fn un_long_transfert_se_suit_et_s_annule() {
    let (cle, ordinateur) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mut banc, _evenements, _ordres) = converser(cle.path(), 980.0, 720.0);
    std::fs::write(ordinateur.path().join("small.txt"), b"petit").unwrap();
    ouvrir(&mut banc);
    lacher(&mut banc, &[ordinateur.path().join("small.txt"), fichier_enorme(ordinateur.path())]);
    voir(&mut banc, "Encrypting 2 of 2");
    avancer(&mut banc, Duration::from_millis(500));
    apercu(&mut banc, "72-vault-progress");

    // Un autre onglet ne l'interrompt pas, et dit où il en est.
    cliquer(&mut banc, "Messages");
    avancer(&mut banc, Duration::from_millis(600));
    banc.get_by_label_contains("%");
    assert!(banc.query_by_label_contains("Encrypting").is_none());
    apercu(&mut banc, "73-vault-from-messages");
    banc.get_by_label_contains("Vault").click();
    voir(&mut banc, "Encrypting 2 of 2");
    cliquer(&mut banc, "Cancel transfer");
    voir(&mut banc, "Cancelled. 1 file encrypted.");
    assert_eq!(chiffres(cle.path()).len(), 1, "il reste un fichier incomplet");

    // Un dépôt fini derrière un autre onglet attend qu'on revienne pour le dire.
    cliquer(&mut banc, "Dismiss");
    std::fs::write(ordinateur.path().join("other.txt"), b"autre").unwrap();
    lacher(&mut banc, &[ordinateur.path().join("other.txt")]);
    cliquer(&mut banc, "Messages");
    jusqua(&mut banc, |_| chiffres(cle.path()).len() == 2);
    avancer(&mut banc, Duration::from_millis(300));
    cliquer(&mut banc, "Vault");
    voir(&mut banc, "1 file encrypted.");
    cliquer(&mut banc, "Messages");
    cliquer(&mut banc, "Vault");
    voir(&mut banc, "2 files, ");
    assert!(banc.query_by_label_contains("1 file encrypted.").is_none(), "le bilan a déjà été lu");
}

#[test]
fn verrouiller_annule_et_nettoie() {
    let (cle, ordinateur) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mut banc, _evenements, _ordres) = converser(cle.path(), 980.0, 720.0);
    ouvrir(&mut banc);
    lacher(&mut banc, &[fichier_enorme(ordinateur.path())]);
    voir(&mut banc, "Encrypting");
    assert_eq!(chiffres(cle.path()).len(), 1);
    let debut = Instant::now();
    *banc.state_mut() = Appli::new(&banc.ctx.clone(), cle.path().join("coffre.aparte"), false);
    banc.run_steps(2);
    assert!(debut.elapsed() < Duration::from_millis(500), "le verrouillage attend la fin du transfert");
    assert!(matches!(banc.state().ecran, Ecran::Deverrouillage(_)) && banc.query_by_label_contains("Encrypting").is_none());
    jusqua(&mut banc, |_| chiffres(cle.path()).is_empty());
}

#[test]
fn petite_fenetre() {
    let (cle, ordinateur) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir(cle.path().join("Somewhere with a very long folder name that does not fit")).unwrap();
    let (mut banc, _evenements, _ordres) = converser(cle.path(), 375.0, 640.0);
    ouvrir(&mut banc);
    apercu(&mut banc, "80-small-empty");
    cliquer(&mut banc, "Add files");
    voir(&mut banc, "coffre.aparte");
    apercu(&mut banc, "81-small-choose");
    cliquer(&mut banc, "Cancel");
    cliquer(&mut banc, "Messages");
    avancer(&mut banc, Duration::from_millis(200));

    remplir(cle.path(), 50);
    ouvrir(&mut banc);
    apercu(&mut banc, "82-small-list");
    let long = ordinateur.path().join("another file name that goes on and on and on for no good reason.pdf");
    std::fs::write(&long, b"%PDF").unwrap();
    lacher(&mut banc, &[long, ordinateur.path().to_owned()]);
    voir(&mut banc, "1 file encrypted.");
    apercu(&mut banc, "83-small-note");
    banc.get_by_label_contains("another file name").click();
    voir(&mut banc, "Save a copy");
    apercu(&mut banc, "84-small-file");
    cliquer(&mut banc, "Delete");
    avancer(&mut banc, Duration::from_millis(600));
    apercu(&mut banc, "85-small-delete");
    cliquer(&mut banc, "Keep it");
    cliquer(&mut banc, "Save a copy");
    voir(&mut banc, "Save in the USB drive");
    banc.get_by_label_contains("Somewhere").click();
    voir(&mut banc, "Save in Somewhere");
    apercu(&mut banc, "86-small-save");
    cliquer(&mut banc, "Cancel");
    cliquer(&mut banc, "Back");
    lacher(&mut banc, &[fichier_enorme(ordinateur.path())]);
    voir(&mut banc, "Encrypting");
    apercu(&mut banc, "87-small-progress");
}

/// Une vraie image de clé exFAT, relue octet par octet après l'avoir éjectée : ce qui n'est plus censé exister ne s'y trouve plus.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "monte une image de disque"]
fn une_cle_exfat_ne_garde_rien_de_ce_qui_est_efface() {
    let dossier = tempfile::tempdir().unwrap();
    let (image, cle) = (dossier.path().join("cle.dmg"), dossier.path().join("cle"));
    let hdiutil = |arguments: &[&str]| assert!(std::process::Command::new("hdiutil").args(arguments).stdout(std::process::Stdio::null()).status().unwrap().success(), "{arguments:?}");
    let (image, montage) = (image.to_str().unwrap(), cle.to_str().unwrap());
    hdiutil(&["create", "-size", "24m", "-fs", "ExFAT", "-volname", "ESSAI", "-layout", "NONE", image]);
    let monter = || hdiutil(&["attach", image, "-nobrowse", "-mountpoint", montage]);
    monter();
    let chemin = cle.join("coffre.aparte");
    let mut coffre = Coffre::creer(&chemin, CODE, contenu("Norman")).unwrap();
    let premier = std::fs::read(&chemin).unwrap();
    let source = dossier.path().join("secret.txt");
    std::fs::write(&source, "à oublier").unwrap();
    let reserve = Reserve::ouvrir(&coffre);
    let [oublie, garde] = [(); 2].map(|()| reserve.deposer(&source, &Suivi::default()).unwrap());
    let ecrit = |id: &[u8; 16]| std::fs::read(cle.join("coffre-fort").join(id.iter().map(|o| format!("{o:02x}")).collect::<String>() + ".aparte")).unwrap();
    let (sel_oublie, sel_garde) = (ecrit(&oublie.id)[8..40].to_vec(), ecrit(&garde.id)[8..40].to_vec());
    reserve.supprimer(&oublie.id).unwrap();
    coffre.changer_code("hangar tambour pluie").unwrap();
    for _ in 0..20 {
        coffre.enregistrer().unwrap();
    }
    hdiutil(&["detach", montage]);

    let brut = std::fs::read(image).unwrap();
    let trouve = |octets: &[u8]| brut.windows(octets.len()).filter(|f| *f == octets).count();
    assert_eq!(trouve(&sel_garde), 1, "l'image ne se lit pas comme prévu");
    assert_eq!(trouve(&sel_oublie), 0, "le fichier supprimé se récupère");
    assert_eq!(trouve(&premier[20..60]), 0, "l'ancien code ouvre encore un coffre resté sur la clé");
    assert_eq!(trouve(b"APARTE2\0"), 1, "il reste d'anciens coffres");

    monter();
    let coffre = Coffre::ouvrir_seul(&chemin, "hangar tambour pluie");
    let seconde = Coffre::ouvrir_seul(&chemin, "hangar tambour pluie").err();
    let relu = coffre.map(|coffre| Reserve::ouvrir(&coffre).lire(&garde.id, 100, &Suivi::default()).unwrap());
    hdiutil(&["detach", montage]);
    assert_eq!(*relu.unwrap(), "à oublier".as_bytes());
    assert_eq!(seconde, Some(ErreurCoffre::DejaOuvert), "deux fenêtres ouvrent la même clé");
}

/// De vrais fichiers, pris dans le dossier que donne APARTE_ECHANTILLON : `cargo test --test coffre_fort -- --ignored`.
#[test]
#[ignore = "demande un dossier de vrais fichiers"]
fn vrais_fichiers() {
    let cle = tempfile::tempdir().unwrap();
    let echantillon = PathBuf::from(std::env::var("APARTE_ECHANTILLON").expect("APARTE_ECHANTILLON donne un dossier"));
    let mut sources: Vec<PathBuf> = std::fs::read_dir(echantillon).unwrap().map(|e| e.unwrap().path()).filter(|c| c.is_file()).collect();
    sources.sort();
    let (mut banc, _evenements, _ordres) = converser(cle.path(), 980.0, 720.0);
    ouvrir(&mut banc);
    let debut = Instant::now();
    lacher(&mut banc, &sources);
    voir(&mut banc, &format!("{} files encrypted.", sources.len()));
    println!("{} fichiers chiffrés en {:?}", sources.len(), debut.elapsed());
    cliquer(&mut banc, "Dismiss");
    avancer(&mut banc, Duration::from_millis(1500));
    apercu(&mut banc, "90-real-grid");
    banc.hover_at(pos2(520.0, 425.0));
    avancer(&mut banc, Duration::from_millis(600));
    apercu(&mut banc, "91-real-lamp");
    let debut = Instant::now();
    for pas in 0..60 {
        banc.hover_at(pos2(300.0 + 9.0 * pas as f32, 260.0 + 4.0 * pas as f32));
        banc.step();
        let formes = banc.output().shapes.clone();
        banc.ctx.tessellate(formes, banc.ctx.pixels_per_point());
    }
    println!("une image sous la souris : {:?}", debut.elapsed() / 60);
    let derniere = sources.last().unwrap().file_name().unwrap().to_string_lossy().into_owned();
    banc.query_all_by_label_contains(&format!("{derniere}, ")).next().unwrap().click();
    for rang in 1..=sources.len() {
        avancer(&mut banc, Duration::from_millis(1100));
        apercu(&mut banc, &format!("92-real-{rang:02}"));
        cliquer(&mut banc, "Next file");
    }
}

/// Une vraie clé préparée par la 1.3.0, avec trois fichiers et leurs aperçus. La mise à jour se fait seule, sans ouvrir l'onglet.
#[test]
fn une_cle_de_la_1_3_passe_a_la_nouvelle_cle_sans_rien_perdre() {
    let cle = tempfile::tempdir().unwrap();
    zip::ZipArchive::new(std::io::Cursor::new(include_bytes!("commun/coffre-1.3.0.zip"))).unwrap().extract(cle.path()).unwrap();
    let marques = || {
        let mut marques: Vec<_> = std::fs::read_dir(cle.path().join("coffre-fort")).unwrap().map(|e| std::fs::read(e.unwrap().path()).unwrap()[..7].to_vec()).collect();
        marques.sort();
        marques.iter().map(|m| String::from_utf8_lossy(m).into_owned()).collect::<Vec<_>>()
    };
    assert_eq!(marques(), ["APFORT1", "APFORT1", "APFORT1", "APVIGN1", "APVIGN1", "APVIGN1"]);

    let mut banc = commun::lancer(cle.path(), 980.0, 720.0);
    taper(&mut banc, "Passcode", ANCIEN_CODE);
    banc.key_press(Key::Enter);
    jusqua(&mut banc, |_| marques() == ["APFORT2", "APFORT2", "APFORT2", "APVIGN2", "APVIGN2", "APVIGN2"]);
    jusqua(&mut banc, |b| matches!(&b.state().ecran, Ecran::Conversation(c) if !c.coffre.contenu.fichiers_a_convertir));
    ouvrir(&mut banc);
    banc.get_by_label("3 files re-encrypted with the new vault key.");
    apercu(&mut banc, "78-vault-upgraded");
    drop(banc);

    let coffre = Coffre::ouvrir(&cle.path().join("coffre.aparte"), ANCIEN_CODE).unwrap();
    assert!(!coffre.contenu.fichiers_a_convertir && coffre.contenu.cle_fichiers.is_some());
    let reserve = Reserve::ouvrir(&coffre);
    let inventaire = reserve.lister().unwrap();
    assert_eq!((inventaire.fichiers.len(), inventaire.illisibles, inventaire.anciens.len()), (3, 0, 0));
    for fichier in &inventaire.fichiers {
        let clair = reserve.lire(&fichier.id, u64::MAX, &Suivi::default()).unwrap();
        match fichier.nom.as_str() {
            "notes de Venise.txt" => assert_eq!(*clair, "le portail côté canal est ouvert".as_bytes()),
            "canal.png" => assert_eq!(image::load_from_memory(&clair).unwrap().width(), 320),
            "vide.bin" => assert!(clair.is_empty()),
            autre => panic!("{autre}"),
        }
        assert!(reserve.vignette(&fichier.id).is_some(), "{} a perdu son aperçu", fichier.nom.as_str());
    }
}
