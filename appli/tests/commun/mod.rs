//! Ce que les tests partagent : un vrai relais local, des membres, un pirate, et l'interface sans fenêtre.
#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use aparte::coffre::{Coffre, Contenu, Groupe};
use aparte::reseau::{Acces, Evenement, IdMembre, Lien, Ordre, Reseau};
use aparte::salon::{cle_partagee, identifiant};
use aparte::session::{Paquet, Recu, Session, nouvelle_identite};
use aparte::ui::accueil::Lieu;
use aparte::ui::conversation::Conversation;
use aparte::ui::{Appli, Ecran};
use eframe::egui::{Key, Modifiers, Role, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message as Trame, WebSocket};

pub const CODE: &str = "canal lumiere portail";
/// Celui du coffre d'essai fait avec la 1.3.0, qui acceptait des codes plus faibles.
#[allow(dead_code)]
pub const ANCIEN_CODE: &str = "pluie tambour 42";

pub fn contenu(pseudo: &str) -> Contenu {
    let mut contenu = Contenu::nouveau(pseudo.into(), nouvelle_identite().unwrap());
    contenu.groupes.push(groupe("My group", 7));
    contenu
}

pub fn groupe(nom: &str, secret: u8) -> Groupe {
    Groupe { nom: nom.into(), secret: [secret; 32], relais: "wss://relais.exemple.fr".into(), inviteur: None, duo: None }
}

pub struct Relais(Child, pub String);

impl Relais {
    pub fn lancer(port: u16) -> Self {
        let mut processus = Command::new("node")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../relais/serveur.js"))
            .envs([("PORT", port.to_string()), ("HOTE", "127.0.0.1".into())])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut annonce = String::new();
        BufReader::new(processus.stdout.take().unwrap()).read_line(&mut annonce).unwrap();
        assert!(annonce.contains(&port.to_string()), "le relais n'a pas démarré sur le port {port}, sans doute déjà pris");
        Self(processus, format!("ws://127.0.0.1:{port}"))
    }
}

impl Drop for Relais {
    fn drop(&mut self) {
        let tombe = self.0.try_wait().unwrap();
        assert!(tombe.is_none() || std::thread::panicking(), "le relais est tombé pendant le test : {tombe:?}");
        self.0.kill().ok();
        self.0.wait().unwrap();
    }
}

pub fn entrer(relais: &str, pseudo: &str, secret: [u8; 32]) -> (Reseau, [u8; 32]) {
    let identite = contenu(pseudo);
    let acces = Acces { relais: relais.into(), secret: secret.into(), cle_privee: identite.cle_privee.into(), pseudo: pseudo.into(), place: None };
    (Reseau::demarrer(acces, || {}), identite.cle_publique)
}

pub fn attendre<T>(reseau: &Reseau, voulu: impl Fn(&Evenement) -> Option<T>) -> T {
    let limite = Instant::now() + Duration::from_secs(10);
    loop {
        let reste = limite.saturating_duration_since(Instant::now());
        let evenement = reseau.evenements.recv_timeout(reste).expect("événement jamais arrivé");
        if let Some(trouve) = voulu(&evenement) {
            return trouve;
        }
    }
}

pub fn connecte(reseau: &Reseau) {
    attendre(reseau, |e| (*e == Evenement::Lien(Lien::Connecte)).then_some(()));
}

pub fn arrive<'a>(nom: &'a str) -> impl Fn(&Evenement) -> Option<(IdMembre, [u8; 32])> + 'a {
    move |e| match e {
        Evenement::Arrivee { cle, pseudo, id } if pseudo == nom => Some((*id, *cle)),
        _ => None,
    }
}

/// Un membre qui a le secret du salon mais ne respecte pas les règles de l'appli.
pub struct Pirate {
    prise: WebSocket<MaybeTlsStream<TcpStream>>,
    sessions: Vec<(IdMembre, Session)>,
}

impl Pirate {
    /// Entre dans le salon et termine la poignée de main avec chaque présent, sans dire bonjour.
    pub fn entrer(relais: &str, secret: [u8; 32], cle_privee: &[u8; 32]) -> Self {
        let (mut prise, _) = tungstenite::connect(format!("{relais}/salon/{}", identifiant(&secret))).unwrap();
        let annonce: serde_json::Value = serde_json::from_str(&prise.read().unwrap().into_text().unwrap()).unwrap();
        let mut pirate = Self { prise, sessions: Vec::new() };
        pirate.patienter(Duration::from_millis(600));
        for id in annonce["presents"].as_array().unwrap() {
            let hexa = id.as_str().unwrap();
            let id: IdMembre = std::array::from_fn(|i| u8::from_str_radix(&hexa[i * 2..i * 2 + 2], 16).unwrap());
            let (mut session, appel) = Session::appeler(cle_privee, &cle_partagee(&secret)).unwrap();
            pirate.poster(id, &appel);
            // Un autre pirate déjà présent ne répond jamais : on passe au suivant.
            while let Ok(trame) = pirate.prise.read() {
                if let Trame::Binary(trame) = trame
                    && trame[..8] == id
                    && let Recu::Poignee { reponse: Some(reponse), .. } = session.recevoir(&trame[8..]).unwrap()
                {
                    pirate.poster(id, &reponse);
                    pirate.sessions.push((id, session));
                    break;
                }
            }
        }
        pirate
    }

    fn patienter(&mut self, delai: Duration) {
        if let MaybeTlsStream::Plain(flux) = self.prise.get_mut() {
            flux.set_read_timeout(Some(delai)).unwrap();
        }
    }

    pub fn poster(&mut self, id: IdMembre, chiffre: &[u8]) {
        self.prise.send(Trame::Binary([&id[..], chiffre].concat().into())).unwrap();
    }

    pub fn dire(&mut self, paquet: &Paquet) {
        for i in 0..self.sessions.len() {
            let chiffre = self.sessions[i].1.envoyer(paquet).unwrap();
            self.poster(self.sessions[i].0, &chiffre);
        }
    }

    pub fn saluer(&mut self, pseudo: &str) {
        self.dire(&Paquet::Bonjour { pseudo: pseudo.into(), images: true, gestes: true });
    }

    /// Une trame que personne ne peut déchiffrer.
    pub fn casser(&mut self) {
        for i in 0..self.sessions.len() {
            self.poster(self.sessions[i].0, &[0; 64]);
        }
    }

    /// Le prochain paquet lisible, s'il en arrive un à temps.
    pub fn ecouter(&mut self, delai: Duration) -> Option<Paquet> {
        self.patienter(delai);
        while let Ok(trame) = self.prise.read() {
            let Trame::Binary(trame) = trame else { continue };
            let Some((_, session)) = self.sessions.iter_mut().find(|(id, _)| trame[..8] == *id) else { continue };
            if let Ok(Recu::Paquet(paquet)) = session.recevoir(&trame[8..]) {
                return Some(paquet);
            }
        }
        None
    }
}

pub type Banc = Harness<'static, Appli>;

pub fn lancer(dossier: &Path, largeur: f32, hauteur: f32) -> Banc {
    aparte::ui::presse::A_BLANC.store(true, Ordering::Relaxed);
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

pub fn jusqua(banc: &mut Banc, condition: impl Fn(&Banc) -> bool) {
    let limite = Instant::now() + Duration::from_secs(20);
    while !condition(banc) {
        assert!(Instant::now() < limite, "l'écran attendu n'est jamais venu");
        banc.step();
        std::thread::sleep(Duration::from_millis(12));
    }
    banc.run_steps(3);
}

/// Le champ et son titre portent le même nom : seul le champ se remplit.
pub fn champ<'a>(banc: &'a Banc, nom: &'a str) -> egui_kittest::Node<'a> {
    [Role::TextInput, Role::PasswordInput, Role::MultilineTextInput]
        .into_iter()
        .find_map(|role| banc.query_by_role_and_label(role, nom))
        .unwrap_or_else(|| panic!("champ « {nom} » introuvable"))
}

pub fn taper(banc: &mut Banc, nom: &str, texte: &str) {
    champ(banc, nom).focus();
    banc.run_steps(2);
    champ(banc, nom).type_text(texte);
    banc.run_steps(2);
}

pub fn remplacer(banc: &mut Banc, nom: &str, texte: &str) {
    champ(banc, nom).focus();
    banc.run_steps(2);
    banc.key_press_modifiers(Modifiers::COMMAND, Key::A);
    banc.run_steps(2);
    taper(banc, nom, texte);
}

/// L'écran des messages, la première discussion ouverte.
pub fn discuter(ctx: &eframe::egui::Context, coffre: Coffre, reseaux: Vec<Reseau>) -> Conversation {
    let mut conversation = Conversation::avec_reseaux(ctx, coffre, reseaux);
    conversation.aller(ctx, Lieu::Fil(0));
    conversation
}

/// Une conversation déjà ouverte, branchée sur un faux réseau.
pub fn converser(dossier: &Path, largeur: f32, hauteur: f32) -> (Banc, Sender<Evenement>, Receiver<Ordre>) {
    let coffre = Coffre::creer(&dossier.join("coffre.aparte"), CODE, contenu("Norman")).unwrap();
    let mut banc = lancer(dossier, largeur, hauteur);
    let (reseau, evenements, ordres) = Reseau::factice();
    let conversation = discuter(&banc.ctx, coffre, vec![reseau]);
    banc.state_mut().ecran = Ecran::Conversation(Box::new(conversation));
    evenements.send(Evenement::Lien(Lien::Connecte)).unwrap();
    banc.input_mut().focused = true;
    banc.run_steps(4);
    (banc, evenements, ordres)
}

pub fn arrivee(n: u8, pseudo: &str) -> Evenement {
    Evenement::Arrivee { id: [n; 8], cle: [n; 32], pseudo: pseudo.into() }
}

/// Comme dans l'appli, chaque message a son propre numéro.
pub fn message(n: u8, texte: &str) -> Evenement {
    static SUIVANT: AtomicU64 = AtomicU64::new(1 << 32);
    numerote(n, SUIVANT.fetch_add(1, Ordering::Relaxed), texte)
}

pub fn numerote(n: u8, id: u64, texte: &str) -> Evenement {
    let chiffre = (0..=255u8).map(|i| i.wrapping_mul(167).wrapping_add(n * 13)).collect();
    Evenement::Message { de: [n; 8], id, texte: texte.into(), reponse: None, chiffre }
}

pub fn presents(banc: &Banc) -> usize {
    match &banc.state().ecran {
        Ecran::Conversation(c) => c.fil().expect("aucune discussion ouverte").presents.len(),
        _ => panic!("pas dans la conversation"),
    }
}
