//! Le groupe ou la discussion à deux : un secret de 256 bits que seuls les membres possèdent, et l'invitation qui le transporte.
//! Le relais et le protocole l'appellent « salon ».

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use url::{Host, Url};
use zeroize::{Zeroize, Zeroizing};

use crate::adresse::{Adresse, TAILLE_ADRESSE};
use crate::pseudo::nettoyer_nom;

const PREFIXE: &str = "aparte-";
/// La version 2 n'a pas de nom de groupe.
const VERSION_SANS_NOM: u8 = 2;
const VERSION: u8 = 3;
/// Une discussion à deux : une appli qui la prendrait pour un groupe y laisserait entrer n'importe qui.
const VERSION_A_DEUX: u8 = 4;
const TAILLE_CONTROLE: usize = 4;
const DEBUT_SUITE: usize = 1 + 32 + TAILLE_ADRESSE;
const TAILLE_MAX_INVITATION: usize = 1024;

pub struct Invitation {
    pub secret: [u8; 32],
    /// Adresse de celui qui invite : l'invité sait d'office que c'est bien lui.
    pub inviteur: Adresse,
    pub relais: String,
    /// Le nom du groupe chez celui qui invite. Chacun peut le changer chez soi.
    pub nom: Option<String>,
    /// La première personne à s'en servir prend la seule place.
    pub a_deux: bool,
}

impl Drop for Invitation {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

impl Invitation {
    pub fn ecrire(&self) -> Zeroizing<String> {
        let version = match &self.nom {
            _ if self.a_deux => VERSION_A_DEUX,
            Some(_) => VERSION,
            None => VERSION_SANS_NOM,
        };
        // La place d'un coup : un tampon qui grandit laisserait des bouts du secret derrière lui.
        let place = DEBUT_SUITE + 1 + self.nom.as_ref().map_or(0, String::len) + self.relais.len() + TAILLE_CONTROLE;
        let mut octets = Zeroizing::new(Vec::with_capacity(place));
        octets.push(version);
        octets.extend_from_slice(&self.secret);
        octets.extend_from_slice(&self.inviteur.0);
        if let Some(nom) = self.nom.as_ref().filter(|_| version == VERSION) {
            octets.push(u8::try_from(nom.len()).expect("24 caractères au plus"));
            octets.extend_from_slice(nom.as_bytes());
        }
        octets.extend_from_slice(self.relais.as_bytes());
        let controle = Sha256::digest(&*octets);
        octets.extend_from_slice(&controle[..TAILLE_CONTROLE]);
        let corps = Zeroizing::new(URL_SAFE_NO_PAD.encode(&*octets));
        let mut texte = Zeroizing::new(String::with_capacity(PREFIXE.len() + corps.len()));
        texte.push_str(PREFIXE);
        texte.push_str(&corps);
        texte
    }

    pub fn lire(texte: &str) -> Result<Self, &'static str> {
        const INVALIDE: &str = "This invite is incomplete or wasn't copied properly.";
        // Une invitation collée depuis une messagerie arrive souvent coupée en plusieurs lignes.
        let mut colle = Zeroizing::new(String::with_capacity(texte.len()));
        colle.extend(texte.split_whitespace());
        let corps = colle.strip_prefix(PREFIXE).ok_or("An invite starts with “aparte-”.")?;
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
        if ![VERSION, VERSION_SANS_NOM, VERSION_A_DEUX].contains(&donnees[0]) {
            return Err("This invite comes from another version of aparte.");
        }
        let (entete, suite) = donnees.split_at_checked(DEBUT_SUITE).ok_or(INVALIDE)?;
        let (nom, relais) = if donnees[0] == VERSION {
            let (taille, suite) = suite.split_first().ok_or(INVALIDE)?;
            suite.split_at_checked(usize::from(*taille)).ok_or(INVALIDE)?
        } else {
            (&[][..], suite)
        };
        Ok(Self {
            secret: entete[1..33].try_into().map_err(|_| INVALIDE)?,
            inviteur: Adresse(entete[33..].try_into().map_err(|_| INVALIDE)?),
            relais: verifier_relais(std::str::from_utf8(relais).map_err(|_| INVALIDE)?)?,
            nom: nettoyer_nom(std::str::from_utf8(nom).map_err(|_| INVALIDE)?),
            a_deux: donnees[0] == VERSION_A_DEUX,
        })
    }
}

/// De quoi reconnaître une invitation à l'écran : le début et la fin, sans le secret, qui suit le préfixe.
pub fn abreger(invitation: &str) -> String {
    const FIN: usize = 20;
    let fin = invitation.get(invitation.len().saturating_sub(FIN)..).unwrap_or_default();
    format!("{PREFIXE}…{fin}")
}

pub const RELAIS_PAR_DEFAUT: &str = "wss://aparte.codealuxz.fr";
pub const RELAIS_MAX: usize = 200;

/// Le chiffrement ne dépend pas du relais, mais `ws://` laisserait voir le salon visé : réservé au réseau local.
pub fn verifier_relais(adresse: &str) -> Result<String, &'static str> {
    let url = Url::parse(adresse.trim()).map_err(|_| "The relay address isn't valid. Example: wss://relay.example.com")?;
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(nom)) => nom == "localhost",
        None => return Err("The relay address is missing a server name."),
    };
    // « wss://aparte.codealuxz.fr@pirate.fr » mène chez pirate.fr. Et sans chiffrement, un chemin ferait envoyer la requête de son
    // choix à un appareil du réseau local.
    let detourne = !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some();
    if detourne || url.scheme() == "ws" && url.path() != "/" {
        return Err("The relay address is only a server name, and a port if needed. Example: wss://relay.example.com");
    }
    match url.scheme() {
        "wss" => {}
        "ws" if local => {}
        "ws" => return Err("Outside your local network, the relay address has to start with wss://"),
        _ => return Err("The relay address has to start with wss://"),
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
