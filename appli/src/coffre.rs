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
use crate::pseudo::{PSEUDO_MAX, est_reserve, meme_nom};

pub const CODE_MIN: usize = 8;
/// Sans plafond, un membre qui revient sans cesse avec une clé neuve ferait grossir le coffre jusqu'à le rendre illisible.
pub const CONNUS_MAX: usize = 200;
/// Une connexion au relais par groupe, et il en accepte 30 par adresse IP.
pub const GROUPES_MAX: usize = 10;
pub const PREMIER_GROUPE: &str = "My group";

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
    /// Jamais vide : un coffre d'avant la 1.2 n'avait qu'un salon, repris à l'ouverture.
    #[serde(default)]
    pub groupes: Vec<Groupe>,
    #[zeroize(skip)]
    #[serde(default)]
    pub connus: Vec<Connu>,
    #[serde(default)]
    pub animations_reduites: bool,
    #[serde(default = "vrai")]
    pub brouiller_en_arriere_plan: bool,
    #[serde(default)]
    pub captures_permises: bool,
    #[serde(default = "vrai")]
    pub son: bool,
    /// La clé d'un des `SONS`. Vide : le premier.
    #[serde(default)]
    pub sonnerie: String,
    #[serde(default = "vrai")]
    pub notification: bool,
    /// Dire aux autres qu'on est en train d'écrire.
    #[serde(default = "vrai")]
    pub frappe: bool,
}

fn vrai() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct Groupe {
    #[zeroize(skip)]
    pub nom: String,
    pub secret: [u8; 32],
    #[zeroize(skip)]
    pub relais: String,
    /// Adresse de la personne qui a donné l'invitation : à sa première arrivée, elle est vérifiée d'office.
    #[zeroize(skip)]
    #[serde(default)]
    pub inviteur: Option<Adresse>,
}

/// Le salon unique des coffres d'avant la 1.2.
#[derive(Deserialize)]
struct Salon {
    secret_salon: [u8; 32],
    relais: String,
    #[serde(default)]
    inviteur: Option<Adresse>,
}

impl From<Salon> for Groupe {
    fn from(salon: Salon) -> Self {
        Self { nom: PREMIER_GROUPE.into(), secret: salon.secret_salon, relais: salon.relais, inviteur: salon.inviteur }
    }
}

impl Contenu {
    pub fn nouveau(pseudo: String, (cle_privee, cle_publique): ([u8; 32], [u8; 32]), groupe: Groupe) -> Self {
        Self {
            pseudo,
            cle_privee,
            cle_publique,
            groupes: vec![groupe],
            connus: Vec::new(),
            animations_reduites: false,
            brouiller_en_arriere_plan: true,
            captures_permises: false,
            son: true,
            sonnerie: String::new(),
            notification: true,
            frappe: true,
        }
    }

    /// Deux groupes du même nom se confondraient dans la liste.
    pub fn nom_libre(&self, voulu: &str) -> String {
        let pris = |nom: &str| self.groupes.iter().any(|g| meme_nom(&g.nom, nom));
        if !pris(voulu) {
            return voulu.to_owned();
        }
        let court: String = voulu.chars().take(PSEUDO_MAX - 3).collect();
        (2..).map(|n| format!("{} {n}", court.trim_end())).find(|nom| !pris(nom)).expect("les nombres ne manquent pas")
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
            Self::CodeRefuse => write!(f, "Wrong passcode."),
            Self::Abime => write!(f, "The file coffre.aparte is damaged or incomplete."),
            Self::LectureSeule => write!(
                f,
                "Can't write to the drive. If it's formatted as NTFS, a Mac can only read it: reformat it as exFAT."
            ),
            Self::DejaPresent => write!(f, "This drive is already set up."),
            Self::Disque(detail) => write!(f, "The drive isn't responding: {detail}"),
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
        let mut contenu: Contenu = serde_json::from_slice(&clair).map_err(|_| ErreurCoffre::Abime)?;
        if contenu.groupes.is_empty() {
            contenu.groupes.push(serde_json::from_slice::<Salon>(&clair).map_err(|_| ErreurCoffre::Abime)?.into());
        }
        Ok(Self { chemin: chemin.to_owned(), entete, cle, contenu })
    }

    /// Écrit à côté puis remplace : une clé arrachée en pleine écriture garde l'ancien coffre intact.
    pub fn enregistrer(&self) -> Result<(), ErreurCoffre> {
        self.ecrire(&Zeroizing::new(serde_json::to_vec(&self.contenu).map_err(|e| ErreurCoffre::Disque(e.to_string()))?))
    }

    fn ecrire(&self, clair: &[u8]) -> Result<(), ErreurCoffre> {
        let nonce: [u8; TAILLE_NONCE] = hasard()?;
        let secret = chiffre(&self.cle)
            .encrypt(&XNonce::from(nonce), Payload { msg: clair, aad: &self.entete })
            .map_err(|_| ErreurCoffre::Disque("encryption failed".into()))?;

        if (TAILLE_ENTETE + TAILLE_NONCE + secret.len()) as u64 > TAILLE_MAX_FICHIER {
            return Err(ErreurCoffre::Disque("the file would be too big to read back".into()));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Une clé préparée avec la 1.1 : un seul salon, et aucun des réglages arrivés depuis.
    #[test]
    fn ancien_coffre_repris_avec_son_salon() {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("coffre.aparte");
        let groupe = Groupe { nom: "Canal".into(), secret: [8; 32], relais: "wss://relais.exemple.fr".into(), inviteur: None };
        let coffre = Coffre::creer(&chemin, "canal lumiere portail", Contenu::nouveau("Élodie".into(), ([1; 32], [2; 32]), groupe)).unwrap();

        let mut json = serde_json::to_value(&coffre.contenu).unwrap();
        let ancien = json.as_object_mut().unwrap();
        for recent in ["groupes", "son", "notification", "frappe", "captures_permises"] {
            assert!(ancien.remove(recent).is_some(), "{recent}");
        }
        ancien.insert("connus".into(), serde_json::json!([{ "cle": vec![3u8; 32], "pseudo": "Zina" }]));
        ancien.insert("secret_salon".into(), serde_json::json!(vec![8u8; 32]));
        ancien.insert("relais".into(), "wss://relais.exemple.fr".into());
        coffre.ecrire(&serde_json::to_vec(&json).unwrap()).unwrap();

        let repris = Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap();
        let contenu = &repris.contenu;
        assert_eq!(contenu.groupes.len(), 1);
        assert_eq!((contenu.groupes[0].secret, contenu.groupes[0].relais.as_str(), contenu.groupes[0].nom.as_str()), ([8; 32], "wss://relais.exemple.fr", PREMIER_GROUPE));
        assert!(contenu.groupes[0].inviteur.is_none() && !contenu.verifie(&[3; 32]));
        assert!(contenu.son && contenu.notification && contenu.frappe && !contenu.captures_permises);
        repris.enregistrer().unwrap();
        assert_eq!(Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap().contenu.groupes[0].secret, [8; 32], "le salon est perdu après une écriture");
    }
}
