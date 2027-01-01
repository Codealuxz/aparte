//! Le lien avec le relais. Tourne dans son propre fil et parle à l'interface par messages.

use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Once;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Error as ErreurWs, HandshakeError, Message as Trame, WebSocket};
use url::Url;
use zeroize::Zeroizing;

use crate::salon;
use crate::session::{Paquet, Recu, Session, SessionRompue};

const DELAI_CONNEXION: Duration = Duration::from_secs(8);
const ATTENTE_LECTURE: Duration = Duration::from_millis(40);
/// Le relais envoie un ping toutes les 25 s : au-delà de trois absences, le lien est mort.
const SILENCE_MAX: Duration = Duration::from_secs(80);
const REPRISES: [u64; 5] = [1, 2, 5, 10, 20];
const TAILLE_MAX_TRAME: usize = 64 * 1024;
const TAILLE_ID: usize = 8;

pub type IdMembre = [u8; TAILLE_ID];

#[derive(Clone)]
pub struct Acces {
    pub relais: String,
    pub secret: Zeroizing<[u8; 32]>,
    pub cle_privee: Zeroizing<[u8; 32]>,
    pub pseudo: String,
}

pub enum Ordre {
    Envoyer { id: u64, texte: String },
    Effacer,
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
    Message { de: IdMembre, id: u64, texte: String, chiffre: Vec<u8> },
    Parti { id: u64, chiffre: Vec<u8>, destinataires: usize },
    Recu { id: u64 },
    Efface { par: IdMembre },
}

/// Le lien se ferme tout seul quand cette poignée est détruite.
pub struct Reseau {
    ordres: Sender<Ordre>,
    pub evenements: Receiver<Evenement>,
}

impl Reseau {
    pub fn demarrer(acces: Acces, reveiller: impl Fn() + Send + 'static) -> Self {
        static TLS: Once = Once::new();
        TLS.call_once(|| {
            // Une erreur ici signifie qu'un fournisseur est déjà en place : rien à faire.
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        });
        let (ordres, ordres_recus) = mpsc::channel();
        let (emetteur, evenements) = mpsc::channel();
        std::thread::spawn(move || {
            Moteur {
                partagee: salon::cle_partagee(&acces.secret),
                acces,
                ordres: ordres_recus,
                interface: Interface { emetteur, reveiller: Box::new(reveiller) },
                membres: HashMap::new(),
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

struct Membre {
    session: Session,
    pseudo: Option<String>,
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

type Prise = WebSocket<MaybeTlsStream<TcpStream>>;

struct Moteur {
    acces: Acces,
    partagee: Zeroizing<[u8; 32]>,
    ordres: Receiver<Ordre>,
    interface: Interface,
    membres: HashMap<IdMembre, Membre>,
}

impl Moteur {
    fn tourner(mut self) {
        let mut echecs = 0;
        loop {
            self.interface.dire(Evenement::Lien(Lien::Connexion));
            let mut connecte_a = None;
            let fin = match self.connecter() {
                Ok(mut prise) => {
                    connecte_a = Some(Instant::now());
                    self.interface.dire(Evenement::Lien(Lien::Connecte));
                    let fin = self.converser(&mut prise);
                    let _ = prise.close(None);
                    let _ = prise.flush();
                    fin
                }
                Err(raison) => Fin::Coupure(raison),
            };
            for (id, membre) in self.membres.drain() {
                if membre.pseudo.is_some() {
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
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => return true,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        }
    }

    fn connecter(&self) -> Result<Prise, String> {
        let adresse = format!("{}/salon/{}", self.acces.relais, salon::identifiant(&self.acces.secret));
        let url = Url::parse(&adresse).map_err(|_| "Adresse du relais illisible.".to_owned())?;
        let cibles = url.socket_addrs(|| None).map_err(|_| "Relais introuvable. Vérifie ta connexion internet.".to_owned())?;
        let flux = cibles
            .iter()
            .find_map(|cible| TcpStream::connect_timeout(cible, DELAI_CONNEXION).ok())
            .ok_or("Le relais ne répond pas.")?;
        let regler = |lecture| flux.set_read_timeout(Some(lecture)).and_then(|()| flux.set_write_timeout(Some(DELAI_CONNEXION)));
        regler(DELAI_CONNEXION).map_err(|e| e.to_string())?;
        flux.set_nodelay(true).map_err(|e| e.to_string())?;
        let copie = flux.try_clone().map_err(|e| e.to_string())?;

        let reglages = WebSocketConfig::default().max_message_size(Some(TAILLE_MAX_TRAME)).max_frame_size(Some(TAILLE_MAX_TRAME));
        let (prise, _) = tungstenite::client_tls_with_config(adresse, copie, Some(reglages), None).map_err(|e| match e {
            HandshakeError::Failure(erreur) => expliquer(&erreur),
            HandshakeError::Interrupted(_) => "Le relais met trop de temps à répondre.".to_owned(),
        })?;
        regler(ATTENTE_LECTURE).map_err(|e| e.to_string())?;
        Ok(prise)
    }

    fn converser(&mut self, prise: &mut Prise) -> Fin {
        let mut dernier_signe = Instant::now();
        loop {
            match prise.read() {
                Ok(trame) => {
                    dernier_signe = Instant::now();
                    if let Err(fin) = self.traiter(prise, trame) {
                        return fin;
                    }
                }
                Err(ErreurWs::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(erreur) => return erreur.into(),
            }
            if dernier_signe.elapsed() > SILENCE_MAX {
                return Fin::Coupure("Le relais ne répond plus.".into());
            }
            loop {
                match self.ordres.try_recv() {
                    Ok(ordre) => {
                        if let Err(fin) = self.obeir(prise, ordre) {
                            return fin;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Fin::Voulue,
                }
            }
        }
    }

    fn traiter(&mut self, prise: &mut Prise, trame: Trame) -> Result<(), Fin> {
        match trame {
            Trame::Text(texte) => match serde_json::from_str(&texte) {
                Ok(Annonce::Bienvenue { presents }) => {
                    for id in presents.iter().filter_map(|id| lire_id(id)) {
                        let Ok((session, appel)) = Session::appeler(&self.acces.cle_privee, &self.partagee) else { continue };
                        self.membres.insert(id, Membre { session, pseudo: None });
                        poster(prise, id, &appel)?;
                    }
                }
                Ok(Annonce::Arrivee { id }) => {
                    if let (Some(id), Ok(session)) = (lire_id(&id), Session::attendre(&self.acces.cle_privee, &self.partagee)) {
                        self.membres.insert(id, Membre { session, pseudo: None });
                    }
                }
                Ok(Annonce::Depart { id }) => {
                    if let Some(id) = lire_id(&id) {
                        self.oublier(id);
                    }
                }
                Err(_) => return Err(Fin::Coupure("Ce serveur n'est pas un relais aparte.".into())),
            },
            Trame::Binary(octets) => {
                let Some((id, chiffre)) = octets.split_first_chunk::<TAILLE_ID>() else { return Ok(()) };
                self.dechiffrer(prise, *id, chiffre)?;
            }
            Trame::Close(_) => return Err(Fin::Coupure("Le relais a fermé la connexion.".into())),
            Trame::Ping(_) | Trame::Pong(_) | Trame::Frame(_) => {}
        }
        Ok(())
    }

    fn dechiffrer(&mut self, prise: &mut Prise, id: IdMembre, chiffre: &[u8]) -> Result<(), Fin> {
        let Some(membre) = self.membres.get_mut(&id) else { return Ok(()) };
        match membre.session.recevoir(chiffre) {
            Ok(Recu::Poignee { reponse, ouverte }) => {
                if let Some(reponse) = reponse {
                    poster(prise, id, &reponse)?;
                }
                if ouverte {
                    let bonjour = Paquet::Bonjour { pseudo: self.acces.pseudo.clone() };
                    envoyer(prise, id, membre, &bonjour)?;
                }
            }
            Ok(Recu::Paquet(paquet)) => {
                let presente = membre.pseudo.is_some();
                match paquet {
                    Paquet::Bonjour { pseudo } => {
                        let (Some(pseudo), Some(cle)) = (nettoyer_pseudo(&pseudo), membre.session.cle_distante()) else { return Ok(()) };
                        membre.pseudo = Some(pseudo.clone());
                        self.interface.dire(Evenement::Arrivee { id, cle, pseudo });
                    }
                    Paquet::Message { id: numero, texte } if presente => {
                        envoyer(prise, id, membre, &Paquet::Recu { id: numero })?;
                        self.interface.dire(Evenement::Message { de: id, id: numero, texte, chiffre: chiffre.to_vec() });
                    }
                    Paquet::Recu { id: numero } if presente => self.interface.dire(Evenement::Recu { id: numero }),
                    Paquet::Effacer if presente => self.interface.dire(Evenement::Efface { par: id }),
                    _ => {}
                }
            }
            // Sans poignée de main réussie, c'est un inconnu qui n'a pas le secret : on l'ignore.
            Err(SessionRompue) if membre.pseudo.is_none() => {
                self.membres.remove(&id);
            }
            Err(SessionRompue) => return Err(Fin::Coupure("Une trame a été perdue ou modifiée en route.".into())),
        }
        Ok(())
    }

    fn obeir(&mut self, prise: &mut Prise, ordre: Ordre) -> Result<(), Fin> {
        match ordre {
            Ordre::Envoyer { id, texte } => {
                let trames = self.diffuser(prise, &Paquet::Message { id, texte })?;
                let destinataires = trames.len();
                let chiffre = trames.into_iter().next().unwrap_or_default();
                self.interface.dire(Evenement::Parti { id, chiffre, destinataires });
            }
            Ordre::Effacer => {
                self.diffuser(prise, &Paquet::Effacer)?;
            }
            Ordre::Pseudo(pseudo) => {
                self.acces.pseudo = pseudo.clone();
                self.diffuser(prise, &Paquet::Bonjour { pseudo })?;
            }
        }
        Ok(())
    }

    fn diffuser(&mut self, prise: &mut Prise, paquet: &Paquet) -> Result<Vec<Vec<u8>>, Fin> {
        self.membres
            .iter_mut()
            .filter(|(_, membre)| membre.pseudo.is_some())
            .map(|(id, membre)| envoyer(prise, *id, membre, paquet))
            .collect()
    }

    fn oublier(&mut self, id: IdMembre) {
        if self.membres.remove(&id).is_some_and(|m| m.pseudo.is_some()) {
            self.interface.dire(Evenement::Depart { id });
        }
    }
}

fn envoyer(prise: &mut Prise, id: IdMembre, membre: &mut Membre, paquet: &Paquet) -> Result<Vec<u8>, Fin> {
    let chiffre = membre.session.envoyer(paquet).map_err(|_| Fin::Coupure("Le chiffrement a échoué.".into()))?;
    poster(prise, id, &chiffre)?;
    Ok(chiffre)
}

fn poster(prise: &mut Prise, id: IdMembre, chiffre: &[u8]) -> Result<(), Fin> {
    Ok(prise.send(Trame::Binary([&id[..], chiffre].concat().into()))?)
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

pub const PSEUDO_MAX: usize = 24;

/// Retire les caractères invisibles, qui permettraient d'imiter le pseudo d'un autre.
pub fn nettoyer_pseudo(pseudo: &str) -> Option<String> {
    let propre: String = pseudo
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}'))
        .take(PSEUDO_MAX)
        .collect();
    let propre = propre.trim().to_owned();
    (!propre.is_empty()).then_some(propre)
}

fn expliquer(erreur: &ErreurWs) -> String {
    match erreur {
        ErreurWs::Http(reponse) => match reponse.status().as_u16() {
            409 => "Le salon est plein.".into(),
            429 => "Trop de connexions depuis ce réseau. Réessaie dans un instant.".into(),
            404 => "Ce serveur n'est pas un relais aparte.".into(),
            code => format!("Le relais a refusé la connexion (erreur {code})."),
        },
        ErreurWs::Tls(_) => "Le certificat du relais n'est pas valide. Ce réseau intercepte peut-être les connexions.".into(),
        ErreurWs::Io(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            "Le certificat du relais n'est pas valide. Ce réseau intercepte peut-être les connexions.".into()
        }
        _ => "La connexion au relais a été coupée.".into(),
    }
}
