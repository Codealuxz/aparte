//! Le salon : un secret de 256 bits que seuls les membres possèdent, et l'invitation qui le transporte.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use url::{Host, Url};
use zeroize::Zeroizing;

use crate::adresse::{Adresse, TAILLE_ADRESSE};

const PREFIXE: &str = "aparte-";
const VERSION: u8 = 2;
const TAILLE_CONTROLE: usize = 4;
const DEBUT_RELAIS: usize = 1 + 32 + TAILLE_ADRESSE;
const TAILLE_MAX_INVITATION: usize = 1024;

pub struct Invitation {
    pub secret: [u8; 32],
    /// Adresse de celui qui invite : l'invité sait d'office que c'est bien lui.
    pub inviteur: Adresse,
    pub relais: String,
}

impl Invitation {
    pub fn ecrire(&self) -> String {
        let mut octets = Zeroizing::new(vec![VERSION]);
        octets.extend_from_slice(&self.secret);
        octets.extend_from_slice(&self.inviteur.0);
        octets.extend_from_slice(self.relais.as_bytes());
        let controle = Sha256::digest(&*octets);
        octets.extend_from_slice(&controle[..TAILLE_CONTROLE]);
        format!("{PREFIXE}{}", URL_SAFE_NO_PAD.encode(&*octets))
    }

    pub fn lire(texte: &str) -> Result<Self, &'static str> {
        const INVALIDE: &str = "Cette invitation est incomplète ou mal copiée.";
        // Une invitation collée depuis une messagerie arrive souvent coupée en plusieurs lignes.
        let texte: String = texte.split_whitespace().collect();
        let corps = texte.strip_prefix(PREFIXE).ok_or("Une invitation commence par « aparte- ».")?;
        if corps.len() > TAILLE_MAX_INVITATION {
            return Err(INVALIDE);
        }
        let octets = Zeroizing::new(URL_SAFE_NO_PAD.decode(corps).map_err(|_| INVALIDE)?);
        if octets.len() <= 1 + 32 + TAILLE_CONTROLE {
            return Err(INVALIDE);
        }
        let (donnees, controle) = octets.split_at(octets.len() - TAILLE_CONTROLE);
        if Sha256::digest(donnees)[..TAILLE_CONTROLE] != *controle {
            return Err(INVALIDE);
        }
        if donnees[0] != VERSION {
            return Err("Cette invitation vient d'une autre version d'aparte.");
        }
        let (entete, relais) = donnees.split_at_checked(DEBUT_RELAIS).ok_or(INVALIDE)?;
        Ok(Self {
            secret: entete[1..33].try_into().map_err(|_| INVALIDE)?,
            inviteur: Adresse(entete[33..].try_into().map_err(|_| INVALIDE)?),
            relais: verifier_relais(std::str::from_utf8(relais).map_err(|_| INVALIDE)?)?,
        })
    }
}

/// Le chiffrement ne dépend pas du relais, mais `ws://` laisserait voir le salon visé : réservé au réseau local.
pub fn verifier_relais(adresse: &str) -> Result<String, &'static str> {
    let url = Url::parse(adresse.trim()).map_err(|_| "Adresse du relais illisible. Exemple : wss://relais.exemple.fr")?;
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(nom)) => nom == "localhost",
        None => return Err("Il manque le nom du serveur dans l'adresse du relais."),
    };
    match url.scheme() {
        "wss" => {}
        "ws" if local => {}
        "ws" => return Err("Hors du réseau local, l'adresse du relais doit commencer par wss://"),
        _ => return Err("L'adresse du relais doit commencer par wss://"),
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

/// Nom public du salon. Le relais s'en sert pour regrouper les membres, sans pouvoir remonter au secret.
pub fn identifiant(secret: &[u8; 32]) -> String {
    deriver(secret, b"aparte/identifiant-du-salon").iter().map(|o| format!("{o:02x}")).collect()
}

/// Secret mélangé à chaque poignée de main : sans lui, impossible d'entrer dans la conversation.
pub fn cle_partagee(secret: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(deriver(secret, b"aparte/poignee-de-main"))
}

fn deriver(secret: &[u8; 32], usage: &[u8]) -> [u8; 32] {
    let mut sortie = [0u8; 32];
    Hkdf::<Sha256>::new(None, secret).expand(usage, &mut sortie).expect("32 octets, longueur toujours acceptée");
    sortie
}
