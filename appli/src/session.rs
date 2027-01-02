//! Chiffrement de bout en bout entre deux membres, avec le protocole Noise (bibliothèque `snow`).
//! XXpsk0 : les deux prouvent qu'ils ont le secret du salon, puis leur identité, et les clés
//! de session sont jetables. Un coffre volé demain ne déchiffre pas les échanges d'hier.

use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState, TransportState};

use crate::coffre::ErreurCoffre;

const PROTOCOLE: &str = "Noise_XXpsk0_25519_ChaChaPoly_BLAKE2s";
const PALIER_BOURRAGE: usize = 256;
const TAILLE_MAX_NOISE: usize = 65535;
pub const TEXTE_MAX: usize = 4000;
/// Un morceau d'image, avant chiffrement : avec son habillage, il tient dans les 40 Kio que le relais accepte.
pub const MORCEAU: usize = 28 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Paquet {
    Bonjour {
        pseudo: String,
        /// Absent des premières versions : elles coupent le lien devant un paquet qu'elles ne connaissent pas.
        #[serde(default)]
        images: bool,
        /// Sait supprimer un message, et dire qu'il écrit, depuis la 1.2.
        #[serde(default)]
        gestes: bool,
    },
    Message {
        id: u64,
        texte: String,
        /// Une ancienne version l'ignore et affiche le texte seul.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reponse: Option<Reference>,
    },
    Recu { id: u64 },
    Effacer,
    /// La conversation a bien été effacée ici.
    Efface,
    /// Un morceau d'image. Tous font la même longueur, le dernier est complété par des zéros.
    Image { id: u64, indice: u32, taille: u32, donnees: String },
    /// Nombre de morceaux arrivés : sans cet accusé, l'expéditeur attend.
    Avance { id: u64, morceaux: u32 },
    /// Retire des messages de celui qui parle, et de lui seul.
    Supprimer { ids: Vec<u64> },
    /// Ces messages n'existent plus ici.
    Supprimes { ids: Vec<u64> },
    /// Est en train d'écrire. À redire tant que ça dure.
    Ecrit,
}

/// Le message auquel on répond. Jamais son texte : sinon, on pourrait faire dire n'importe quoi à quelqu'un, et un nouveau
/// venu lirait ce qui s'est écrit avant lui.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    pub auteur: [u8; 32],
    pub id: u64,
}

#[derive(Debug)]
pub struct SessionRompue;

impl From<snow::Error> for SessionRompue {
    fn from(_: snow::Error) -> Self {
        Self
    }
}

enum Etape {
    Poignee(Box<HandshakeState>),
    Ouverte(Box<TransportState>),
    Rompue,
}

pub struct Session {
    etape: Etape,
}

pub enum Recu {
    /// La poignée de main avance : réponse éventuelle à renvoyer.
    Poignee { reponse: Option<Vec<u8>>, ouverte: bool },
    Paquet(Paquet),
    /// Authentique, mais écrit par une version plus récente.
    Inconnu,
}

/// Génère l'identité d'un membre : clé privée, clé publique.
pub fn nouvelle_identite() -> Result<([u8; 32], [u8; 32]), ErreurCoffre> {
    let echec = || ErreurCoffre::Disque("couldn't create your identity".into());
    let paire = Builder::new(PROTOCOLE.parse().map_err(|_| echec())?).generate_keypair().map_err(|_| echec())?;
    Ok((paire.private.as_slice().try_into().map_err(|_| echec())?, paire.public.as_slice().try_into().map_err(|_| echec())?))
}

impl Session {
    /// Le dernier arrivé appelle chaque membre déjà présent.
    pub fn appeler(cle_privee: &[u8; 32], cle_partagee: &[u8; 32]) -> Result<(Self, Vec<u8>), SessionRompue> {
        let mut poignee = constructeur(cle_privee, cle_partagee)?.build_initiator()?;
        let premier = ecrire_poignee(&mut poignee)?;
        Ok((Self { etape: Etape::Poignee(Box::new(poignee)) }, premier))
    }

    pub fn attendre(cle_privee: &[u8; 32], cle_partagee: &[u8; 32]) -> Result<Self, SessionRompue> {
        let poignee = constructeur(cle_privee, cle_partagee)?.build_responder()?;
        Ok(Self { etape: Etape::Poignee(Box::new(poignee)) })
    }

    pub fn recevoir(&mut self, trame: &[u8]) -> Result<Recu, SessionRompue> {
        let mut tampon = zeroize::Zeroizing::new(vec![0u8; TAILLE_MAX_NOISE]);
        match &mut self.etape {
            Etape::Rompue => Err(SessionRompue),
            Etape::Ouverte(transport) => {
                let taille = transport.read_message(trame, &mut tampon)?;
                Ok(debourrer(&tampon[..taille]).map_or(Recu::Inconnu, Recu::Paquet))
            }
            Etape::Poignee(poignee) => {
                poignee.read_message(trame, &mut tampon)?;
                let reponse = if poignee.is_handshake_finished() { None } else { Some(ecrire_poignee(poignee)?) };
                let ouverte = poignee.is_handshake_finished();
                if ouverte && let Etape::Poignee(finie) = std::mem::replace(&mut self.etape, Etape::Rompue) {
                    self.etape = Etape::Ouverte(Box::new(finie.into_transport_mode()?));
                }
                Ok(Recu::Poignee { reponse, ouverte })
            }
        }
    }

    pub fn envoyer(&mut self, paquet: &Paquet) -> Result<Vec<u8>, SessionRompue> {
        let Etape::Ouverte(transport) = &mut self.etape else { return Err(SessionRompue) };
        let clair = bourrer(paquet)?;
        let mut trame = vec![0u8; clair.len() + 16];
        let taille = transport.write_message(&clair, &mut trame)?;
        trame.truncate(taille);
        Ok(trame)
    }

    pub fn cle_distante(&self) -> Option<[u8; 32]> {
        match &self.etape {
            Etape::Ouverte(transport) => transport.get_remote_static()?.try_into().ok(),
            _ => None,
        }
    }
}

fn constructeur<'a>(cle_privee: &'a [u8; 32], cle_partagee: &'a [u8; 32]) -> Result<Builder<'a>, SessionRompue> {
    let protocole = PROTOCOLE.parse().map_err(|_| SessionRompue)?;
    Ok(Builder::new(protocole).local_private_key(cle_privee)?.psk(0, cle_partagee)?)
}

fn ecrire_poignee(poignee: &mut HandshakeState) -> Result<Vec<u8>, SessionRompue> {
    let mut trame = vec![0u8; 256];
    let taille = poignee.write_message(&[], &mut trame)?;
    trame.truncate(taille);
    Ok(trame)
}

/// Arrondit la taille : le relais ne peut pas distinguer « oui » d'une phrase entière.
fn bourrer(paquet: &Paquet) -> Result<zeroize::Zeroizing<Vec<u8>>, SessionRompue> {
    let json = zeroize::Zeroizing::new(serde_json::to_vec(paquet).map_err(|_| SessionRompue)?);
    let taille = (4 + json.len()).next_multiple_of(PALIER_BOURRAGE);
    if taille + 16 > TAILLE_MAX_NOISE {
        return Err(SessionRompue);
    }
    let mut clair = zeroize::Zeroizing::new(Vec::with_capacity(taille));
    clair.extend_from_slice(&(json.len() as u32).to_le_bytes());
    clair.extend_from_slice(&json);
    clair.resize(taille, 0);
    Ok(clair)
}

fn debourrer(clair: &[u8]) -> Option<Paquet> {
    let (taille, reste) = clair.split_first_chunk::<4>()?;
    serde_json::from_slice(reste.get(..u32::from_le_bytes(*taille) as usize)?).ok()
}
