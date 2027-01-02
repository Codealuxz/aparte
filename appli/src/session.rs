//! Chiffrement de bout en bout entre deux membres, avec le protocole Noise (bibliothèque `snow`).
//! XXpsk0 : les deux prouvent qu'ils ont le secret du salon, puis leur identité, et les clés
//! de session sont jetables. Un coffre volé demain ne déchiffre pas les échanges d'hier.
//!
//! Un ordinateur quantique casserait X25519, même sur un enregistrement vieux de dix ans. Chaque poignée de main fait donc aussi
//! un échange ML-KEM-1024 (FIPS 203) avec des clés jetables, et son secret est mélangé aux clés de session (`psk3`). Il faut
//! casser les deux pour lire quoi que ce soit.

use std::time::Duration;

use aws_lc_rs::kem::{Ciphertext, DecapsulationKey, EncapsulationKey, ML_KEM_1024};
use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState, TransportState};

use crate::coffre::ErreurCoffre;
use crate::temps;

const PROTOCOLE: &str = "Noise_XXpsk0+psk3_25519_ChaChaPoly_BLAKE2s";
/// Celui des versions 1.0 à 1.3, sans protection contre un ordinateur quantique. Jamais utilisé pour parler : accepter de
/// redescendre permettrait au relais de l'imposer à tout le monde.
const ANCIEN_PROTOCOLE: &str = "Noise_XXpsk0_25519_ChaChaPoly_BLAKE2s";
const TAILLE_ANCIEN_APPEL: usize = 48;
/// La place du secret ML-KEM dans la poignée de main : à la fin du troisième message.
const PLACE_QUANTIQUE: usize = 3;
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

impl From<aws_lc_rs::error::Unspecified> for SessionRompue {
    fn from(_: aws_lc_rs::error::Unspecified) -> Self {
        Self
    }
}

enum Etape {
    /// La clé ML-KEM jetable n'existe que chez celui qui appelle, et disparaît dès la réponse.
    Poignee(Box<HandshakeState>, Option<DecapsulationKey>),
    Ouverte(Box<TransportState>, Horloge),
    Rompue,
}

/// Chaque message porte l'âge de la session chez celui qui écrit, jamais l'heure de son ordinateur. Comparé au nôtre, il trahit un
/// relais qui garderait un message sous le coude pour le livrer plus tard.
struct Horloge {
    depuis: i64,
    /// Le plus petit écart vu : les deux côtés n'ouvrent pas la session au même instant. Il part de zéro, sinon un relais qui retient
    /// tout dès le premier message passerait pour un simple décalage.
    ecart: i64,
    retard: Duration,
}

impl Horloge {
    fn new() -> Self {
        Self { depuis: temps::maintenant(), ecart: 0, retard: Duration::ZERO }
    }

    fn age(&self) -> u32 {
        ((temps::maintenant() - self.depuis) / 1000).clamp(0, u32::MAX.into()) as u32
    }

    fn noter(&mut self, age: u32) {
        let ecart = i64::from(self.age()) - i64::from(age);
        self.ecart = self.ecart.min(ecart);
        self.retard = Duration::from_secs((ecart - self.ecart).unsigned_abs());
    }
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
        let mut poignee = constructeur(PROTOCOLE, cle_privee, cle_partagee)?.build_initiator()?;
        let jetable = DecapsulationKey::generate(&ML_KEM_1024)?;
        let premier = ecrire_poignee(&mut poignee, jetable.encapsulation_key()?.key_bytes()?.as_ref())?;
        Ok((Self { etape: Etape::Poignee(Box::new(poignee), Some(jetable)) }, premier))
    }

    pub fn attendre(cle_privee: &[u8; 32], cle_partagee: &[u8; 32]) -> Result<Self, SessionRompue> {
        let poignee = constructeur(PROTOCOLE, cle_privee, cle_partagee)?.build_responder()?;
        Ok(Self { etape: Etape::Poignee(Box::new(poignee), None) })
    }

    pub fn recevoir(&mut self, trame: &[u8]) -> Result<Recu, SessionRompue> {
        let mut tampon = zeroize::Zeroizing::new(vec![0u8; TAILLE_MAX_NOISE]);
        match &mut self.etape {
            Etape::Rompue => Err(SessionRompue),
            Etape::Ouverte(transport, horloge) => {
                let taille = transport.read_message(trame, &mut tampon)?;
                // La clé de chaque message est détruite aussitôt : un ordinateur saisi allumé ne rend pas ce qui a été brûlé.
                transport.rekey_incoming();
                let Some((age, paquet)) = tampon[..taille].split_first_chunk() else { return Err(SessionRompue) };
                horloge.noter(u32::from_le_bytes(*age));
                Ok(debourrer(paquet).map_or(Recu::Inconnu, Recu::Paquet))
            }
            Etape::Poignee(poignee, jetable) => {
                let taille = poignee.read_message(trame, &mut tampon)?;
                let reponse = if poignee.is_handshake_finished() {
                    None
                } else {
                    let (partage, charge) = match jetable.take() {
                        Some(jetable) => (jetable.decapsulate(Ciphertext::from(&tampon[..taille]))?, None),
                        None => {
                            let recue = EncapsulationKey::new(&ML_KEM_1024, &tampon[..taille]).map_err(|_| SessionRompue)?;
                            let (charge, partage) = recue.encapsulate()?;
                            (partage, Some(charge))
                        }
                    };
                    poignee.set_psk(PLACE_QUANTIQUE, partage.as_ref())?;
                    Some(ecrire_poignee(poignee, charge.as_ref().map_or(&[], |c| c.as_ref()))?)
                };
                let ouverte = poignee.is_handshake_finished();
                if ouverte && let Etape::Poignee(finie, _) = std::mem::replace(&mut self.etape, Etape::Rompue) {
                    self.etape = Etape::Ouverte(Box::new(finie.into_transport_mode()?), Horloge::new());
                }
                Ok(Recu::Poignee { reponse, ouverte })
            }
        }
    }

    pub fn envoyer(&mut self, paquet: &Paquet) -> Result<Vec<u8>, SessionRompue> {
        let Etape::Ouverte(transport, horloge) = &mut self.etape else { return Err(SessionRompue) };
        let clair = bourrer(horloge.age(), paquet)?;
        let mut trame = vec![0u8; clair.len() + 16];
        let taille = transport.write_message(&clair, &mut trame)?;
        transport.rekey_outgoing();
        trame.truncate(taille);
        Ok(trame)
    }

    pub fn cle_distante(&self) -> Option<[u8; 32]> {
        match &self.etape {
            Etape::Ouverte(transport, _) => transport.get_remote_static()?.try_into().ok(),
            _ => None,
        }
    }

    /// Ce que le dernier message a attendu de plus que les autres en chemin.
    pub fn retard(&self) -> Duration {
        match &self.etape {
            Etape::Ouverte(_, horloge) => horloge.retard,
            _ => Duration::ZERO,
        }
    }
}

/// Cet appel vient-il d'un membre resté à une version sans protection quantique ? Lui seul, avec le secret du salon, a pu l'écrire.
pub fn appel_trop_ancien(trame: &[u8], cle_privee: &[u8; 32], cle_partagee: &[u8; 32]) -> bool {
    let lire = || constructeur(ANCIEN_PROTOCOLE, cle_privee, cle_partagee)?.build_responder()?.read_message(trame, &mut [0; TAILLE_ANCIEN_APPEL]).map_err(SessionRompue::from);
    trame.len() == TAILLE_ANCIEN_APPEL && lire().is_ok()
}

fn constructeur<'a>(protocole: &str, cle_privee: &'a [u8; 32], cle_partagee: &'a [u8; 32]) -> Result<Builder<'a>, SessionRompue> {
    let protocole = protocole.parse().map_err(|_| SessionRompue)?;
    Ok(Builder::new(protocole).local_private_key(cle_privee)?.psk(0, cle_partagee)?)
}

fn ecrire_poignee(poignee: &mut HandshakeState, charge: &[u8]) -> Result<Vec<u8>, SessionRompue> {
    let mut trame = vec![0u8; 256 + charge.len()];
    let taille = poignee.write_message(charge, &mut trame)?;
    trame.truncate(taille);
    Ok(trame)
}

/// Arrondit la taille : le relais ne peut pas distinguer « oui » d'une phrase entière.
fn bourrer(age: u32, paquet: &Paquet) -> Result<zeroize::Zeroizing<Vec<u8>>, SessionRompue> {
    let json = zeroize::Zeroizing::new(serde_json::to_vec(paquet).map_err(|_| SessionRompue)?);
    let taille = (8 + json.len()).next_multiple_of(PALIER_BOURRAGE);
    if taille + 16 > TAILLE_MAX_NOISE {
        return Err(SessionRompue);
    }
    let mut clair = zeroize::Zeroizing::new(Vec::with_capacity(taille));
    clair.extend_from_slice(&age.to_le_bytes());
    clair.extend_from_slice(&(json.len() as u32).to_le_bytes());
    clair.extend_from_slice(&json);
    clair.resize(taille, 0);
    Ok(clair)
}

fn debourrer(clair: &[u8]) -> Option<Paquet> {
    let (taille, reste) = clair.split_first_chunk::<4>()?;
    serde_json::from_slice(reste.get(..u32::from_le_bytes(*taille) as usize)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARTAGEE: [u8; 32] = [9; 32];
    /// Longueurs fixées par FIPS 203 pour ML-KEM-1024.
    const CLE_QUANTIQUE: usize = 1568;
    const REPONSE_QUANTIQUE: usize = 1568;

    fn message(id: u64) -> Paquet {
        Paquet::Message { id, texte: format!("message {id}"), reponse: None }
    }

    fn recu(session: &mut Session, trame: &[u8]) -> Option<Paquet> {
        match session.recevoir(trame) {
            Ok(Recu::Paquet(paquet)) => Some(paquet),
            _ => None,
        }
    }

    fn reponse(session: &mut Session, trame: &[u8]) -> Vec<u8> {
        let Ok(Recu::Poignee { reponse: Some(reponse), .. }) = session.recevoir(trame) else { panic!("la poignée de main s'arrête") };
        reponse
    }

    fn paire() -> (Session, Session) {
        let ((alice, _), (bob, _)) = (nouvelle_identite().unwrap(), nouvelle_identite().unwrap());
        let (mut a, appel) = Session::appeler(&alice, &PARTAGEE).unwrap();
        let mut b = Session::attendre(&bob, &PARTAGEE).unwrap();
        // Noise : clé jetable (32), puis la charge et son sceau (16).
        assert_eq!(appel.len(), 32 + CLE_QUANTIQUE + 16);
        let retour = reponse(&mut b, &appel);
        assert_eq!(retour.len(), 32 + 48 + REPONSE_QUANTIQUE + 16);
        let fin = reponse(&mut a, &retour);
        assert!(matches!(b.recevoir(&fin), Ok(Recu::Poignee { reponse: None, ouverte: true })));
        (a, b)
    }

    #[test]
    fn la_cle_change_a_chaque_message_dans_les_deux_sens() {
        let (mut a, mut b) = paire();
        for id in 0..300 {
            let (aller, retour) = (a.envoyer(&message(id)).unwrap(), b.envoyer(&message(id + 1000)).unwrap());
            assert_eq!(recu(&mut b, &aller), Some(message(id)));
            assert_eq!(recu(&mut a, &retour), Some(message(id + 1000)));
            assert_eq!(recu(&mut b, &aller), None, "un message rejoué est accepté");
        }
    }

    #[test]
    fn un_message_retenu_en_chemin_se_voit() {
        let (mut a, mut b) = paire();
        let vieillir = |session: &mut Session, secondes| {
            let Etape::Ouverte(_, horloge) = &mut session.etape else { panic!("session fermée") };
            horloge.depuis -= i64::from(secondes) * 1000;
        };
        // Une session ouverte plus tôt chez celui qui écrit n'est pas un retard.
        vieillir(&mut a, 30);
        recu(&mut b, &a.envoyer(&message(1)).unwrap()).unwrap();
        assert!(b.retard().as_secs() <= 1);
        let retenu = a.envoyer(&message(2)).unwrap();
        vieillir(&mut a, 600);
        vieillir(&mut b, 600);
        recu(&mut b, &retenu).unwrap();
        assert!((599..=601).contains(&b.retard().as_secs()), "{:?}", b.retard());
        recu(&mut b, &a.envoyer(&message(3)).unwrap()).unwrap();
        assert!(b.retard().as_secs() <= 1);

        // Un relais qui retient tout depuis le début se voit dès le premier message.
        let (mut a, mut b) = paire();
        let retenu = a.envoyer(&message(1)).unwrap();
        vieillir(&mut a, 1800);
        vieillir(&mut b, 1800);
        recu(&mut b, &retenu).unwrap();
        assert!((1799..=1801).contains(&b.retard().as_secs()), "{:?}", b.retard());
    }

    /// Le cœur de la promesse : avec le secret du salon et tout X25519 cassé, il manque encore celui de ML-KEM. On le vérifie en
    /// refaisant la poignée de main à la main, avec les bonnes clés mais un autre secret quantique.
    #[test]
    fn sans_le_secret_quantique_la_session_ne_s_ouvre_pas() {
        let ((alice, _), (bob, _)) = (nouvelle_identite().unwrap(), nouvelle_identite().unwrap());
        for juste in [true, false] {
            let mut a = constructeur(PROTOCOLE, &alice, &PARTAGEE).unwrap().build_initiator().unwrap();
            let mut b = Session::attendre(&bob, &PARTAGEE).unwrap();
            let jetable = DecapsulationKey::generate(&ML_KEM_1024).unwrap();
            let appel = ecrire_poignee(&mut a, jetable.encapsulation_key().unwrap().key_bytes().unwrap().as_ref()).unwrap();
            let retour = reponse(&mut b, &appel);
            let mut charge = vec![0; TAILLE_MAX_NOISE];
            let taille = a.read_message(&retour, &mut charge).unwrap();
            let partage = jetable.decapsulate(Ciphertext::from(&charge[..taille])).unwrap();
            let mut secret: [u8; 32] = partage.as_ref().try_into().unwrap();
            secret[0] ^= u8::from(!juste);
            a.set_psk(PLACE_QUANTIQUE, &secret).unwrap();
            let fin = ecrire_poignee(&mut a, &[]).unwrap();
            assert_eq!(b.recevoir(&fin).is_ok(), juste);
        }
    }

    #[test]
    fn une_cle_quantique_absente_ou_fausse_est_refusee() {
        let ((alice, _), (bob, _)) = (nouvelle_identite().unwrap(), nouvelle_identite().unwrap());
        // Des coefficients au-delà du module de ML-KEM : FIPS 203 demande de les refuser.
        for charge in [vec![], vec![0; 32], vec![1; CLE_QUANTIQUE - 1], vec![0xFF; CLE_QUANTIQUE]] {
            let mut a = constructeur(PROTOCOLE, &alice, &PARTAGEE).unwrap().build_initiator().unwrap();
            let appel = ecrire_poignee(&mut a, &charge).unwrap();
            assert!(Session::attendre(&bob, &PARTAGEE).unwrap().recevoir(&appel).is_err(), "{} octets", charge.len());
        }
    }

    #[test]
    fn une_ancienne_version_est_reconnue_mais_jamais_acceptee() {
        let ((alice, _), (bob, _)) = (nouvelle_identite().unwrap(), nouvelle_identite().unwrap());
        let appel = |cle: &[u8; 32]| ecrire_poignee(&mut constructeur(ANCIEN_PROTOCOLE, &alice, cle).unwrap().build_initiator().unwrap(), &[]).unwrap();
        let ancien = appel(&PARTAGEE);
        assert!(Session::attendre(&bob, &PARTAGEE).unwrap().recevoir(&ancien).is_err());
        assert!(appel_trop_ancien(&ancien, &bob, &PARTAGEE));
        assert!(!appel_trop_ancien(&appel(&[8; 32]), &bob, &PARTAGEE), "un inconnu sans le secret du salon déclenche l'alerte");
        assert!(!appel_trop_ancien(&[7; TAILLE_ANCIEN_APPEL], &bob, &PARTAGEE) && !appel_trop_ancien(&[], &bob, &PARTAGEE));
    }
}
