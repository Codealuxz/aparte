//! Le lien avec le relais. Tourne dans son propre fil et parle à l'interface par messages.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use eframe::egui::ColorImage;
use serde::Deserialize;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector, Error as ErreurWs, HandshakeError, Message as Trame, WebSocket};
use url::Url;
use zeroize::Zeroizing;

use crate::adresse::Adresse;
use crate::photo;
use crate::pseudo::nettoyer_pseudo;
use crate::salon;
use crate::session::{MORCEAU, Paquet, Recu, Reference, Session, SessionRompue, appel_trop_ancien};

const DELAI_CONNEXION: Duration = Duration::from_secs(8);
const ATTENTE_LECTURE: Duration = Duration::from_millis(40);
/// Le temps qu'une seule lecture peut prendre, quoi que le relais envoie.
const TOUR: Duration = Duration::from_millis(250);
/// Un nom de relais a rarement plus d'une adresse de chaque sorte.
const ADRESSES_MAX: usize = 4;
/// Le relais envoie un ping toutes les 25 s : au-delà de trois absences, le lien est mort.
const SILENCE_MAX: Duration = Duration::from_secs(80);
/// Une connexion morte reste annoncée jusqu'à 50 s par le relais : avant, un silence ne veut rien dire.
const SILENCE_APPEL: Duration = Duration::from_secs(60);
/// Un membre qui a ouvert sa session a déjà tout pour dire son nom.
const SILENCE_BONJOUR: Duration = Duration::from_secs(20);
/// Un lien mort tient jusqu'à 80 s : en dessous, un retard peut être honnête.
const RETARD_MAX: Duration = Duration::from_secs(90);
const REPRISES: [u64; 5] = [1, 2, 5, 10, 20];
const TAILLE_MAX_TRAME: usize = 64 * 1024;
const TAILLE_ID: usize = 8;
/// Le relais n'en accepte que 12. Un relais malveillant pourrait en annoncer sans fin.
const MEMBRES_MAX: usize = 32;

/// Le relais coupe au-delà de 40 trames par seconde, avec une réserve de 200 : on reste en dessous.
const TRAMES_RESERVE: f32 = 120.0;
const TRAMES_PAR_SECONDE: f32 = 30.0;
/// Les images laissent toujours de quoi faire passer les messages et les accusés.
const TRAMES_HORS_IMAGES: f32 = 20.0;
/// Ce qu'un membre peut nous envoyer. Chaque message demande un accusé : sans limite, il nous ferait dépasser la nôtre.
const MESSAGES_RESERVE: f32 = 20.0;
const MESSAGES_PAR_SECONDE: f32 = 3.0;
/// Chaque arrivant nous coûte deux trames : un membre qui se reconnecterait sans cesse nous ferait exclure du relais.
const POIGNEES_RESERVE: f32 = 40.0;
const POIGNEES_PAR_SECONDE: f32 = 4.0;

/// Morceaux d'image en route vers un membre : au-delà, on attend son accusé pour ne pas noyer une connexion lente.
const FENETRE: u32 = 6;
const PAS_ACCUSE: u32 = 3;
const DUS_MAX: usize = 64;
/// Suppressions redites à ceux qui reviennent. Au-delà, les plus anciennes sont oubliées.
pub const SUPPRESSIONS_MAX: usize = 200;
/// Sans nouvelles d'un membre, ou s'il traîne trop, son image est abandonnée pour ne pas bloquer celles des autres.
const PATIENCE_IMAGE: Duration = Duration::from_secs(30);
const DUREE_IMAGE: Duration = Duration::from_secs(180);

pub type IdMembre = [u8; TAILLE_ID];

/// TLS 1.3 seulement : un échange de clés hybride, X25519 avec ML-KEM-768, n'existe pas avant. Un relais qui ne le connaît pas
/// reste accepté, car les messages ont déjà leur propre protection.
static TLS: LazyLock<Arc<rustls::ClientConfig>> = LazyLock::new(|| {
    let racines = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let fournisseur = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let reglages = rustls::ClientConfig::builder_with_provider(fournisseur).with_protocol_versions(&[&rustls::version::TLS13]).expect("TLS 1.3 est compilé");
    Arc::new(reglages.with_root_certificates(racines).with_no_client_auth())
});

#[derive(Clone)]
pub struct Acces {
    pub relais: String,
    pub secret: Zeroizing<[u8; 32]>,
    pub cle_privee: Zeroizing<[u8; 32]>,
    pub pseudo: String,
    /// Rien pour un groupe, où toute personne invitée entre.
    pub place: Option<Place>,
}

/// La place de l'autre dans une discussion à deux. Une fois prise, aucune autre clé ne passe : l'invitation ne sert qu'une fois.
#[derive(Clone)]
pub struct Place {
    /// Une copie de sa propre clé USB ne doit pas prendre la place de l'autre.
    pub moi: [u8; 32],
    /// Libre tant qu'il n'y a pas d'adresse.
    pub attendu: Option<Adresse>,
}

pub enum Ordre {
    Envoyer { id: u64, texte: String, reponse: Option<Reference> },
    Image { id: u64, jpeg: Vec<u8> },
    /// Les clés de tous ceux qui ont pu lire la conversation. Les absents recevront l'ordre à leur retour.
    Effacer { chez: Vec<[u8; 32]> },
    /// Un de ses propres messages. Redit à chaque membre qui revient, tant que l'appli reste ouverte.
    Supprimer { id: u64 },
    /// L'utilisateur est en train d'écrire.
    Ecrit,
    Pseudo(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Lien {
    Connexion,
    Connecte,
    Coupe { raison: String, reprise: Duration },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Evenement {
    Lien(Lien),
    Arrivee { id: IdMembre, cle: [u8; 32], pseudo: String },
    Depart { id: IdMembre },
    /// Ce membre a envoyé une trame illisible : sa session est fermée, pas celles des autres.
    Rompu { id: IdMembre },
    TropBavard { id: IdMembre },
    /// Quelqu'un du groupe ne peut pas nous parler, sans doute parce que son aparte est trop ancien.
    Incompatible,
    /// Quelqu'un a l'invitation, mais refuse de dire son nom.
    Muet,
    /// Quelqu'un d'autre se sert de l'invitation d'une discussion à deux. Il n'a rien reçu, pas même un nom.
    Intrus,
    /// Le dernier message de ce membre a été retenu en chemin.
    Retard { id: IdMembre, duree: Duration },
    Message { de: IdMembre, id: u64, texte: String, reponse: Option<Reference>, chiffre: Vec<u8> },
    Parti { id: u64, chiffre: Vec<u8>, destinataires: Vec<IdMembre> },
    Recu { de: IdMembre, id: u64 },
    /// Une image avance, de 0 à 1. `de` est vide pour une image que l'utilisateur envoie.
    Transfert { de: Option<IdMembre>, id: u64, part: f32 },
    /// `pixels` est vide quand l'image reçue est illisible ou refusée.
    Image { de: IdMembre, id: u64, pixels: Option<Arc<ColorImage>>, chiffre: Vec<u8> },
    Efface { par: IdMembre },
    EffaceChez { cle: [u8; 32] },
    Supprime { par: IdMembre, ids: Vec<u64> },
    SupprimeChez { cle: [u8; 32], ids: Vec<u64> },
    Ecrit { par: IdMembre },
}

/// Le lien se ferme tout seul quand cette poignée est détruite.
pub struct Reseau {
    ordres: Sender<Ordre>,
    pub evenements: Receiver<Evenement>,
}

impl Reseau {
    pub fn demarrer(acces: Acces, reveiller: impl Fn() + Send + 'static) -> Self {
        let (ordres, ordres_recus) = mpsc::channel();
        let (emetteur, evenements) = mpsc::channel();
        std::thread::spawn(move || {
            Moteur {
                partagee: salon::cle_partagee(&acces.secret),
                acces,
                ordres: ordres_recus,
                interface: Interface { emetteur, reveiller: Box::new(reveiller) },
                membres: HashMap::new(),
                envois: VecDeque::new(),
                a_effacer: HashSet::new(),
                supprimes: VecDeque::new(),
                incompatible: false,
                muet: false,
                intrus: false,
            }
            .tourner()
        });
        Self { ordres, evenements }
    }

    /// Réseau sans serveur, pour tester l'interface : on y injecte les événements à la main.
    #[doc(hidden)]
    pub fn factice() -> (Self, Sender<Evenement>, Receiver<Ordre>) {
        let (ordres, ordres_recus) = mpsc::channel();
        let (emetteur, evenements) = mpsc::channel();
        (Self { ordres, evenements }, emetteur, ordres_recus)
    }

    pub fn ordonner(&self, ordre: Ordre) {
        // Le fil réseau ne s'arrête que si l'interface est partie : plus personne à prévenir.
        let _ = self.ordres.send(ordre);
    }
}

struct Interface {
    emetteur: Sender<Evenement>,
    reveiller: Box<dyn Fn() + Send>,
}

impl Interface {
    fn dire(&self, evenement: Evenement) {
        let _ = self.emetteur.send(evenement);
        (self.reveiller)();
    }
}

/// Un seau qui se remplit avec le temps et que chaque trame vide d'un cran.
struct Debit {
    reste: f32,
    reserve: f32,
    par_seconde: f32,
    vu: Instant,
}

impl Debit {
    fn new(reserve: f32, par_seconde: f32) -> Self {
        Self { reste: reserve, reserve, par_seconde, vu: Instant::now() }
    }

    fn reste(&mut self) -> f32 {
        let ecoule = self.vu.elapsed();
        self.vu += ecoule;
        self.reste = (self.reste + ecoule.as_secs_f32() * self.par_seconde).min(self.reserve);
        self.reste
    }

    fn prendre(&mut self) -> bool {
        let possible = self.reste() >= 1.0;
        if possible {
            self.reste -= 1.0;
        }
        possible
    }
}

struct Membre {
    session: Session,
    /// Vide tant qu'il n'a pas dit bonjour : rien ne lui est envoyé et rien n'est accepté de lui.
    cle: Option<[u8; 32]>,
    images: bool,
    gestes: bool,
    debit: Debit,
    averti: bool,
    /// Il était là avant nous : c'est à nous de l'appeler, puis de dire bonjour les premiers.
    deja_la: bool,
    /// Depuis quand notre appel attend sa réponse.
    appele: Option<Instant>,
    /// Depuis quand la session est ouverte.
    ouverte: Option<Instant>,
    retard_dit: bool,
    dus: VecDeque<Paquet>,
    reception: Option<Reception>,
}

impl Membre {
    /// Un accusé à lui renvoyer dès que le débit le permet.
    fn devoir(&mut self, paquet: Paquet) {
        if self.dus.len() >= DUS_MAX {
            self.dus.pop_front();
        }
        self.dus.push_back(paquet);
    }

    /// Une fois par session : l'âge annoncé vient du membre, qui noierait sinon les vraies alertes sous de fausses.
    fn retard_a_dire(&mut self, duree: Duration) -> bool {
        duree > RETARD_MAX && self.cle.is_some() && !std::mem::replace(&mut self.retard_dit, true)
    }

    fn new(session: Session) -> Self {
        let debit = Debit::new(MESSAGES_RESERVE, MESSAGES_PAR_SECONDE);
        Self {
            session,
            cle: None,
            images: false,
            gestes: false,
            debit,
            averti: false,
            deja_la: false,
            appele: None,
            ouverte: None,
            retard_dit: false,
            dus: VecDeque::new(),
            reception: None,
        }
    }
}

/// Une image qui arrive, morceau par morceau.
struct Reception {
    id: u64,
    taille: usize,
    morceaux: u32,
    octets: Zeroizing<Vec<u8>>,
}

struct Envoi {
    id: u64,
    jpeg: Zeroizing<Vec<u8>>,
    cibles: Vec<Cible>,
}

struct Cible {
    id: IdMembre,
    partis: u32,
    arrives: u32,
    /// Départ du premier morceau : l'attente derrière une autre image ne compte pas.
    debut: Instant,
    vue: Instant,
}

impl Cible {
    fn traine(&self, total: u32) -> bool {
        self.partis > 0 && self.arrives < total && (self.vue.elapsed() > PATIENCE_IMAGE || self.debut.elapsed() > DUREE_IMAGE)
    }
}

fn morceaux(taille: usize) -> u32 {
    taille.div_ceil(MORCEAU) as u32
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Annonce {
    Bienvenue { presents: Vec<String> },
    Arrivee { id: String },
    Depart { id: String },
}

enum Fin {
    Voulue,
    Coupure(String),
}

impl From<ErreurWs> for Fin {
    fn from(erreur: ErreurWs) -> Self {
        Self::Coupure(expliquer(&erreur))
    }
}

/// Une lecture s'arrête à l'heure dite. Sinon, un relais qui envoie des miettes sans fin garderait le fil pour lui : verrouiller
/// n'arrêterait plus rien, et les clés resteraient en mémoire.
#[derive(Debug)]
struct Flux {
    prise: TcpStream,
    limite: Rc<Cell<Instant>>,
}

impl Read for Flux {
    fn read(&mut self, tampon: &mut [u8]) -> std::io::Result<usize> {
        if Instant::now() >= self.limite.get() { Err(ErrorKind::WouldBlock.into()) } else { self.prise.read(tampon) }
    }
}

impl Write for Flux {
    fn write(&mut self, octets: &[u8]) -> std::io::Result<usize> {
        self.prise.write(octets)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.prise.flush()
    }
}

type Prise = WebSocket<MaybeTlsStream<Flux>>;

/// La connexion au relais, qui compte ce qu'elle envoie.
struct Ligne {
    prise: Prise,
    limite: Rc<Cell<Instant>>,
    debit: Debit,
    poignees: Debit,
    accueillie: bool,
}

impl Ligne {
    fn poster(&mut self, id: IdMembre, chiffre: &[u8]) -> Result<(), Fin> {
        self.debit.reste -= 1.0;
        Ok(self.prise.send(Trame::Binary([&id[..], chiffre].concat().into()))?)
    }

    fn envoyer(&mut self, id: IdMembre, membre: &mut Membre, paquet: &Paquet) -> Result<Vec<u8>, Fin> {
        let chiffre = membre.session.envoyer(paquet).map_err(|_| Fin::Coupure("Encryption failed.".into()))?;
        self.poster(id, &chiffre)?;
        Ok(chiffre)
    }
}

struct Moteur {
    acces: Acces,
    partagee: Zeroizing<[u8; 32]>,
    ordres: Receiver<Ordre>,
    interface: Interface,
    membres: HashMap<IdMembre, Membre>,
    envois: VecDeque<Envoi>,
    a_effacer: HashSet<[u8; 32]>,
    supprimes: VecDeque<u64>,
    /// Déjà dit : le répéter à chaque reconnexion noierait le fil.
    incompatible: bool,
    muet: bool,
    intrus: bool,
}

impl Moteur {
    fn tourner(mut self) {
        let mut echecs = 0;
        loop {
            self.interface.dire(Evenement::Lien(Lien::Connexion));
            let mut connecte_a = None;
            let fin = match self.connecter() {
                Ok((prise, limite)) => {
                    connecte_a = Some(Instant::now());
                    self.interface.dire(Evenement::Lien(Lien::Connecte));
                    let debit = Debit::new(TRAMES_RESERVE, TRAMES_PAR_SECONDE);
                    let poignees = Debit::new(POIGNEES_RESERVE, POIGNEES_PAR_SECONDE);
                    let mut ligne = Ligne { prise, limite, debit, poignees, accueillie: false };
                    let fin = self.converser(&mut ligne);
                    let _ = ligne.prise.close(None);
                    let _ = ligne.prise.flush();
                    fin
                }
                Err(raison) => Fin::Coupure(raison),
            };
            self.envois.clear();
            for (id, membre) in self.membres.drain() {
                if membre.cle.is_some() {
                    self.interface.dire(Evenement::Depart { id });
                }
            }
            let Fin::Coupure(raison) = fin else { return };
            if connecte_a.is_some_and(|debut| debut.elapsed() > Duration::from_secs(30)) {
                echecs = 0;
            }
            let reprise = Duration::from_secs(REPRISES[echecs.min(REPRISES.len() - 1)]);
            echecs += 1;
            self.interface.dire(Evenement::Lien(Lien::Coupe { raison, reprise }));
            if !self.patienter(reprise) {
                return;
            }
        }
    }

    /// Attend avant de réessayer. Renvoie faux si l'interface a fermé le lien entre-temps.
    fn patienter(&mut self, duree: Duration) -> bool {
        let echeance = Instant::now() + duree;
        loop {
            match self.ordres.recv_timeout(echeance.saturating_duration_since(Instant::now())) {
                Ok(Ordre::Pseudo(pseudo)) => self.acces.pseudo = pseudo,
                Ok(Ordre::Effacer { chez }) => self.retenir_brulage(chez),
                Ok(Ordre::Supprimer { id }) => self.retenir_suppression(id),
                Ok(Ordre::Envoyer { id, .. } | Ordre::Image { id, .. }) => self.interface.dire(Evenement::Parti { id, chiffre: Vec::new(), destinataires: Vec::new() }),
                Ok(Ordre::Ecrit) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => return true,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        }
    }

    fn connecter(&self) -> Result<(Prise, Rc<Cell<Instant>>), String> {
        let adresse = format!("{}/salon/{}", self.acces.relais, salon::identifiant(&self.acces.secret));
        let url = Url::parse(&adresse).map_err(|_| "The relay address isn't valid.".to_owned())?;
        let cibles = url.socket_addrs(|| None).map_err(|_| "Can't find the relay. Check your internet connection.".to_owned())?;
        let flux = cibles
            .iter()
            .take(ADRESSES_MAX)
            .find_map(|cible| TcpStream::connect_timeout(cible, DELAI_CONNEXION).ok())
            .ok_or("The relay isn't responding.")?;
        let regler = |lecture| flux.set_read_timeout(Some(lecture)).and_then(|()| flux.set_write_timeout(Some(DELAI_CONNEXION)));
        regler(DELAI_CONNEXION).map_err(|e| e.to_string())?;
        flux.set_nodelay(true).map_err(|e| e.to_string())?;
        let limite = Rc::new(Cell::new(Instant::now() + 2 * DELAI_CONNEXION));
        let copie = Flux { prise: flux.try_clone().map_err(|e| e.to_string())?, limite: limite.clone() };

        let reglages = WebSocketConfig::default().max_message_size(Some(TAILLE_MAX_TRAME)).max_frame_size(Some(TAILLE_MAX_TRAME));
        let (prise, _) = tungstenite::client_tls_with_config(adresse, copie, Some(reglages), Some(Connector::Rustls(TLS.clone()))).map_err(|e| match e {
            HandshakeError::Failure(erreur) => expliquer(&erreur),
            HandshakeError::Interrupted(_) => "The relay is taking too long to respond.".to_owned(),
        })?;
        regler(ATTENTE_LECTURE).map_err(|e| e.to_string())?;
        Ok((prise, limite))
    }

    fn converser(&mut self, ligne: &mut Ligne) -> Fin {
        let mut dernier_signe = Instant::now();
        loop {
            ligne.limite.set(Instant::now() + TOUR);
            match ligne.prise.read() {
                Ok(trame) => {
                    dernier_signe = Instant::now();
                    if let Err(fin) = self.traiter(ligne, trame) {
                        return fin;
                    }
                }
                Err(ErreurWs::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(erreur) => return erreur.into(),
            }
            if dernier_signe.elapsed() > SILENCE_MAX {
                return Fin::Coupure("The relay stopped responding.".into());
            }
            loop {
                match self.ordres.try_recv() {
                    Ok(ordre) => {
                        if let Err(fin) = self.obeir(ligne, ordre) {
                            return fin;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Fin::Voulue,
                }
            }
            if self.membres.values().any(|m| m.appele.is_some_and(|depuis| depuis.elapsed() > SILENCE_APPEL)) {
                self.signaler_incompatible();
            }
            if self.membres.values().any(|m| m.cle.is_none() && m.ouverte.is_some_and(|depuis| depuis.elapsed() > SILENCE_BONJOUR)) {
                self.signaler_muet();
            }
            if let Err(fin) = self.accuser(ligne).and_then(|()| self.avancer_image(ligne)) {
                return fin;
            }
        }
    }

    fn traiter(&mut self, ligne: &mut Ligne, trame: Trame) -> Result<(), Fin> {
        match trame {
            Trame::Text(texte) => match serde_json::from_str(&texte) {
                Ok(Annonce::Bienvenue { presents }) if !ligne.accueillie => {
                    ligne.accueillie = true;
                    for id in presents.iter().filter_map(|id| lire_id(id)).take(MEMBRES_MAX) {
                        let Ok((session, appel)) = Session::appeler(&self.acces.cle_privee, &self.partagee) else { continue };
                        self.membres.insert(id, Membre { deja_la: true, appele: Some(Instant::now()), ..Membre::new(session) });
                        ligne.poster(id, &appel)?;
                    }
                }
                Ok(Annonce::Arrivee { id }) => {
                    let Some(id) = lire_id(&id) else { return Ok(()) };
                    // Un relais malveillant pourrait glisser quelqu'un d'autre sous l'identifiant d'un membre présent.
                    self.oublier(id);
                    if self.membres.len() < MEMBRES_MAX && let Ok(session) = Session::attendre(&self.acces.cle_privee, &self.partagee) {
                        self.membres.insert(id, Membre::new(session));
                    }
                }
                Ok(Annonce::Depart { id }) => {
                    if let Some(id) = lire_id(&id) {
                        self.oublier(id);
                    }
                }
                _ => return Err(Fin::Coupure("This server isn't an aparte relay.".into())),
            },
            Trame::Binary(octets) => {
                let Some((id, chiffre)) = octets.split_first_chunk::<TAILLE_ID>() else { return Ok(()) };
                self.dechiffrer(ligne, *id, chiffre)?;
            }
            Trame::Close(_) => return Err(Fin::Coupure("The relay closed the connection.".into())),
            Trame::Ping(_) | Trame::Pong(_) | Trame::Frame(_) => {}
        }
        Ok(())
    }

    fn dechiffrer(&mut self, ligne: &mut Ligne, id: IdMembre, chiffre: &[u8]) -> Result<(), Fin> {
        let Some(membre) = self.membres.get_mut(&id) else { return Ok(()) };
        match membre.session.recevoir(chiffre) {
            Ok(Recu::Poignee { reponse, ouverte }) => {
                membre.appele = None;
                if let Some(reponse) = reponse {
                    if !ligne.poignees.prendre() {
                        self.membres.remove(&id);
                        return Ok(());
                    }
                    ligne.poster(id, &reponse)?;
                }
                if ouverte {
                    membre.ouverte = Some(Instant::now());
                    let cle = membre.session.cle_distante();
                    if !self.admettre(id, cle) {
                        return Ok(());
                    }
                    let Some(membre) = self.membres.get_mut(&id) else { return Ok(()) };
                    // Celui qui arrive se présente d'abord : avec l'invitation seule, on ne peut pas écouter les noms sans donner le sien.
                    if membre.deja_la {
                        ligne.envoyer(id, membre, &bonjour(&self.acces.pseudo))?;
                    }
                }
            }
            Ok(Recu::Paquet(paquet)) => {
                let duree = membre.session.retard();
                let nouveau = membre.retard_a_dire(duree);
                self.recevoir(ligne, id, paquet, chiffre)?;
                if nouveau {
                    self.interface.dire(Evenement::Retard { id, duree });
                }
            }
            Ok(Recu::Inconnu) => {}
            // Sans poignée de main réussie, c'est un inconnu qui n'a pas le secret : on l'ignore.
            // Sinon, seule sa session tombe : un membre ne doit pas pouvoir nous couper des autres.
            Err(SessionRompue) => {
                if self.membres.remove(&id).is_some_and(|m| m.cle.is_some()) {
                    self.interface.dire(Evenement::Rompu { id });
                } else if appel_trop_ancien(chiffre, &self.acces.cle_privee, &self.partagee) {
                    self.signaler_incompatible();
                }
            }
        }
        Ok(())
    }

    fn recevoir(&mut self, ligne: &mut Ligne, id: IdMembre, paquet: Paquet, chiffre: &[u8]) -> Result<(), Fin> {
        let Some(membre) = self.membres.get_mut(&id) else { return Ok(()) };
        if matches!(paquet, Paquet::Bonjour { .. } | Paquet::Message { .. } | Paquet::Effacer | Paquet::Supprimer { .. } | Paquet::Ecrit | Paquet::Image { indice: 0, .. }) && !membre.debit.prendre() {
            if membre.cle.is_some() && !std::mem::replace(&mut membre.averti, true) {
                self.interface.dire(Evenement::TropBavard { id });
            }
            return Ok(());
        }
        if let Paquet::Bonjour { pseudo, images, gestes } = paquet {
            return self.saluer(ligne, id, &pseudo, images, gestes);
        }
        let Some(cle) = membre.cle else { return Ok(()) };
        match paquet {
            Paquet::Message { id: numero, texte, reponse } => {
                membre.devoir(Paquet::Recu { id: numero });
                self.interface.dire(Evenement::Message { de: id, id: numero, texte, reponse, chiffre: chiffre.to_vec() });
            }
            Paquet::Recu { id: numero } => self.interface.dire(Evenement::Recu { de: id, id: numero }),
            Paquet::Effacer => {
                if membre.images {
                    membre.devoir(Paquet::Efface);
                }
                self.abandonner_images();
                self.interface.dire(Evenement::Efface { par: id });
            }
            Paquet::Efface => {
                self.a_effacer.remove(&cle);
                self.interface.dire(Evenement::EffaceChez { cle });
            }
            Paquet::Image { id: numero, indice, taille, donnees } => self.assembler(id, numero, indice, taille as usize, &donnees, chiffre),
            Paquet::Avance { id: numero, morceaux } => self.noter_avance(id, numero, morceaux),
            Paquet::Supprimer { mut ids } => {
                ids.truncate(SUPPRESSIONS_MAX);
                if membre.reception.as_ref().is_some_and(|r| ids.contains(&r.id)) {
                    membre.reception = None;
                }
                membre.devoir(Paquet::Supprimes { ids: ids.clone() });
                self.interface.dire(Evenement::Supprime { par: id, ids });
            }
            Paquet::Ecrit => self.interface.dire(Evenement::Ecrit { par: id }),
            Paquet::Supprimes { ids } => self.interface.dire(Evenement::SupprimeChez { cle, ids }),
            Paquet::Bonjour { .. } => {}
        }
        Ok(())
    }

    /// Écarte un membre qui n'a pas sa place dans une discussion à deux, avant de rien lui dire.
    fn admettre(&mut self, id: IdMembre, cle: Option<[u8; 32]>) -> bool {
        let (Some(place), Some(cle)) = (&self.acces.place, cle) else { return true };
        let copie = cle == place.moi;
        if !copie && place.attendu.is_none_or(|attendu| attendu == Adresse::de_cle(&cle)) {
            return true;
        }
        self.membres.remove(&id);
        if !copie && !std::mem::replace(&mut self.intrus, true) {
            self.interface.dire(Evenement::Intrus);
        }
        false
    }

    fn saluer(&mut self, ligne: &mut Ligne, id: IdMembre, pseudo: &str, images: bool, gestes: bool) -> Result<(), Fin> {
        let Some(membre) = self.membres.get_mut(&id) else { return Ok(()) };
        // La place a pu être prise depuis la poignée de main.
        let cle = membre.session.cle_distante();
        if !self.admettre(id, cle) {
            return Ok(());
        }
        let Some(membre) = self.membres.get_mut(&id) else { return Ok(()) };
        let (Some(pseudo), Some(cle)) = (nettoyer_pseudo(pseudo), membre.session.cle_distante()) else {
            if membre.cle.is_none() {
                self.signaler_muet();
            }
            return Ok(());
        };
        if let Some(place) = &mut self.acces.place {
            place.attendu = Some(Adresse::de_cle(&cle));
        }
        let premier = membre.cle.replace(cle).is_none();
        (membre.images, membre.gestes) = (images, gestes);
        if premier {
            if !membre.deja_la {
                ligne.envoyer(id, membre, &bonjour(&self.acces.pseudo))?;
            }
            if self.a_effacer.contains(&cle) {
                ligne.envoyer(id, membre, &Paquet::Effacer)?;
                // Une ancienne version ne confirme jamais : un seul envoi, sinon chaque retour effacerait tout.
                if !images {
                    self.a_effacer.remove(&cle);
                }
            }
            if gestes && !self.supprimes.is_empty() {
                ligne.envoyer(id, membre, &Paquet::Supprimer { ids: self.supprimes.iter().copied().collect() })?;
            }
            // Une seule session par clé : sinon, un membre affiché parti pourrait continuer à lire par l'ancienne.
            self.membres.retain(|autre, m| *autre == id || m.cle != Some(cle));
        }
        self.interface.dire(Evenement::Arrivee { id, cle, pseudo });
        Ok(())
    }

    fn assembler(&mut self, de: IdMembre, id: u64, indice: u32, taille: usize, donnees: &str, chiffre: &[u8]) {
        let Some(membre) = self.membres.get_mut(&de) else { return };
        if indice == 0 {
            let acceptable = (1..=photo::TAILLE_MAX).contains(&taille);
            membre.reception = acceptable.then(|| Reception { id, taille, morceaux: 0, octets: Zeroizing::new(Vec::with_capacity(taille)) });
        }
        let Some(reception) = membre.reception.as_mut().filter(|r| (r.id, r.taille, r.morceaux) == (id, taille, indice)) else { return };
        let Some(morceau) = BASE64.decode(donnees).ok().filter(|m| m.len() == MORCEAU) else { return membre.reception = None };
        let utile = MORCEAU.min(taille - reception.octets.len());
        reception.octets.extend_from_slice(&morceau[..utile]);
        reception.morceaux += 1;
        let (arrives, total) = (reception.morceaux, morceaux(taille));
        if arrives == total || arrives.is_multiple_of(PAS_ACCUSE) {
            membre.devoir(Paquet::Avance { id, morceaux: arrives });
        }
        if arrives < total {
            return self.interface.dire(Evenement::Transfert { de: Some(de), id, part: arrives as f32 / total as f32 });
        }
        let pixels = membre.reception.take().and_then(|r| photo::relire(&r.octets)).map(Arc::new);
        self.interface.dire(Evenement::Image { de, id, pixels, chiffre: chiffre[..chiffre.len().min(256)].to_vec() });
    }

    fn noter_avance(&mut self, de: IdMembre, id: u64, arrives: u32) {
        let Some(envoi) = self.envois.front_mut().filter(|e| e.id == id) else { return };
        let total = morceaux(envoi.jpeg.len());
        let Some(cible) = envoi.cibles.iter_mut().find(|c| c.id == de && c.arrives < arrives && arrives <= c.partis) else { return };
        cible.arrives = arrives;
        cible.vue = Instant::now();
        if arrives == total {
            self.interface.dire(Evenement::Recu { de, id });
        }
        let somme: u32 = envoi.cibles.iter().map(|c| c.arrives).sum();
        self.interface.dire(Evenement::Transfert { de: None, id, part: somme as f32 / (total * envoi.cibles.len() as u32) as f32 });
    }

    /// Envoie ce que le débit permet de la première image en attente. Les messages passent entre les morceaux.
    fn avancer_image(&mut self, ligne: &mut Ligne) -> Result<(), Fin> {
        let Some(envoi) = self.envois.front() else { return Ok(()) };
        let total = morceaux(envoi.jpeg.len());
        let trainards: Vec<_> = envoi.cibles.iter().filter(|c| c.traine(total)).map(|c| c.id).collect();
        // Il bloquerait de la même façon chacune des images qui attendent derrière celle-ci.
        for envoi in &mut self.envois {
            envoi.cibles.retain(|c| self.membres.contains_key(&c.id) && !trainards.contains(&c.id));
        }
        let Some(envoi) = self.envois.front_mut() else { return Ok(()) };
        if envoi.cibles.iter().all(|c| c.arrives == total) {
            // Ceux qui ont tout reçu sont déjà comptés : la barre de progression n'a plus lieu d'être.
            self.interface.dire(Evenement::Transfert { de: None, id: envoi.id, part: 1.0 });
            self.envois.pop_front();
            return Ok(());
        }
        loop {
            let mut parti = false;
            for cible in envoi.cibles.iter_mut().filter(|c| c.partis < total && c.partis < c.arrives + FENETRE) {
                let Some(membre) = self.membres.get_mut(&cible.id) else { continue };
                if ligne.debit.reste() < TRAMES_HORS_IMAGES {
                    return Ok(());
                }
                let debut = cible.partis as usize * MORCEAU;
                let mut morceau = Zeroizing::new(envoi.jpeg[debut..envoi.jpeg.len().min(debut + MORCEAU)].to_vec());
                morceau.resize(MORCEAU, 0);
                let paquet = Paquet::Image { id: envoi.id, indice: cible.partis, taille: envoi.jpeg.len() as u32, donnees: BASE64.encode(&*morceau) };
                ligne.envoyer(cible.id, membre, &paquet)?;
                if cible.partis == 0 {
                    cible.debut = Instant::now();
                    cible.vue = cible.debut;
                }
                cible.partis += 1;
                parti = true;
            }
            if !parti {
                return Ok(());
            }
        }
    }

    fn accuser(&mut self, ligne: &mut Ligne) -> Result<(), Fin> {
        for (id, membre) in &mut self.membres {
            while ligne.debit.reste() >= 1.0 && let Some(du) = membre.dus.pop_front() {
                ligne.envoyer(*id, membre, &du)?;
            }
        }
        Ok(())
    }

    fn abandonner_images(&mut self) {
        self.envois.clear();
        self.membres.values_mut().for_each(|membre| membre.reception = None);
    }

    fn obeir(&mut self, ligne: &mut Ligne, ordre: Ordre) -> Result<(), Fin> {
        match ordre {
            Ordre::Envoyer { id, texte, reponse } => {
                let (destinataires, chiffre) = self.diffuser(ligne, &Paquet::Message { id, texte, reponse })?;
                self.interface.dire(Evenement::Parti { id, chiffre, destinataires });
            }
            Ordre::Image { id, jpeg } => {
                let cibles: Vec<_> = self
                    .membres
                    .iter()
                    .filter(|(_, membre)| membre.cle.is_some() && membre.images)
                    .map(|(id, _)| Cible { id: *id, partis: 0, arrives: 0, debut: Instant::now(), vue: Instant::now() })
                    .collect();
                self.interface.dire(Evenement::Parti { id, chiffre: Vec::new(), destinataires: cibles.iter().map(|c| c.id).collect() });
                if !cibles.is_empty() && !jpeg.is_empty() {
                    self.envois.push_back(Envoi { id, jpeg: jpeg.into(), cibles });
                }
            }
            Ordre::Effacer { chez } => {
                self.retenir_brulage(chez);
                self.abandonner_images();
                self.diffuser(ligne, &Paquet::Effacer)?;
                for membre in self.membres.values().filter(|m| !m.images) {
                    membre.cle.map(|cle| self.a_effacer.remove(&cle));
                }
            }
            Ordre::Supprimer { id } => {
                self.retenir_suppression(id);
                self.envois.retain(|envoi| envoi.id != id);
                self.gesticuler(ligne, &Paquet::Supprimer { ids: vec![id] })?;
            }
            Ordre::Ecrit => self.gesticuler(ligne, &Paquet::Ecrit)?,
            Ordre::Pseudo(pseudo) => {
                self.diffuser(ligne, &bonjour(&pseudo))?;
                self.acces.pseudo = pseudo;
            }
        }
        Ok(())
    }

    /// Une ancienne version ne saurait pas quoi faire de ce paquet.
    fn gesticuler(&mut self, ligne: &mut Ligne, paquet: &Paquet) -> Result<(), Fin> {
        for (id, membre) in self.membres.iter_mut().filter(|(_, membre)| membre.cle.is_some() && membre.gestes) {
            ligne.envoyer(*id, membre, paquet)?;
        }
        Ok(())
    }

    /// Tout sera effacé chez ceux qui ont pu lire : redire chaque suppression n'apporterait plus rien.
    fn retenir_brulage(&mut self, chez: Vec<[u8; 32]>) {
        self.a_effacer.extend(chez);
        self.supprimes.clear();
    }

    fn retenir_suppression(&mut self, id: u64) {
        if self.supprimes.len() >= SUPPRESSIONS_MAX {
            self.supprimes.pop_front();
        }
        self.supprimes.push_back(id);
    }

    /// Renvoie ceux à qui le paquet est parti, et l'une des trames chiffrées.
    fn diffuser(&mut self, ligne: &mut Ligne, paquet: &Paquet) -> Result<(Vec<IdMembre>, Vec<u8>), Fin> {
        let (mut destinataires, mut chiffre) = (Vec::new(), Vec::new());
        for (id, membre) in self.membres.iter_mut().filter(|(_, membre)| membre.cle.is_some()) {
            chiffre = ligne.envoyer(*id, membre, paquet)?;
            destinataires.push(*id);
        }
        Ok((destinataires, chiffre))
    }

    fn signaler_incompatible(&mut self) {
        if !std::mem::replace(&mut self.incompatible, true) {
            self.interface.dire(Evenement::Incompatible);
        }
    }

    fn signaler_muet(&mut self) {
        if !std::mem::replace(&mut self.muet, true) {
            self.interface.dire(Evenement::Muet);
        }
    }

    fn oublier(&mut self, id: IdMembre) {
        if self.membres.remove(&id).is_some_and(|m| m.cle.is_some()) {
            self.interface.dire(Evenement::Depart { id });
        }
    }
}

fn bonjour(pseudo: &str) -> Paquet {
    Paquet::Bonjour { pseudo: pseudo.to_owned(), images: true, gestes: true }
}

fn lire_id(texte: &str) -> Option<IdMembre> {
    if texte.len() != TAILLE_ID * 2 || !texte.is_ascii() {
        return None;
    }
    let mut id = [0u8; TAILLE_ID];
    for (octet, paire) in id.iter_mut().zip(texte.as_bytes().chunks(2)) {
        *octet = u8::from_str_radix(std::str::from_utf8(paire).ok()?, 16).ok()?;
    }
    Some(id)
}

fn expliquer(erreur: &ErreurWs) -> String {
    match erreur {
        ErreurWs::Http(reponse) => match reponse.status().as_u16() {
            409 => "This chat is full.".into(),
            429 => "Too many connections from this network. Try again in a moment.".into(),
            404 => "This server isn't an aparte relay.".into(),
            code => format!("The relay refused the connection (error {code})."),
        },
        ErreurWs::Tls(_) => "The relay's certificate isn't valid. This network may be intercepting connections.".into(),
        ErreurWs::Io(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            "The relay's certificate isn't valid. This network may be intercepting connections.".into()
        }
        _ => "The connection to the relay was lost.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_retard_ne_se_dit_qu_une_fois_par_membre() {
        let mut membre = Membre::new(Session::attendre(&[1; 32], &[2; 32]).unwrap());
        let (court, long) = (RETARD_MAX, RETARD_MAX + Duration::from_secs(1));
        assert!(!membre.retard_a_dire(long), "un inconnu fait parler l'appli");
        membre.cle = Some([3; 32]);
        assert_eq!([court, long, court, long, long].map(|duree| membre.retard_a_dire(duree)), [false, true, false, false, false]);
    }

    #[test]
    fn le_tls_propose_d_abord_un_echange_hybride() {
        let propose: Vec<_> = TLS.crypto_provider().kx_groups.iter().map(|groupe| groupe.name()).collect();
        assert_eq!(propose[0], rustls::NamedGroup::X25519MLKEM768, "{propose:?}");
    }

    #[test]
    #[ignore = "passe par le relais en ligne"]
    fn le_relais_en_ligne_accepte_l_echange_hybride() {
        let mut lien = rustls::ClientConnection::new(TLS.clone(), "aparte.codealuxz.fr".try_into().unwrap()).unwrap();
        let mut flux = TcpStream::connect("aparte.codealuxz.fr:443").unwrap();
        while lien.is_handshaking() {
            lien.complete_io(&mut flux).unwrap();
        }
        assert_eq!(lien.negotiated_key_exchange_group().unwrap().name(), rustls::NamedGroup::X25519MLKEM768);
        assert_eq!(lien.protocol_version(), Some(rustls::ProtocolVersion::TLSv1_3));
    }
}
