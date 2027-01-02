//! Le coffre : tout ce que la clé USB retient, chiffré avec le code d'accès.
//! Argon2id transforme le code en clé, XChaCha20-Poly1305 chiffre et authentifie.

use std::cell::Cell;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use argon2::{Algorithm, Argon2, Block, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::adresse::Adresse;
use crate::disque::{self, Compteur, Verrou};
use crate::pseudo::{PSEUDO_MAX, est_reserve, meme_nom};
use crate::salon::{Invitation, RELAIS_PAR_DEFAUT};

pub const CODE_MIN: usize = 8;
/// Sans plafond, un membre qui revient sans cesse avec une clé neuve ferait grossir le coffre jusqu'à le rendre illisible.
pub const CONNUS_MAX: usize = 200;
/// Une connexion au relais par groupe et par personne, et il en accepte 90 par adresse IP : trois clés complètes dans la même maison.
pub const GROUPES_MAX: usize = 10;
pub const PERSONNES_MAX: usize = 20;
/// Le nom du salon unique d'un coffre d'avant la 1.2.
pub const PREMIER_GROUPE: &str = "My group";

/// Avant la 1.4, le coffre n'avait pas de clé à lui pour les fichiers. Une ancienne appli, qui la perdrait en enregistrant, refuse
/// d'ouvrir ce format : mieux vaut un refus que des fichiers perdus.
const MAGIE: &[u8; 8] = b"APARTE2\0";
const ANCIENNE_MAGIE: &[u8; 8] = b"APARTE1\0";
const TAILLE_SEL: usize = 16;
const TAILLE_NONCE: usize = 24;
const TAILLE_ENTETE: usize = 8 + 12 + TAILLE_SEL;
const TAILLE_MAX_FICHIER: u64 = 4 * 1024 * 1024;

const MEMOIRE_KIO: u32 = 192 * 1024;
const PASSES: u32 = 3;
const VOIES: u32 = 1;
/// Les versions d'avant regardent toutes les 600 ms, et se ferment à la deuxième absence.
const ABSENCE: Duration = Duration::from_millis(1800);
/// En dessous, un code se trouve en essayant : il en faut mille milliards d'essais, de 192 Mio chacun.
const BITS_MIN: f32 = 40.0;
/// Bornes acceptées à la lecture : un coffre trafiqué ne doit pas pouvoir saturer la machine.
const MEMOIRE_KIO_MAX: u32 = 1024 * 1024;
const PASSES_MAX: u32 = 10;

#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct Contenu {
    pub pseudo: String,
    pub cle_privee: [u8; 32],
    #[zeroize(skip)]
    pub cle_publique: [u8; 32],
    /// Le secret du coffre-fort, tiré au hasard. Rien tant qu'un coffre d'avant la 1.4 n'a pas pu être réécrit.
    #[serde(default)]
    pub cle_fichiers: Option<[u8; 32]>,
    /// Il reste peut-être des fichiers chiffrés à l'ancienne.
    #[serde(default)]
    pub fichiers_a_convertir: bool,
    /// Les groupes et les discussions à deux, dans l'ordre où ils sont arrivés.
    #[serde(default)]
    pub groupes: Vec<Groupe>,
    /// Le relais des prochaines discussions. Chacune garde ensuite le sien.
    #[zeroize(skip)]
    #[serde(default)]
    pub relais: String,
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
    /// Rien pour un groupe.
    #[zeroize(skip)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duo: Option<Duo>,
}

/// Une discussion à deux. Son nom est celui que l'utilisateur donne à l'autre, vide s'il le laisse se nommer lui-même.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Duo {
    /// La clé de l'autre, retenue à sa première arrivée. Aucune autre ne passe ensuite, même avec l'invitation.
    pub cle: Option<[u8; 32]>,
}

impl Groupe {
    pub fn a_deux(&self) -> bool {
        self.duo.is_some()
    }

    pub fn correspondant(&self) -> Option<[u8; 32]> {
        self.duo.as_ref().and_then(|duo| duo.cle)
    }

    /// L'invitation est donnée, mais personne ne s'en est encore servi.
    pub fn en_attente(&self) -> bool {
        self.a_deux() && self.correspondant().is_none() && self.inviteur.is_none()
    }

    /// La seule adresse admise dans une discussion à deux. Rien tant que la place est libre.
    pub fn attendu(&self) -> Option<Adresse> {
        self.correspondant().map(|cle| Adresse::de_cle(&cle)).or(self.inviteur)
    }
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
        Self { nom: PREMIER_GROUPE.into(), secret: salon.secret_salon, relais: salon.relais, inviteur: salon.inviteur, duo: None }
    }
}

impl Contenu {
    pub fn nouveau(pseudo: String, (cle_privee, cle_publique): ([u8; 32], [u8; 32])) -> Self {
        Self {
            pseudo,
            cle_privee,
            cle_publique,
            cle_fichiers: None,
            fichiers_a_convertir: false,
            groupes: Vec::new(),
            relais: RELAIS_PAR_DEFAUT.into(),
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

    pub fn compter(&self, a_deux: bool) -> usize {
        self.groupes.iter().filter(|g| g.a_deux() == a_deux).count()
    }

    /// Ce que l'écran affiche pour un groupe ou pour l'autre personne.
    pub fn titre(&self, groupe: &Groupe) -> String {
        if !groupe.nom.is_empty() {
            return groupe.nom.clone();
        }
        let connu = groupe.correspondant().and_then(|cle| self.connus.iter().find(|c| c.cle == cle));
        match (connu, groupe.attendu()) {
            (Some(connu), _) => connu.pseudo.clone(),
            // Plus court que l'adresse courte, qui serait coupée une deuxième fois dans la colonne.
            (None, Some(adresse)) => adresse.en_guise_de_nom(),
            (None, None) => "New person".into(),
        }
    }

    /// Le texte à donner pour y faire entrer quelqu'un.
    pub fn invitation(&self, groupe: &Groupe) -> Zeroizing<String> {
        let invitation = Invitation {
            secret: groupe.secret,
            inviteur: Adresse::de_cle(&self.cle_publique),
            relais: groupe.relais.clone(),
            nom: (!groupe.a_deux()).then(|| groupe.nom.clone()),
            a_deux: groupe.a_deux(),
        };
        invitation.ecrire()
    }

    /// Deux groupes du même nom se confondraient dans la liste.
    pub fn nom_libre(&self, voulu: &str) -> String {
        let pris = |nom: &str| self.groupes.iter().any(|g| !g.a_deux() && meme_nom(&g.nom, nom));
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

    /// Retient un correspondant. `verifie` à `None` garde la confiance déjà accordée, tant qu'il garde aussi son nom : sinon, quelqu'un
    /// de vérifié sous un nom reviendrait sous celui d'un autre, avec la marque. Renvoie vrai s'il faut enregistrer.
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
        let garde = connu.verifie && meme_nom(&connu.pseudo, pseudo);
        let nouveau = Connu { cle, pseudo: pseudo.to_owned(), verifie: verifie.unwrap_or(garde) };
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
    /// Le coffre sur la clé n'est plus celui que cette fenêtre a lu.
    Change,
    DejaOuvert,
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
            Self::Change => write!(f, "Not saved: another aparte window changed this drive. Close one of them, then lock and unlock this one."),
            Self::DejaOuvert => write!(f, "aparte is already open on this drive. Close the other window first."),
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
    /// Le numéro unique de la dernière version lue ou écrite ici. Tout autre vient d'une autre fenêtre, et l'écraser perdrait son travail.
    version: Cell<Option<[u8; TAILLE_NONCE]>>,
    verrou: Option<Arc<Verrou>>,
    pub contenu: Contenu,
}

impl Coffre {
    /// Une clé arrachée pendant le remplacement peut ne laisser que la copie, déjà complète : elle reprend sa place.
    pub fn recuperer(chemin: &Path) {
        if (!present(chemin) || ecrase(chemin)) && Self::copie_complete(chemin) {
            // En cas d'échec, `creer` refuse d'écraser la copie : rien n'est perdu.
            let _ = fs::rename(chemin.with_extension("nouveau"), chemin);
        }
    }

    fn copie_complete(chemin: &Path) -> bool {
        let copie = disque::lire_borne(&chemin.with_extension("nouveau"), TAILLE_MAX_FICHIER);
        copie.is_ok_and(|octets| octets.is_some_and(|octets| octets.len() > TAILLE_ENTETE + TAILLE_NONCE + 16 && magie_connue(&octets)))
    }

    /// Comme `creer`, mais refuse si une autre fenêtre utilise cette clé. Le verrou tient autant que le coffre.
    pub fn creer_seul(chemin: &Path, code: &str, contenu: Contenu) -> Result<Self, ErreurCoffre> {
        Self::seul(chemin, || Self::creer(chemin, code, contenu))
    }

    /// Comme `ouvrir`, mais refuse si une autre fenêtre utilise cette clé.
    pub fn ouvrir_seul(chemin: &Path, code: &str) -> Result<Self, ErreurCoffre> {
        Self::seul(chemin, || Self::ouvrir(chemin, code))
    }

    fn seul(chemin: &Path, ouvrir: impl FnOnce() -> Result<Self, ErreurCoffre>) -> Result<Self, ErreurCoffre> {
        let verrou = Verrou::prendre(chemin.parent().unwrap_or(chemin)).ok_or(ErreurCoffre::DejaOuvert)?;
        ouvrir().map(|coffre| Self { verrou: Some(Arc::new(verrou)), ..coffre })
    }

    pub fn verrou(&self) -> Option<Arc<Verrou>> {
        self.verrou.clone()
    }

    pub fn creer(chemin: &Path, code: &str, mut contenu: Contenu) -> Result<Self, ErreurCoffre> {
        if present(chemin) || Self::copie_complete(chemin) {
            return Err(ErreurCoffre::DejaPresent);
        }
        contenu.cle_fichiers = Some(hasard()?);
        let (entete, cle) = nouvelle_cle(code)?;
        let coffre = Self { chemin: chemin.to_owned(), entete, cle, version: Cell::new(None), verrou: None, contenu };
        coffre.enregistrer()?;
        Ok(coffre)
    }

    pub fn ouvrir(chemin: &Path, code: &str) -> Result<Self, ErreurCoffre> {
        let octets = disque::lire_borne(chemin, TAILLE_MAX_FICHIER)?.ok_or(ErreurCoffre::Abime)?;
        if octets.len() < TAILLE_ENTETE + TAILLE_NONCE + 16 || !magie_connue(&octets) {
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
        if contenu.groupes.is_empty() && let Ok(salon) = serde_json::from_slice::<Salon>(&clair) {
            contenu.groupes.push(salon.into());
        }
        if contenu.relais.is_empty() {
            // Qui héberge déjà son relais le garde pour la suite.
            contenu.relais = contenu.groupes.first().map_or(RELAIS_PAR_DEFAUT.into(), |g| g.relais.clone());
        }
        let mut coffre = Self { chemin: chemin.to_owned(), entete, cle, version: Cell::new(Some(nonce)), verrou: None, contenu };
        if coffre.contenu.cle_fichiers.is_none() {
            // Une clé pleine ou en lecture seule s'ouvre quand même, et sera mise à jour une autre fois.
            let _ = coffre.moderniser();
        }
        Ok(coffre)
    }

    fn moderniser(&mut self) -> Result<(), ErreurCoffre> {
        let ancien = self.entete;
        self.entete[..8].copy_from_slice(MAGIE);
        self.contenu.cle_fichiers = Some(hasard()?);
        self.contenu.fichiers_a_convertir = true;
        self.enregistrer().inspect_err(|_| {
            self.entete = ancien;
            self.contenu.cle_fichiers = None;
            self.contenu.fichiers_a_convertir = false;
        })?;
        self.fermer_les_anciennes()
    }

    /// Une fenêtre d'avant la 1.4 encore ouverte remettrait son coffre sans la clé des fichiers, et ils seraient tous perdus. Elle se
    /// ferme d'elle-même quand le coffre disparaît : il s'absente juste assez longtemps, avant que le premier fichier soit converti.
    /// Si la clé est retirée à ce moment-là, `recuperer` le remet en place.
    fn fermer_les_anciennes(&self) -> Result<(), ErreurCoffre> {
        const ESSAIS: usize = 3;
        let cote = self.chemin.with_extension("nouveau");
        for _ in 0..ESSAIS {
            fs::rename(&self.chemin, &cote)?;
            std::thread::sleep(ABSENCE);
            // Elle a pu enregistrer entre-temps, et remplacer les deux.
            if !present(&self.chemin) && self.est_la_notre(&cote) {
                return Ok(fs::rename(&cote, &self.chemin)?);
            }
            self.enregistrer()?;
        }
        Ok(())
    }

    fn est_la_notre(&self, chemin: &Path) -> bool {
        disque::lire_borne(chemin, TAILLE_MAX_FICHIER).is_ok_and(|octets| octets.is_some_and(|octets| version(&octets) == self.version.get()))
    }

    /// Écrit à côté puis remplace : une clé arrachée en pleine écriture garde l'ancien coffre intact.
    pub fn enregistrer(&self) -> Result<(), ErreurCoffre> {
        let refus = |e: serde_json::Error| ErreurCoffre::Disque(e.to_string());
        // La place est mesurée d'abord : en grandissant, le tampon laisserait des copies des clés derrière lui.
        let mut longueur = Compteur::default();
        serde_json::to_writer(&mut longueur, &self.contenu).map_err(refus)?;
        let mut clair = Zeroizing::new(Vec::with_capacity(longueur.0));
        serde_json::to_writer(&mut *clair, &self.contenu).map_err(refus)?;
        self.ecrire(&clair)
    }

    fn ecrire(&self, clair: &[u8]) -> Result<(), ErreurCoffre> {
        let nonce: [u8; TAILLE_NONCE] = hasard()?;
        let secret = chiffre(&self.cle)
            .encrypt(&XNonce::from(nonce), Payload { msg: clair, aad: &self.entete })
            .map_err(|_| ErreurCoffre::Disque("encryption failed".into()))?;

        if (TAILLE_ENTETE + TAILLE_NONCE + secret.len()) as u64 > TAILLE_MAX_FICHIER {
            return Err(ErreurCoffre::Disque("the file would be too big to read back".into()));
        }

        // Une mise à jour coupée a pu laisser le seul coffre valable sous l'autre nom, que la suite efface.
        Self::recuperer(&self.chemin);
        if self.version_sur_la_cle()?.is_some_and(|version| Some(version) != self.version.get()) {
            return Err(ErreurCoffre::Change);
        }
        let provisoire = self.chemin.with_extension("nouveau");
        // Un reste d'une écriture interrompue s'ouvre encore avec le code de l'époque.
        match disque::effacer(&provisoire, TAILLE_MAX_FICHIER) {
            Err(erreur) if erreur.kind() != ErrorKind::NotFound => return Err(erreur.into()),
            _ => {}
        }
        let mut fichier = disque::creer_prive(&provisoire)?;
        fichier.write_all(&self.entete)?;
        fichier.write_all(&nonce)?;
        fichier.write_all(&secret)?;
        fichier.sync_all()?;
        drop(fichier);
        // L'ancien s'ouvre encore avec l'ancien code : il ne doit pas traîner dans la place libre de la clé.
        disque::remplacer(&provisoire, &self.chemin, TAILLE_MAX_FICHIER)?;
        self.version.set(Some(nonce));
        Ok(())
    }

    /// Rien si le coffre n'est plus là : l'écrire le remet en place. Rien non plus si une appli d'avant la 1.4 a remis l'ancien format :
    /// elle a perdu la clé des fichiers, que cette fenêtre est la dernière à connaître.
    fn version_sur_la_cle(&self) -> Result<Option<[u8; TAILLE_NONCE]>, ErreurCoffre> {
        match disque::lire_borne(&self.chemin, TAILLE_MAX_FICHIER) {
            Ok(Some(octets)) if octets.starts_with(ANCIENNE_MAGIE) && self.entete.starts_with(MAGIE) => Ok(None),
            Ok(Some(octets)) => Ok(Some(version(&octets).unwrap_or_default())),
            Ok(None) => Err(ErreurCoffre::Abime),
            Err(erreur) if erreur.kind() == ErrorKind::NotFound => Ok(None),
            Err(erreur) => Err(erreur.into()),
        }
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

/// Un lien cassé compte aussi : `exists` le croirait absent.
fn present(chemin: &Path) -> bool {
    fs::symlink_metadata(chemin).is_ok()
}

/// Le numéro unique que porte chaque version du coffre.
fn version(octets: &[u8]) -> Option<[u8; TAILLE_NONCE]> {
    octets.get(TAILLE_ENTETE..)?.first_chunk().copied()
}

/// Un ancien coffre déjà effacé, dont la place n'a pas été prise à temps par le nouveau.
fn ecrase(chemin: &Path) -> bool {
    disque::lire_borne(chemin, TAILLE_MAX_FICHIER).is_ok_and(|octets| octets.is_some_and(|octets| octets.starts_with(&[0; MAGIE.len()])))
}

fn magie_connue(octets: &[u8]) -> bool {
    octets.starts_with(MAGIE) || octets.starts_with(ANCIENNE_MAGIE)
}

/// Le fichier du coffre peut être copié et attaqué tranquillement ailleurs : un code devinable ne protégerait rien.
pub fn code_trop_facile(code: &str) -> bool {
    zxcvbn::zxcvbn(code, &["aparte"]).score() < zxcvbn::Score::Three || bits(code) < BITS_MIN
}

/// Une estimation prudente, en bits. zxcvbn ne connaît que des mots anglais : pour lui, « soleil marseille » a l'air tiré au hasard.
/// Ici, toute suite de lettres compte comme un mot courant, sauf si elle ne se prononce pas.
fn bits(code: &str) -> f32 {
    const PAR_LETTRE: f32 = 4.7;
    const PAR_CHIFFRE: f32 = 3.3;
    const PAR_SYMBOLE: f32 = 3.0;
    const PAR_ANNEE: f32 = 7.0;
    const LETTRES_MAX: usize = 3;

    let sorte = |c: char| if c.is_alphabetic() { 0 } else if c.is_numeric() { 1 } else { 2 };
    let lettres: Vec<char> = code.chars().collect();
    let blocs = lettres.chunk_by(|a, b| sorte(*a) == sorte(*b) && !(a.is_lowercase() && b.is_uppercase()));
    let mut vus: Vec<String> = Vec::new();
    let mut total = 0.0;
    for bloc in blocs {
        let texte = Zeroizing::new(bloc.iter().collect::<String>().to_lowercase());
        // Répéter un mot n'apporte rien.
        if texte.trim().is_empty() || vus.contains(&texte) {
            continue;
        }
        total += match sorte(bloc[0]) {
            0 => {
                let consonne = |c: &char| "bcdfghjklmnpqrstvwxz".contains(*c);
                let minuscules: Vec<char> = texte.chars().collect();
                let imprononcables: usize = minuscules.chunk_by(|a, b| consonne(a) && consonne(b)).map(|suite| suite.len().saturating_sub(LETTRES_MAX)).sum();
                PAR_LETTRE * (bloc.len().min(LETTRES_MAX) + imprononcables) as f32
            }
            1 if bloc.len() >= 4 && (texte.contains("19") || texte.contains("20")) => PAR_ANNEE + PAR_CHIFFRE * (bloc.len() - 4) as f32,
            1 => PAR_CHIFFRE * bloc.len() as f32,
            _ => PAR_SYMBOLE,
        };
        vus.push(texte.to_string());
    }
    vus.zeroize();
    total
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

struct Travail(Vec<Block>);

impl Drop for Travail {
    fn drop(&mut self) {
        self.0.fill(Block::new());
        // Sans ça, le compilateur pourrait juger inutile d'effacer ce qui n'est plus lu.
        std::hint::black_box(self.0.as_mut_ptr());
    }
}

fn deriver(code: &str, entete: &[u8; TAILLE_ENTETE]) -> Result<Zeroizing<[u8; 32]>, ErreurCoffre> {
    let lire = |debut: usize| u32::from_le_bytes(entete[debut..debut + 4].try_into().expect("4 octets"));
    let (memoire, passes, voies) = (lire(8), lire(12), lire(16));
    if memoire > MEMOIRE_KIO_MAX || passes > PASSES_MAX || voies != VOIES {
        return Err(ErreurCoffre::Abime);
    }
    let reglages = Params::new(memoire, passes, voies, Some(32)).map_err(|_| ErreurCoffre::Abime)?;
    // Ces 192 Mio permettent de retrouver la clé sans le code : ils sont effacés avant d'être rendus au système.
    let mut travail = Travail(Vec::new());
    travail.0.try_reserve_exact(reglages.block_count()).map_err(|_| ErreurCoffre::Disque("not enough memory".into()))?;
    travail.0.resize(reglages.block_count(), Block::new());
    let mut cle = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, reglages)
        .hash_password_into_with_memory(code.as_bytes(), &entete[20..], cle.as_mut(), travail.0.as_mut_slice())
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
        let mut coffre = Coffre::creer(&chemin, "canal lumiere portail", Contenu::nouveau("Élodie".into(), ([1; 32], [2; 32]))).unwrap();
        coffre.entete[..8].copy_from_slice(ANCIENNE_MAGIE);

        let mut json = serde_json::to_value(&coffre.contenu).unwrap();
        let ancien = json.as_object_mut().unwrap();
        for recent in ["cle_fichiers", "fichiers_a_convertir", "groupes", "relais", "son", "notification", "frappe", "captures_permises"] {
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
        assert_eq!(contenu.relais, "wss://relais.exemple.fr", "son relais à lui sert aussi pour la suite");
        assert!(contenu.son && contenu.notification && contenu.frappe && !contenu.captures_permises);
        assert!(contenu.cle_fichiers.is_some_and(|cle| cle != [0; 32]) && contenu.fichiers_a_convertir);
        repris.enregistrer().unwrap();
        assert_eq!(Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap().contenu.groupes[0].secret, [8; 32], "le salon est perdu après une écriture");
    }

    fn ancien(chemin: &Path) -> Coffre {
        let mut coffre = Coffre::creer(chemin, "canal lumiere portail", Contenu::nouveau("Élodie".into(), ([1; 32], [2; 32]))).unwrap();
        coffre.entete[..8].copy_from_slice(ANCIENNE_MAGIE);
        coffre.contenu.cle_fichiers = None;
        coffre.enregistrer().unwrap();
        coffre
    }

    /// Une appli d'avant la 1.4 oublierait la clé des fichiers en enregistrant : elle doit refuser d'ouvrir, donc d'écrire.
    #[test]
    fn la_cle_des_fichiers_ne_change_plus_et_l_ancienne_appli_refuse() {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("coffre.aparte");
        ancien(&chemin);
        assert!(fs::read(&chemin).unwrap().starts_with(ANCIENNE_MAGIE));
        let cle = |code| Coffre::ouvrir(&chemin, code).unwrap().contenu.cle_fichiers.unwrap();
        let premiere = cle("canal lumiere portail");
        assert!(fs::read(&chemin).unwrap().starts_with(MAGIE));
        assert_eq!(cle("canal lumiere portail"), premiere);
        Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap().changer_code("pluie tambour 43").unwrap();
        assert_eq!(cle("pluie tambour 43"), premiere);

        // Remettre la vieille marque pour amadouer l'ancienne appli casse le sceau.
        let mut triche = fs::read(&chemin).unwrap();
        triche[..8].copy_from_slice(ANCIENNE_MAGIE);
        fs::write(&chemin, triche).unwrap();
        assert_eq!(Coffre::ouvrir(&chemin, "pluie tambour 43").err(), Some(ErreurCoffre::CodeRefuse));
    }

    /// Une 1.3 restée ouverte réécrit son coffre, sans la clé des fichiers, pendant que la 1.4 le met à jour puis juste après.
    #[test]
    fn une_ancienne_fenetre_ne_fait_pas_perdre_la_cle_des_fichiers() {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("coffre.aparte");
        let vieux = ancien(&chemin);
        let remettre = |copie: &[u8]| {
            fs::write(chemin.with_extension("nouveau"), copie).unwrap();
            fs::rename(chemin.with_extension("nouveau"), &chemin).unwrap();
        };
        let copie = fs::read(&chemin).unwrap();
        let recent = std::thread::scope(|fils| {
            fils.spawn(|| {
                while !fs::read(chemin.with_extension("nouveau")).is_ok_and(|octets| octets.starts_with(MAGIE)) || chemin.exists() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                remettre(&copie);
            });
            Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap()
        });
        let cle = recent.contenu.cle_fichiers.unwrap();
        let relue = || Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap().contenu.cle_fichiers;
        assert_eq!(relue(), Some(cle));
        remettre(&copie);
        recent.enregistrer().unwrap();
        assert_eq!(relue(), Some(cle));
        assert_eq!(vieux.enregistrer().err(), Some(ErreurCoffre::Change));
    }

    /// Une fenêtre d'avant la 1.4 se ferme quand le coffre manque deux fois de suite, à 600 ms d'écart.
    #[test]
    fn la_mise_a_jour_ferme_les_anciennes_fenetres() {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("coffre.aparte");
        ancien(&chemin);
        let (fini, mut absences, mut fermee) = (std::sync::atomic::AtomicBool::new(false), 0, false);
        std::thread::scope(|fils| {
            fils.spawn(|| {
                Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap();
                fini.store(true, std::sync::atomic::Ordering::Relaxed);
            });
            while !fini.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(600));
                absences = if chemin.exists() { 0 } else { absences + 1 };
                fermee |= absences >= 2;
            }
        });
        assert!(fermee);
    }

    /// Clé arrachée au pire moment : le coffre attend sous l'autre nom, ou son ancienne version est déjà effacée.
    #[test]
    fn un_coffre_coupe_en_pleine_ecriture_se_retrouve() {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("coffre.aparte");
        let cote = chemin.with_extension("nouveau");
        ancien(&chemin);
        let coffre = Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap();
        fs::rename(&chemin, &cote).unwrap();
        coffre.enregistrer().unwrap();
        fs::rename(&chemin, &cote).unwrap();
        fs::write(&chemin, [0; 500]).unwrap();
        Coffre::recuperer(&chemin);
        assert!(!cote.exists());
        Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap();
        // Un vrai coffre, lui, n'est jamais remplacé par ce qui traîne à côté.
        let bon = fs::read(&chemin).unwrap();
        fs::write(&cote, [MAGIE.as_slice(), &[1; 500]].concat()).unwrap();
        Coffre::recuperer(&chemin);
        assert!(fs::read(&chemin).unwrap() == bon);
    }

    #[test]
    fn une_cle_ne_s_ouvre_que_dans_une_fenetre() {
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("coffre.aparte");
        drop(ancien(&chemin));
        let premier = Coffre::ouvrir_seul(&chemin, "canal lumiere portail").unwrap();
        let reserve = crate::fichiers::Reserve::ouvrir(&premier);
        assert_eq!(Coffre::ouvrir_seul(&chemin, "canal lumiere portail").err(), Some(ErreurCoffre::DejaOuvert));
        drop(premier);
        assert_eq!(Coffre::ouvrir_seul(&chemin, "canal lumiere portail").err(), Some(ErreurCoffre::DejaOuvert), "un fichier est encore en cours d'écriture");
        drop(reserve);
        assert!(Coffre::ouvrir_seul(&chemin, "mauvais code").is_err());
        Coffre::ouvrir_seul(&chemin, "canal lumiere portail").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn un_ancien_coffre_en_lecture_seule_s_ouvre_sans_rien_changer() {
        use std::os::unix::fs::PermissionsExt;
        let dossier = tempfile::tempdir().unwrap();
        let chemin = dossier.path().join("coffre.aparte");
        ancien(&chemin);
        let avant = fs::read(&chemin).unwrap();
        fs::set_permissions(dossier.path(), fs::Permissions::from_mode(0o500)).unwrap();
        let coffre = Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap();
        fs::set_permissions(dossier.path(), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(coffre.contenu.cle_fichiers.is_none() && !coffre.contenu.fichiers_a_convertir);
        assert!(fs::read(&chemin).unwrap() == avant);
        coffre.enregistrer().unwrap();
        assert!(Coffre::ouvrir(&chemin, "canal lumiere portail").unwrap().contenu.cle_fichiers.is_some());
    }
}
