//! Le coffre : tout ce que la clé USB retient, chiffré avec le code d'accès.
//! Argon2id transforme le code en clé, XChaCha20-Poly1305 chiffre et authentifie.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::adresse::Adresse;
use crate::pseudo::{est_reserve, meme_nom};

pub const CODE_MIN: usize = 8;
/// Sans plafond, un membre qui revient sans cesse avec une clé neuve ferait grossir le coffre jusqu'à le rendre illisible.
pub const CONNUS_MAX: usize = 200;

const MAGIE: &[u8; 8] = b"APARTE1\0";
const TAILLE_SEL: usize = 16;
const TAILLE_NONCE: usize = 24;
const TAILLE_ENTETE: usize = 8 + 12 + TAILLE_SEL;
const TAILLE_MAX_FICHIER: u64 = 4 * 1024 * 1024;

const MEMOIRE_KIO: u32 = 192 * 1024;
const PASSES: u32 = 3;
const VOIES: u32 = 1;
/// Bornes acceptées à la lecture : un coffre trafiqué ne doit pas pouvoir saturer la machine.
const MEMOIRE_KIO_MAX: u32 = 1024 * 1024;
const PASSES_MAX: u32 = 10;

#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct Contenu {
    pub pseudo: String,
    pub cle_privee: [u8; 32],
    #[zeroize(skip)]
    pub cle_publique: [u8; 32],
    pub secret_salon: [u8; 32],
    #[zeroize(skip)]
    pub relais: String,
    #[zeroize(skip)]
    #[serde(default)]
    pub connus: Vec<Connu>,
    /// Adresse de la personne qui a donné l'invitation : à sa première arrivée, elle est vérifiée d'office.
    #[zeroize(skip)]
    #[serde(default)]
    pub inviteur: Option<Adresse>,
    #[serde(default)]
    pub animations_reduites: bool,
    #[serde(default = "vrai")]
    pub brouiller_en_arriere_plan: bool,
    #[serde(default)]
    pub captures_permises: bool,
}

fn vrai() -> bool {
    true
}

impl Contenu {
    pub fn nouveau(pseudo: String, (cle_privee, cle_publique): ([u8; 32], [u8; 32]), secret_salon: [u8; 32], relais: String, inviteur: Option<Adresse>) -> Self {
        Self {
            pseudo,
            cle_privee,
            cle_publique,
            secret_salon,
            relais,
            connus: Vec::new(),
            inviteur,
            animations_reduites: false,
            brouiller_en_arriere_plan: true,
            captures_permises: false,
        }
    }

    pub fn verifie(&self, cle: &[u8; 32]) -> bool {
        self.connus.iter().any(|c| c.cle == *cle && c.verifie)
    }

    /// Ce pseudo appartient-il déjà à quelqu'un d'autre ? Une clé vérifiée garde le nom sous lequel elle l'a été, pas davantage.
    pub fn usurpe(&self, cle: &[u8; 32], pseudo: &str) -> bool {
        // Une copie de ta clé peut porter ton pseudo, pas celui d'un autre.
        if *cle == self.cle_publique && meme_nom(&self.pseudo, pseudo) {
            return false;
        }
        let sien = self.connus.iter().find(|c| c.cle == *cle && meme_nom(&c.pseudo, pseudo));
        let verifie = sien.is_some_and(|c| c.verifie);
        if verifie {
            return false;
        }
        est_reserve(pseudo)
            || meme_nom(&self.pseudo, pseudo)
            || self.connus.iter().any(|c| c.cle != *cle && (sien.is_none() || c.verifie) && meme_nom(&c.pseudo, pseudo))
    }

    /// Retient un correspondant. `verifie` à `None` garde la confiance déjà accordée. Renvoie vrai s'il faut enregistrer.
    pub fn retenir(&mut self, cle: [u8; 32], pseudo: &str, verifie: Option<bool>) -> bool {
        let Some(connu) = self.connus.iter_mut().find(|c| c.cle == cle) else {
            // Le dernier venu cède sa place : une foule d'inconnus ne chasse ni les anciens, ni les clés vérifiées.
            if self.connus.len() >= CONNUS_MAX {
                match self.connus.iter().rposition(|c| !c.verifie) {
                    Some(dernier) => drop(self.connus.remove(dernier)),
                    None if verifie != Some(true) => return false,
                    None => {}
                }
            }
            self.connus.push(Connu { cle, pseudo: pseudo.to_owned(), verifie: verifie.unwrap_or(false) });
            return true;
        };
        let nouveau = Connu { cle, pseudo: pseudo.to_owned(), verifie: verifie.unwrap_or(connu.verifie) };
        let change = *connu != nouveau;
        *connu = nouveau;
        change
    }

    /// Retire la vérification. Si un autre porte ce nom, la clé redevient inconnue : un imposteur vérifié par erreur
    /// garderait sinon le nom sans plus jamais déclencher d'alerte.
    pub fn douter(&mut self, cle: &[u8; 32]) {
        let Some(place) = self.connus.iter().position(|c| c.cle == *cle) else { return };
        let partage = self.connus.iter().any(|c| c.cle != *cle && meme_nom(&c.pseudo, &self.connus[place].pseudo));
        if partage {
            self.connus.remove(place);
        } else {
            self.connus[place].verifie = false;
        }
    }

    /// Plus de place pour retenir cette clé sans en oublier une autre.
    pub fn carnet_plein(&self, cle: &[u8; 32]) -> bool {
        self.connus.len() >= CONNUS_MAX && !self.connus.iter().any(|c| c.cle == *cle)
    }
}

/// Un correspondant déjà rencontré : sert à repérer quelqu'un qui reprendrait son pseudo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Connu {
    pub cle: [u8; 32],
    pub pseudo: String,
    /// Son adresse a été comparée avec celle qu'il a donnée par un autre moyen.
    #[serde(default)]
    pub verifie: bool,
}

#[derive(Debug, PartialEq)]
pub enum ErreurCoffre {
    CodeRefuse,
    Abime,
    LectureSeule,
    DejaPresent,
    Disque(String),
}

impl std::fmt::Display for ErreurCoffre {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CodeRefuse => write!(f, "Code refusé."),
            Self::Abime => write!(f, "Le fichier coffre.aparte est abîmé ou incomplet."),
            Self::LectureSeule => write!(
                f,
                "Impossible d'écrire sur la clé. Si elle est en NTFS, un Mac ne peut que la lire : reformate-la en exFAT."
            ),
            Self::DejaPresent => write!(f, "Il y a déjà un coffre sur cette clé."),
            Self::Disque(detail) => write!(f, "La clé ne répond pas : {detail}"),
        }
    }
}

impl From<std::io::Error> for ErreurCoffre {
    fn from(erreur: std::io::Error) -> Self {
        match erreur.kind() {
            ErrorKind::ReadOnlyFilesystem | ErrorKind::PermissionDenied => Self::LectureSeule,
            _ => Self::Disque(erreur.to_string()),
        }
    }
}

pub struct Coffre {
    chemin: PathBuf,
    entete: [u8; TAILLE_ENTETE],
    cle: Zeroizing<[u8; 32]>,
    pub contenu: Contenu,
}

impl Coffre {
    /// Une clé arrachée pendant le remplacement peut ne laisser que la copie, déjà complète : elle reprend sa place.
    pub fn recuperer(chemin: &Path) {
        if !chemin.exists() && Self::copie_complete(chemin) {
            // En cas d'échec, `creer` refuse d'écraser la copie : rien n'est perdu.
            let _ = fs::rename(chemin.with_extension("nouveau"), chemin);
        }
    }

    fn copie_complete(chemin: &Path) -> bool {
        fs::read(chemin.with_extension("nouveau")).is_ok_and(|octets| octets.len() > TAILLE_ENTETE + TAILLE_NONCE + 16 && octets.starts_with(MAGIE))
    }

    pub fn creer(chemin: &Path, code: &str, contenu: Contenu) -> Result<Self, ErreurCoffre> {
        if chemin.exists() || Self::copie_complete(chemin) {
            return Err(ErreurCoffre::DejaPresent);
        }
        let (entete, cle) = nouvelle_cle(code)?;
        let coffre = Self { chemin: chemin.to_owned(), entete, cle, contenu };
        coffre.enregistrer()?;
        Ok(coffre)
    }

    pub fn ouvrir(chemin: &Path, code: &str) -> Result<Self, ErreurCoffre> {
        if fs::metadata(chemin)?.len() > TAILLE_MAX_FICHIER {
            return Err(ErreurCoffre::Abime);
        }
        let octets = fs::read(chemin)?;
        if octets.len() < TAILLE_ENTETE + TAILLE_NONCE + 16 || &octets[..8] != MAGIE {
            return Err(ErreurCoffre::Abime);
        }
        let entete: [u8; TAILLE_ENTETE] = octets[..TAILLE_ENTETE].try_into().expect("taille vérifiée");
        let cle = deriver(code, &entete)?;
        let nonce: [u8; TAILLE_NONCE] = octets[TAILLE_ENTETE..TAILLE_ENTETE + TAILLE_NONCE]
            .try_into()
            .expect("taille vérifiée");
        let clair = Zeroizing::new(
            chiffre(&cle)
                .decrypt(
                    &XNonce::from(nonce),
                    Payload { msg: &octets[TAILLE_ENTETE + TAILLE_NONCE..], aad: &entete },
                )
                .map_err(|_| ErreurCoffre::CodeRefuse)?,
        );
        let contenu = serde_json::from_slice(&clair).map_err(|_| ErreurCoffre::Abime)?;
        Ok(Self { chemin: chemin.to_owned(), entete, cle, contenu })
    }

    /// Écrit à côté puis remplace : une clé arrachée en pleine écriture garde l'ancien coffre intact.
    pub fn enregistrer(&self) -> Result<(), ErreurCoffre> {
        let clair = Zeroizing::new(serde_json::to_vec(&self.contenu).map_err(|e| ErreurCoffre::Disque(e.to_string()))?);
        let nonce: [u8; TAILLE_NONCE] = hasard()?;
        let secret = chiffre(&self.cle)
            .encrypt(&XNonce::from(nonce), Payload { msg: &clair, aad: &self.entete })
            .map_err(|_| ErreurCoffre::Disque("chiffrement impossible".into()))?;

        if (TAILLE_ENTETE + TAILLE_NONCE + secret.len()) as u64 > TAILLE_MAX_FICHIER {
            return Err(ErreurCoffre::Disque("le coffre serait trop gros pour être relu".into()));
        }

        let provisoire = self.chemin.with_extension("nouveau");
        let mut fichier = File::create(&provisoire)?;
        fichier.write_all(&self.entete)?;
        fichier.write_all(&nonce)?;
        fichier.write_all(&secret)?;
        fichier.sync_all()?;
        drop(fichier);
        fs::rename(&provisoire, &self.chemin)?;
        Ok(())
    }

    pub fn changer_code(&mut self, code: &str) -> Result<(), ErreurCoffre> {
        let (entete, cle) = nouvelle_cle(code)?;
        let ancien = (self.entete, std::mem::replace(&mut self.cle, cle));
        self.entete = entete;
        self.enregistrer().inspect_err(|_| (self.entete, self.cle) = ancien)
    }

    /// Le dossier où vit le coffre, donc la clé.
    pub fn dossier(&self) -> &Path {
        self.chemin.parent().unwrap_or(&self.chemin)
    }

    pub fn code_correct(&self, code: &str) -> bool {
        deriver(code, &self.entete).is_ok_and(|cle| *cle == *self.cle)
    }
}

/// Le fichier du coffre peut être copié et attaqué tranquillement ailleurs : un code devinable ne protégerait rien.
pub fn code_trop_facile(code: &str) -> bool {
    zxcvbn::zxcvbn(code, &["aparte"]).score() < zxcvbn::Score::Three
}

pub fn hasard<const N: usize>() -> Result<[u8; N], ErreurCoffre> {
    let mut octets = [0u8; N];
    getrandom::fill(&mut octets).map_err(|e| ErreurCoffre::Disque(e.to_string()))?;
    Ok(octets)
}

fn chiffre(cle: &[u8; 32]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(&Key::from(*cle))
}

fn nouvelle_cle(code: &str) -> Result<([u8; TAILLE_ENTETE], Zeroizing<[u8; 32]>), ErreurCoffre> {
    let mut entete = [0u8; TAILLE_ENTETE];
    entete[..8].copy_from_slice(MAGIE);
    entete[8..12].copy_from_slice(&MEMOIRE_KIO.to_le_bytes());
    entete[12..16].copy_from_slice(&PASSES.to_le_bytes());
    entete[16..20].copy_from_slice(&VOIES.to_le_bytes());
    entete[20..].copy_from_slice(&hasard::<TAILLE_SEL>()?);
    let cle = deriver(code, &entete)?;
    Ok((entete, cle))
}

fn deriver(code: &str, entete: &[u8; TAILLE_ENTETE]) -> Result<Zeroizing<[u8; 32]>, ErreurCoffre> {
    let lire = |debut: usize| u32::from_le_bytes(entete[debut..debut + 4].try_into().expect("4 octets"));
    let (memoire, passes, voies) = (lire(8), lire(12), lire(16));
    if memoire > MEMOIRE_KIO_MAX || passes > PASSES_MAX || voies != VOIES {
        return Err(ErreurCoffre::Abime);
    }
    let reglages = Params::new(memoire, passes, voies, Some(32)).map_err(|_| ErreurCoffre::Abime)?;
    let mut cle = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, reglages)
        .hash_password_into(code.as_bytes(), &entete[20..], cle.as_mut())
        .map_err(|_| ErreurCoffre::Abime)?;
    Ok(cle)
}
