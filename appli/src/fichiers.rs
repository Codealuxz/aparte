//! Le coffre-fort : des fichiers de toute taille, chiffrés sur la clé et ouverts par le même code que l'appli.
//! Chacun a ses propres clés, et passe morceau par morceau : il n'est jamais en entier en mémoire.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chacha20poly1305::aead::{Aead, AeadInOut, KeyInit, Payload};
use chacha20poly1305::{Key, Tag, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroizing;

use crate::coffre::{Coffre, hasard};
use crate::vignette::{self, Atelier, Corps, LIMITE_MEMOIRE, Recette, Vignette};

pub const DOSSIER: &str = "coffre-fort";

const MAGIE: &[u8; 8] = b"APFORT1\0";
const TAILLE_SEL: usize = 32;
const TAILLE_SCEAU: usize = 16;
/// Nom, taille et date, complétés par des zéros : la longueur du nom ne se devine pas.
const TAILLE_ENTETE: usize = 4096;
const DEBUT: usize = MAGIE.len() + TAILLE_SEL + TAILLE_ENTETE + TAILLE_SCEAU;
const MORCEAU: usize = 1024 * 1024;
/// Sans pauses, le système garderait des gigaoctets en attente : la barre mentirait, et annuler prendrait des minutes.
const PAS_SYNCHRO: usize = 8 * MORCEAU;

const CHIFFRE: &str = "aparte";
const PROVISOIRE: &str = "provisoire";
const VIGNETTE: &str = "vignette";

const MAGIE_VIGNETTE: &[u8; 8] = b"APVIGN1\0";
/// La taille d'un aperçu en dirait long sur ce qu'il montre : elle est arrondie.
const PALIER_VIGNETTE: usize = 16 * 1024;
const DEBUT_VIGNETTE: usize = MAGIE_VIGNETTE.len() + TAILLE_SEL;
/// À augmenter quand l'appli apprend à montrer de nouveaux fichiers : ceux qui n'avaient rien seront réessayés.
const VERSION_VIGNETTE: u8 = 1;
/// Une clé passe d'un système à l'autre, et chacun sait montrer des fichiers que les autres ne lisent pas.
const SYSTEME: u8 = if cfg!(target_os = "macos") {
    1
} else if cfg!(windows) {
    2
} else {
    4
};
const TOUS_LES_SYSTEMES: u8 = 0xFF;
/// La plus petite limite des systèmes courants : 255 octets sous Linux.
const NOM_MAX: usize = 255;
const EXTENSION_MAX: usize = 24;
const ATTENTE_FERMETURE: Duration = Duration::from_secs(3);

#[derive(Debug, PartialEq)]
pub enum Erreur {
    Annule,
    Introuvable,
    Dossier,
    PasOrdinaire,
    LectureRefusee,
    Change,
    Place,
    TropGros,
    CleEnLectureSeule,
    DossierRefuse,
    Abime,
    TropLourd,
    Disque(String),
}

impl std::fmt::Display for Erreur {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Annule => "Cancelled.",
            Self::Introuvable => "This file is no longer there.",
            Self::Dossier => "This is a folder. Zip it first.",
            Self::PasOrdinaire => "This is a shortcut or a special file. Add the original file instead.",
            Self::LectureRefusee => "This computer won't let aparte read this file.",
            Self::Change => "This file changed while it was being copied. Close it, then try again.",
            Self::Place => "Not enough space left. Free some up, then try again.",
            Self::TropGros => "This file is too big for this drive format. FAT32 stops at 4 GB, exFAT doesn't.",
            Self::CleEnLectureSeule => "Can't write to the USB drive. If it uses NTFS, a Mac can only read it: reformat it as exFAT.",
            Self::DossierRefuse => "Can't write to this folder. Pick another one.",
            Self::Abime => "This file is damaged or incomplete, so it can't be opened.",
            Self::TropLourd => "This file is too big to show here. Save a copy to open it.",
            Self::Disque(detail) => return write!(f, "The drive isn't responding: {detail}"),
        })
    }
}

/// `refus` dit ce qu'un accès interdit veut dire à cet endroit : la source, la clé ou le dossier d'arrivée.
fn traduire(refus: Erreur) -> impl FnOnce(io::Error) -> Erreur {
    |erreur| match erreur.kind() {
        ErrorKind::NotFound => Erreur::Introuvable,
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Erreur::Place,
        ErrorKind::FileTooLarge => Erreur::TropGros,
        ErrorKind::ReadOnlyFilesystem | ErrorKind::PermissionDenied => refus,
        _ => Erreur::Disque(erreur.to_string()),
    }
}

/// L'avancement d'un travail, partagé entre l'écran et le fil qui s'en occupe.
#[derive(Default)]
pub struct Suivi {
    annule: AtomicBool,
    fini: AtomicBool,
    fait: AtomicU64,
    total: AtomicU64,
}

impl Suivi {
    pub fn annuler(&self) {
        self.annule.store(true, Ordering::Relaxed);
    }

    pub fn est_annule(&self) -> bool {
        self.annule.load(Ordering::Relaxed)
    }

    pub fn prevoir(&self, octets: u64) {
        self.total.store(octets, Ordering::Relaxed);
    }

    /// Octets traités, octets prévus.
    pub fn avancement(&self) -> (u64, u64) {
        let total = self.total.load(Ordering::Relaxed);
        (self.fait.load(Ordering::Relaxed).min(total), total)
    }

    fn avancer(&self, octets: usize) {
        self.fait.fetch_add(octets as u64, Ordering::Relaxed);
    }

    fn continuer(&self) -> Result<(), Erreur> {
        if self.est_annule() { Err(Erreur::Annule) } else { Ok(()) }
    }
}

/// Les travaux en cours, pour que l'appli ne se ferme pas au milieu d'un fichier à moitié écrit.
#[derive(Default)]
struct Travaux(Mutex<Vec<Arc<Suivi>>>);

static TRAVAUX: Travaux = Travaux(Mutex::new(Vec::new()));

impl Travaux {
    fn lancer(&self, suivi: &Arc<Suivi>, travail: impl FnOnce(&Suivi) + Send + 'static) {
        let mut liste = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        liste.retain(|s| !s.fini.load(Ordering::Acquire));
        liste.push(suivi.clone());
        let suivi = suivi.clone();
        std::thread::spawn(move || {
            travail(&suivi);
            suivi.fini.store(true, Ordering::Release);
        });
    }

    fn arreter(&self, delai: Duration) {
        let liste = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        liste.iter().for_each(|s| s.annuler());
        let limite = Instant::now() + delai;
        while Instant::now() < limite && liste.iter().any(|s| !s.fini.load(Ordering::Acquire)) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

pub fn lancer(suivi: &Arc<Suivi>, travail: impl FnOnce(&Suivi) + Send + 'static) {
    TRAVAUX.lancer(suivi, travail);
}

/// À la fermeture de l'appli : annule tout et laisse aux fichiers incomplets le temps d'être effacés.
pub fn arreter() {
    TRAVAUX.arreter(ATTENTE_FERMETURE);
}

#[derive(Serialize, Deserialize)]
struct Entete {
    nom: String,
    taille: u64,
    date: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fichier {
    pub id: [u8; 16],
    pub nom: Zeroizing<String>,
    pub taille: u64,
    /// Jour du dépôt, en secondes depuis 1970.
    pub date: i64,
    /// Faux si le fichier chiffré n'a pas la longueur annoncée.
    pub entier: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct Inventaire {
    pub fichiers: Vec<Fichier>,
    /// Abîmés dès l'en-tête, ou chiffrés par un autre coffre : rien ne permet de les distinguer.
    pub illisibles: usize,
}

/// Un aperçu relu sur la clé, et les systèmes qui ont déjà essayé de le faire avec cette version.
struct VignetteRangee {
    vignette: Vignette,
    essais: u8,
}

struct Ouvert {
    source: File,
    cle: Zeroizing<[u8; 32]>,
    entete: Entete,
    entier: bool,
}

#[derive(Clone)]
pub struct Reserve {
    dossier: PathBuf,
    cle: Zeroizing<[u8; 32]>,
}

impl Reserve {
    /// La clé vient de l'identité, pas du code d'accès : changer de code ne demande de rechiffrer aucun fichier.
    pub fn ouvrir(coffre: &Coffre) -> Self {
        Self::new(coffre.dossier().join(DOSSIER), &coffre.contenu.cle_privee)
    }

    fn new(dossier: PathBuf, cle_privee: &[u8; 32]) -> Self {
        Self { dossier, cle: deriver(None, cle_privee, b"aparte/coffre-fort") }
    }

    fn chemin(&self, id: &[u8; 16], extension: &str) -> PathBuf {
        self.dossier.join(format!("{}.{extension}", hexa(id)))
    }

    fn cles(&self, sel: &[u8; TAILLE_SEL]) -> [Zeroizing<[u8; 32]>; 2] {
        [&b"aparte/coffre-fort/en-tete"[..], b"aparte/coffre-fort/contenu"].map(|usage| deriver(Some(sel), &self.cle, usage))
    }

    /// Ce qu'une clé arrachée ou un plantage a laissé en plan, et les aperçus dont le fichier n'est plus là.
    pub fn nettoyer(&self) {
        for entree in fs::read_dir(&self.dossier).into_iter().flatten().flatten() {
            let orpheline = || lire_id(&entree, VIGNETTE).is_some_and(|id| self.chemin(&id, CHIFFRE).try_exists().is_ok_and(|present| !present));
            if lire_id(&entree, PROVISOIRE).is_some() || orpheline() {
                // Un reste qui résiste ne gêne personne : il n'apparaît jamais dans la liste.
                let _ = fs::remove_file(entree.path());
            }
        }
    }

    /// Les plus récents d'abord. Un fichier illisible est compté, jamais bloquant.
    pub fn lister(&self) -> Result<Inventaire, Erreur> {
        let entrees = match fs::read_dir(&self.dossier) {
            Ok(entrees) => entrees,
            Err(erreur) if erreur.kind() == ErrorKind::NotFound => return Ok(Inventaire::default()),
            Err(erreur) => return Err(traduire(Erreur::LectureRefusee)(erreur)),
        };
        let mut inventaire = Inventaire::default();
        for id in entrees.flatten().filter_map(|entree| lire_id(&entree, CHIFFRE)) {
            match self.ouvrir_fichier(&id) {
                Ok(ouvert) => inventaire.fichiers.push(Fichier {
                    id,
                    nom: nom_acceptable(&ouvert.entete.nom).into(),
                    taille: ouvert.entete.taille,
                    date: ouvert.entete.date,
                    entier: ouvert.entier,
                }),
                Err(_) => inventaire.illisibles += 1,
            }
        }
        inventaire.fichiers.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| a.nom.cmp(&b.nom)));
        Ok(inventaire)
    }

    fn ouvrir_fichier(&self, id: &[u8; 16]) -> Result<Ouvert, Erreur> {
        let mut source = File::open(self.chemin(id, CHIFFRE)).map_err(traduire(Erreur::LectureRefusee))?;
        let longueur = source.metadata().map_err(traduire(Erreur::LectureRefusee))?.len();
        let mut debut = [0u8; DEBUT];
        source.read_exact(&mut debut).map_err(lecture_chiffree)?;
        let (magie, reste) = debut.split_at(MAGIE.len());
        let (sel, secret) = reste.split_at(TAILLE_SEL);
        if magie != MAGIE {
            return Err(Erreur::Abime);
        }
        let [cle_entete, cle] = self.cles(sel.try_into().expect("taille fixe"));
        let clair = chiffre(&cle_entete).decrypt(&nonce(0), Payload { msg: secret, aad: MAGIE }).map_err(|_| Erreur::Abime)?;
        let clair = Zeroizing::new(clair);
        let fin = clair.iter().rposition(|octet| *octet != 0).map_or(0, |place| place + 1);
        let entete: Entete = serde_json::from_slice(&clair[..fin]).map_err(|_| Erreur::Abime)?;
        let entier = longueur_chiffree(entete.taille) == Some(longueur);
        Ok(Ouvert { source, cle, entete, entier })
    }

    /// Chiffre une copie du fichier, et fait son aperçu en même temps. L'original n'est ni modifié, ni supprimé.
    pub fn deposer(&self, source: &Path, suivi: &Suivi) -> Result<Fichier, Erreur> {
        let echec = AtomicBool::new(false);
        let nom = source.file_name().unwrap_or_default().to_string_lossy();
        std::thread::scope(|fils| {
            let apercu = fils.spawn(|| vignette::fabriquer(source, &nom, &|| suivi.est_annule() || echec.load(Ordering::Relaxed)));
            let depose = self.chiffrer(source, suivi);
            echec.store(depose.is_err(), Ordering::Relaxed);
            // Un aperçu manqué n'enlève rien au fichier, déjà à l'abri : `rattraper_vignette` réessaiera.
            if let (Ok(Some(vignette)), Ok(fichier)) = (apercu.join(), &depose) {
                let _ = self.ranger_vignette(&fichier.id, &vignette, essais_pour(&nom));
            }
            depose
        })
    }

    fn chiffrer(&self, source: &Path, suivi: &Suivi) -> Result<Fichier, Erreur> {
        let (mut lecture, infos) = ouvrir_source(source)?;
        let taille = infos.len();
        // Le Mac sépare les lettres de leurs accents dans les noms de fichiers, Windows et Linux non.
        let nom: String = source.file_name().unwrap_or_default().to_string_lossy().nfc().collect();
        let date = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let (id, sel) = (tirer::<16>()?, tirer::<TAILLE_SEL>()?);
        let [cle_entete, cle] = self.cles(&sel);

        let entete = Entete { nom, taille, date };
        let mut clair = Zeroizing::new(Vec::with_capacity(TAILLE_ENTETE));
        serde_json::to_writer(&mut *clair, &entete).map_err(|e| Erreur::Disque(e.to_string()))?;
        if clair.len() > TAILLE_ENTETE {
            return Err(Erreur::Disque("the file name is too long".into()));
        }
        clair.resize(TAILLE_ENTETE, 0);
        let secret = chiffre(&cle_entete).encrypt(&nonce(0), Payload { msg: &clair, aad: MAGIE }).map_err(|_| chiffrement_impossible())?;

        let sur_la_cle = || traduire(Erreur::CleEnLectureSeule);
        fs::create_dir_all(&self.dossier).map_err(sur_la_cle())?;
        let mut copie = Provisoire::creer(self.chemin(&id, PROVISOIRE)).map_err(sur_la_cle())?;
        copie.ecrire(&[&MAGIE[..], &sel, &secret].concat()).map_err(sur_la_cle())?;

        let moteur = chiffre(&cle);
        let mut tampon = Zeroizing::new(vec![0u8; MORCEAU + TAILLE_SCEAU]);
        for Morceau { numero, longueur, dernier } in morceaux(taille) {
            suivi.continuer()?;
            lecture.read_exact(&mut tampon[..longueur]).map_err(|erreur| match erreur.kind() {
                ErrorKind::UnexpectedEof => Erreur::Change,
                _ => traduire(Erreur::LectureRefusee)(erreur),
            })?;
            let sceau = moteur
                .encrypt_inout_detached(&nonce(numero), &lier(numero, dernier), (&mut tampon[..longueur]).into())
                .map_err(|_| chiffrement_impossible())?;
            tampon[longueur..longueur + TAILLE_SCEAU].copy_from_slice(&sceau);
            copie.ecrire(&tampon[..longueur + TAILLE_SCEAU]).map_err(sur_la_cle())?;
            suivi.avancer(longueur);
        }
        let encore = lecture.read(&mut [0]).map_err(traduire(Erreur::LectureRefusee))?;
        let apres = lecture.metadata().map_err(traduire(Erreur::LectureRefusee))?;
        if encore > 0 || apres.modified().ok() != infos.modified().ok() {
            return Err(Erreur::Change);
        }
        suivi.continuer()?;
        copie.achever().and_then(|()| copie.nommer(&self.chemin(&id, CHIFFRE))).map_err(sur_la_cle())?;
        Ok(Fichier { id, nom: nom_acceptable(&entete.nom).into(), taille, date, entier: true })
    }

    /// Pose une copie en clair dans `dossier`, sans rien écraser. Renvoie le chemin obtenu.
    pub fn sortir(&self, id: &[u8; 16], dossier: &Path, suivi: &Suivi) -> Result<PathBuf, Erreur> {
        let ouvert = self.ouvrir_fichier(id)?;
        let nom = nom_acceptable(&ouvert.entete.nom);
        let sur_place = || |erreur: io::Error| match erreur.kind() {
            ErrorKind::NotFound => Erreur::DossierRefuse,
            _ => traduire(Erreur::DossierRefuse)(erreur),
        };
        let mut copie = Provisoire::creer(dossier.join(format!("aparte-{}.partial", hexa(&tirer::<8>()?)))).map_err(sur_place())?;
        ouvert.dechiffrer(suivi, |clair| copie.ecrire(clair).map_err(sur_place()))?;
        copie.achever().map_err(sur_place())?;
        suivi.continuer()?;
        let arrivee = reserver(dossier, &nom).map_err(sur_place())?;
        if let Err(erreur) = copie.nommer(&arrivee) {
            // La place réservée est un fichier vide : la laisser ferait croire que la copie a réussi.
            let _ = fs::remove_file(&arrivee);
            return Err(sur_place()(erreur));
        }
        Ok(arrivee)
    }

    /// Déchiffre en mémoire, sans rien écrire sur aucun disque.
    pub fn lire(&self, id: &[u8; 16], limite: u64, suivi: &Suivi) -> Result<Zeroizing<Vec<u8>>, Erreur> {
        let ouvert = self.ouvrir_fichier(id)?;
        if ouvert.entete.taille > limite {
            return Err(Erreur::TropLourd);
        }
        // La place est prise d'un coup : en grandissant, le vecteur laisserait des copies en clair derrière lui.
        let mut clair = Zeroizing::new(Vec::with_capacity(ouvert.entete.taille as usize));
        ouvert.dechiffrer(suivi, |morceau| {
            clair.extend_from_slice(morceau);
            Ok(())
        })?;
        Ok(clair)
    }

    pub fn supprimer(&self, id: &[u8; 16]) -> Result<(), Erreur> {
        let chemin = self.chemin(id, CHIFFRE);
        fs::remove_file(&chemin).map_err(traduire(Erreur::CleEnLectureSeule))?;
        // S'il résiste, `nettoyer` s'en chargera : il n'a plus de fichier.
        let _ = fs::remove_file(self.chemin(id, VIGNETTE));
        fixer_dossier(&chemin);
        Ok(())
    }

    /// L'aperçu déjà rangé sur la clé. `None` s'il n'y en a pas, s'il est abîmé, ou si cette version de l'appli ou cet
    /// ordinateur n'ont pas encore essayé de montrer un fichier qui n'a rien donné ailleurs.
    pub fn vignette(&self, id: &[u8; 16]) -> Option<Vignette> {
        let rangee = self.lire_vignette(id)?;
        (rangee.vignette.corps != Corps::Rien || rangee.essais & SYSTEME != 0).then_some(rangee.vignette)
    }

    /// Fait l'aperçu d'un fichier déjà chiffré. Il passe directement dans le sous-processus, sans toucher aucun disque.
    pub fn rattraper_vignette(&self, id: &[u8; 16], suivi: &Suivi) -> Result<Vignette, Erreur> {
        let ouvert = self.ouvrir_fichier(id)?;
        if !ouvert.entier {
            return Err(Erreur::Abime);
        }
        if !vignette::pret() {
            return Ok(Vignette::RIEN);
        }
        let nom = ouvert.entete.nom.clone();
        let Some(vignette) = self.montrer(ouvert, &nom, suivi)? else { return Ok(Vignette::RIEN) };
        let rangee = self.lire_vignette(id);
        let deja = rangee.as_ref().map_or(0, |rangee| rangee.essais);
        // Depuis la mémoire, une vidéo ne donne rien : l'aperçu fait au dépôt vaut mieux.
        if let Some(rangee) = rangee.filter(|rangee| vignette.corps == Corps::Rien && rangee.vignette.corps != Corps::Rien) {
            return Ok(rangee.vignette);
        }
        // Une clé pleine ou en lecture seule n'empêche pas de montrer ce qui vient d'être fait.
        let _ = self.ranger_vignette(id, &vignette, deja | essais_pour(&nom));
        Ok(vignette)
    }

    /// `None` si le sous-processus n'a pas pu être lancé.
    fn montrer(&self, ouvert: Ouvert, nom: &str, suivi: &Suivi) -> Result<Option<Vignette>, Erreur> {
        let recette = vignette::classer(nom).1;
        let debut_seulement = recette == Recette::Texte;
        let sans_espoir = matches!(recette, Recette::Aucune | Recette::Systeme | Recette::Video);
        if sans_espoir || (ouvert.entete.taille > LIMITE_MEMOIRE && !debut_seulement) {
            return Ok(Some(Vignette::RIEN));
        }
        let Some(mut atelier) = Atelier::pour_un_contenu(nom) else { return Ok(None) };
        let mut assez = false;
        let envoi = ouvert.dechiffrer(suivi, |clair| {
            assez = !atelier.envoyer(clair) || debut_seulement;
            if assez { Err(Erreur::Annule) } else { Ok(()) }
        });
        if !assez {
            envoi?;
        }
        atelier.attendre(&|| suivi.est_annule()).map(Some).ok_or(Erreur::Annule)
    }

    fn lire_vignette(&self, id: &[u8; 16]) -> Option<VignetteRangee> {
        let mut secret = Vec::new();
        let limite = (DEBUT_VIGNETTE + longueur_de_vignette(2 + Vignette::TAILLE_MAX) + TAILLE_SCEAU) as u64;
        File::open(self.chemin(id, VIGNETTE)).ok()?.take(limite).read_to_end(&mut secret).ok()?;
        let (sel, secret) = secret.strip_prefix(MAGIE_VIGNETTE)?.split_first_chunk()?;
        let clair = Zeroizing::new(chiffre(&self.cle_vignette(sel)).decrypt(&nonce(0), Payload { msg: secret, aad: &lier_vignette(id) }).ok()?);
        let (&[version, essais], contenu) = clair.split_first_chunk()?;
        let essais = if version < VERSION_VIGNETTE { 0 } else { essais };
        Some(VignetteRangee { vignette: Vignette::decoder(contenu)?, essais })
    }

    fn ranger_vignette(&self, id: &[u8; 16], vignette: &Vignette, essais: u8) -> Result<(), Erreur> {
        let sel = tirer::<TAILLE_SEL>()?;
        let contenu = Zeroizing::new(vignette.encoder());
        let mut clair = Zeroizing::new(vec![0; longueur_de_vignette(2 + contenu.len())]);
        clair[..2].copy_from_slice(&[VERSION_VIGNETTE, essais]);
        clair[2..2 + contenu.len()].copy_from_slice(&contenu);
        let secret = chiffre(&self.cle_vignette(&sel)).encrypt(&nonce(0), Payload { msg: &clair, aad: &lier_vignette(id) }).map_err(|_| chiffrement_impossible())?;
        let sur_la_cle = || traduire(Erreur::CleEnLectureSeule);
        let mut copie = Provisoire::creer(self.chemin(id, PROVISOIRE)).map_err(sur_la_cle())?;
        copie.ecrire(&[&MAGIE_VIGNETTE[..], &sel, &secret].concat()).map_err(sur_la_cle())?;
        copie.achever().and_then(|()| copie.nommer(&self.chemin(id, VIGNETTE))).map_err(sur_la_cle())
    }

    fn cle_vignette(&self, sel: &[u8; TAILLE_SEL]) -> Zeroizing<[u8; 32]> {
        deriver(Some(sel), &self.cle, b"aparte/coffre-fort/vignette")
    }
}

/// Un genre que l'appli ne montre jamais n'a pas à être réessayé ailleurs.
fn essais_pour(nom: &str) -> u8 {
    if vignette::classer(nom).1 == Recette::Aucune { TOUS_LES_SYSTEMES } else { SYSTEME }
}

fn longueur_de_vignette(contenu: usize) -> usize {
    contenu.next_multiple_of(PALIER_VIGNETTE)
}

/// Le fichier est scellé avec son aperçu : donner à l'un celui d'un autre se voit.
fn lier_vignette(id: &[u8; 16]) -> [u8; 24] {
    let mut lien = [0u8; 24];
    lien[..8].copy_from_slice(MAGIE_VIGNETTE);
    lien[8..].copy_from_slice(id);
    lien
}

impl Ouvert {
    fn dechiffrer(mut self, suivi: &Suivi, mut vers: impl FnMut(&[u8]) -> Result<(), Erreur>) -> Result<(), Erreur> {
        if !self.entier {
            return Err(Erreur::Abime);
        }
        let moteur = chiffre(&self.cle);
        let mut tampon = Zeroizing::new(vec![0u8; MORCEAU + TAILLE_SCEAU]);
        for Morceau { numero, longueur, dernier } in morceaux(self.entete.taille) {
            suivi.continuer()?;
            self.source.read_exact(&mut tampon[..longueur + TAILLE_SCEAU]).map_err(lecture_chiffree)?;
            let (clair, sceau) = tampon[..longueur + TAILLE_SCEAU].split_at_mut(longueur);
            let sceau = Tag::try_from(&*sceau).expect("taille fixe");
            moteur.decrypt_inout_detached(&nonce(numero), &lier(numero, dernier), (&mut *clair).into(), &sceau).map_err(|_| Erreur::Abime)?;
            vers(clair)?;
            suivi.avancer(longueur);
        }
        Ok(())
    }
}

struct Morceau {
    numero: u64,
    longueur: usize,
    dernier: bool,
}

/// Un fichier vide a quand même un morceau, vide : sans lui, rien ne prouverait qu'il l'était au départ.
fn morceaux(taille: u64) -> impl Iterator<Item = Morceau> {
    let nombre = nombre_de_morceaux(taille);
    (0..nombre).map(move |numero| {
        let longueur = (taille - numero * MORCEAU as u64).min(MORCEAU as u64) as usize;
        Morceau { numero, longueur, dernier: numero + 1 == nombre }
    })
}

fn nombre_de_morceaux(taille: u64) -> u64 {
    taille.div_ceil(MORCEAU as u64).max(1)
}

fn longueur_chiffree(taille: u64) -> Option<u64> {
    (nombre_de_morceaux(taille) * TAILLE_SCEAU as u64).checked_add(taille)?.checked_add(DEBUT as u64)
}

/// Le numéro et le drapeau « dernier » sont scellés avec chaque morceau : les échanger, en couper ou en ajouter se voit.
fn lier(numero: u64, dernier: bool) -> [u8; 17] {
    let mut lien = [0u8; 17];
    lien[..8].copy_from_slice(MAGIE);
    lien[8..16].copy_from_slice(&numero.to_le_bytes());
    lien[16] = u8::from(dernier);
    lien
}

/// Un simple compteur suffit : les clés ne servent qu'à un seul fichier.
fn nonce(numero: u64) -> XNonce {
    let mut nonce = [0u8; 24];
    nonce[..8].copy_from_slice(&numero.to_le_bytes());
    XNonce::from(nonce)
}

fn chiffre(cle: &[u8; 32]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(&Key::from(*cle))
}

fn deriver(sel: Option<&[u8; TAILLE_SEL]>, secret: &[u8; 32], usage: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut sortie = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(sel.map(|s| &s[..]), secret).expand(usage, &mut *sortie).expect("32 octets, longueur toujours acceptée");
    sortie
}

fn tirer<const N: usize>() -> Result<[u8; N], Erreur> {
    hasard().map_err(|_| Erreur::Disque("the system gave no random numbers".into()))
}

fn chiffrement_impossible() -> Erreur {
    Erreur::Disque("encryption failed".into())
}

fn lecture_chiffree(erreur: io::Error) -> Erreur {
    if erreur.kind() == ErrorKind::UnexpectedEof { Erreur::Abime } else { traduire(Erreur::LectureRefusee)(erreur) }
}

fn hexa(octets: &[u8]) -> String {
    octets.iter().map(|o| format!("{o:02x}")).collect()
}

/// Seuls les noms que l'appli fabrique comptent : macOS sème aussi des « ._ » à côté de chaque fichier sur une clé exFAT.
fn lire_id(entree: &fs::DirEntry, extension: &str) -> Option<[u8; 16]> {
    let nom = entree.file_name().into_string().ok()?;
    let chiffres = nom.strip_suffix(extension)?.strip_suffix('.')?;
    let valable = chiffres.len() == 32 && chiffres.bytes().all(|o| matches!(o, b'0'..=b'9' | b'a'..=b'f'));
    if !valable || !entree.file_type().ok()?.is_file() {
        return None;
    }
    let mut id = [0u8; 16];
    for (i, octet) in id.iter_mut().enumerate() {
        *octet = u8::from_str_radix(&chiffres[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(id)
}

pub(crate) fn ouvrir_source(chemin: &Path) -> Result<(File, Metadata), Erreur> {
    let infos = fs::symlink_metadata(chemin).map_err(traduire(Erreur::LectureRefusee))?;
    if infos.is_dir() {
        return Err(Erreur::Dossier);
    }
    // Un raccourci Windows est un fichier ordinaire : le déposer ferait croire que l'original est à l'abri.
    if !infos.is_file() || chemin.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
        return Err(Erreur::PasOrdinaire);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Le fichier a pu être remplacé depuis : ni lien suivi, ni attente sans fin sur un tube.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let fichier = options.open(chemin).map_err(traduire(Erreur::LectureRefusee))?;
    let infos = fichier.metadata().map_err(traduire(Erreur::LectureRefusee))?;
    if infos.is_file() { Ok((fichier, infos)) } else { Err(Erreur::PasOrdinaire) }
}

/// Un fichier en cours d'écriture, sous un nom provisoire. L'abandonner l'efface.
struct Provisoire {
    chemin: PathBuf,
    fichier: Option<File>,
    en_attente: usize,
    nomme: bool,
}

impl Provisoire {
    fn creer(chemin: PathBuf) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let fichier = Some(options.open(&chemin)?);
        Ok(Self { chemin, fichier, en_attente: 0, nomme: false })
    }

    fn ecrire(&mut self, octets: &[u8]) -> io::Result<()> {
        let Some(fichier) = &mut self.fichier else { return Ok(()) };
        fichier.write_all(octets)?;
        self.en_attente += octets.len();
        if self.en_attente >= PAS_SYNCHRO {
            self.en_attente = 0;
            synchroniser(fichier)?;
        }
        Ok(())
    }

    /// Écrit tout pour de bon et ferme : Windows renomme mal un fichier encore ouvert.
    fn achever(&mut self) -> io::Result<()> {
        self.fichier.take().map_or(Ok(()), |fichier| synchroniser(&fichier))
    }

    fn nommer(mut self, arrivee: &Path) -> io::Result<()> {
        fs::rename(&self.chemin, arrivee)?;
        self.nomme = true;
        // Le nom aussi doit être écrit : l'utilisateur va peut-être supprimer l'original, puis retirer la clé.
        let _ = OpenOptions::new().write(true).open(arrivee).and_then(|f| synchroniser(&f));
        fixer_dossier(arrivee);
        Ok(())
    }
}

impl Drop for Provisoire {
    fn drop(&mut self) {
        if !self.nomme {
            self.fichier = None;
            // Si la clé est partie, il n'y a plus rien à effacer : `nettoyer` s'en charge à son retour.
            let _ = fs::remove_file(&self.chemin);
        }
    }
}

/// Certains volumes, surtout en réseau, refusent la synchronisation complète de macOS mais acceptent l'ordinaire.
fn synchroniser(fichier: &File) -> io::Result<()> {
    let complete = fichier.sync_all();
    #[cfg(target_os = "macos")]
    if complete.is_err() {
        use std::os::fd::AsRawFd;
        // SAFETY : le fichier reste ouvert pendant tout l'appel.
        return if unsafe { libc::fsync(fichier.as_raw_fd()) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    }
    complete
}

/// Windows ne sait pas synchroniser un dossier, et certains systèmes de fichiers non plus : c'est une précaution de plus.
fn fixer_dossier(chemin: &Path) {
    if cfg!(unix) && let Some(dossier) = chemin.parent() {
        let _ = File::open(dossier).and_then(|d| synchroniser(&d));
    }
}

/// Le premier nom libre : « nom.ext », puis « nom (2).ext ». Il est pris aussitôt, vide, pour que rien ne s'y glisse
/// avant que la copie ne le remplace.
fn reserver(dossier: &Path, nom: &str) -> io::Result<PathBuf> {
    let mut numero = 1;
    loop {
        let chemin = dossier.join(numeroter(nom, numero));
        match OpenOptions::new().write(true).create_new(true).open(&chemin) {
            Ok(_) => return Ok(chemin),
            Err(erreur) if erreur.kind() == ErrorKind::AlreadyExists => numero += 1,
            Err(erreur) => return Err(erreur),
        }
    }
}

fn numeroter(nom: &str, numero: usize) -> String {
    let suffixe = if numero < 2 { String::new() } else { format!(" ({numero})") };
    let (tige, extension) = couper_extension(nom);
    let place = NOM_MAX - suffixe.len() - extension.len();
    let tige = if tige.len() > place { tige[..tige.floor_char_boundary(place)].trim_end() } else { tige };
    format!("{tige}{suffixe}{extension}")
}

/// Le nom et son extension, point compris. Une « extension » interminable n'en est pas une.
pub fn couper_extension(nom: &str) -> (&str, &str) {
    match nom.rfind('.') {
        Some(point) if point > 0 && nom.len() - point <= EXTENSION_MAX => nom.split_at(point),
        _ => (nom, ""),
    }
}

/// Ces marques invisibles retournent le texte : « photo[U+202E]gpj.exe » se lirait « photoexe.jpg ».
pub(crate) fn retourne_le_texte(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Un nom que Windows, macOS et Linux acceptent tous, et qui ne peut pas désigner un autre dossier.
fn nom_acceptable(nom: &str) -> String {
    const INTERDITS: &str = "<>:\"/\\|?*";
    let propre: String = nom
        .chars()
        .filter(|c| !retourne_le_texte(*c))
        .map(|c| if c.is_control() || INTERDITS.contains(c) { '_' } else { c })
        .collect();
    let propre = propre.trim_start().trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if propre.is_empty() {
        return "file".into();
    }
    // Windows réserve ces noms, même suivis d'une extension.
    let base = propre.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let port = ["COM", "LPT"].iter().find_map(|p| base.strip_prefix(p)).is_some_and(|n| n.chars().count() == 1 && n.contains(|c| "0123456789¹²³".contains(c)));
    let reserve = port || matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$");
    numeroter(&if reserve { format!("_{propre}") } else { propre.to_owned() }, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIO: usize = MORCEAU;

    struct Banc {
        racine: tempfile::TempDir,
        reserve: Reserve,
    }

    impl Banc {
        fn new() -> Self {
            let racine = tempfile::tempdir().unwrap();
            for dossier in ["ordinateur", "sortie"] {
                fs::create_dir(racine.path().join(dossier)).unwrap();
            }
            let reserve = Reserve::new(racine.path().join(DOSSIER), &[7; 32]);
            Self { racine, reserve }
        }

        fn dossier(&self, nom: &str) -> PathBuf {
            self.racine.path().join(nom)
        }

        fn deposer(&self, nom: &str, contenu: &[u8]) -> Fichier {
            let source = self.dossier("ordinateur").join(nom);
            fs::write(&source, contenu).unwrap();
            self.reserve.deposer(&source, &Suivi::default()).unwrap()
        }

        fn sortir(&self, fichier: &Fichier) -> Result<PathBuf, Erreur> {
            self.reserve.sortir(&fichier.id, &self.dossier("sortie"), &Suivi::default())
        }

        fn chiffre(&self, fichier: &Fichier) -> PathBuf {
            self.reserve.chemin(&fichier.id, CHIFFRE)
        }

        fn noms(&self, dossier: &str) -> Vec<String> {
            let mut noms: Vec<_> = fs::read_dir(self.dossier(dossier)).into_iter().flatten().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            noms.sort();
            noms
        }
    }

    fn contenu(taille: usize) -> Vec<u8> {
        (0..taille).map(|i| (i.wrapping_mul(31) ^ (i >> 11)) as u8).collect()
    }

    #[test]
    fn aller_retour_a_chaque_frontiere() {
        let banc = Banc::new();
        for taille in [0, 1, MIO - 1, MIO, MIO + 1, 2 * MIO, 3 * MIO + 12_345] {
            let original = contenu(taille);
            let fichier = banc.deposer(&format!("essai-{taille}.bin"), &original);
            assert_eq!(fichier.taille, taille as u64);
            assert_eq!(fs::metadata(banc.chiffre(&fichier)).unwrap().len(), longueur_chiffree(taille as u64).unwrap());
            let sorti = banc.sortir(&fichier).unwrap();
            assert_eq!(sorti.file_name().unwrap().to_str().unwrap(), format!("essai-{taille}.bin"));
            assert!(fs::read(&sorti).unwrap() == original, "{taille} octets : le contenu a changé");
            assert!(*banc.reserve.lire(&fichier.id, u64::MAX, &Suivi::default()).unwrap() == original);
            assert!(fs::read(banc.dossier("ordinateur").join(format!("essai-{taille}.bin"))).unwrap() == original, "l'original a été touché");
        }
        let inventaire = banc.reserve.lister().unwrap();
        assert_eq!((inventaire.fichiers.len(), inventaire.illisibles), (7, 0));
        assert!(inventaire.fichiers.iter().all(|f| f.entier));
    }

    #[test]
    fn le_coffre_s_ouvre_avec_le_code_et_survit_a_son_changement() {
        use crate::coffre::{Contenu, Groupe};
        let racine = tempfile::tempdir().unwrap();
        let chemin = racine.path().join("coffre.aparte");
        let identite = || crate::session::nouvelle_identite().unwrap();
        let contenu = |identite| {
            let groupe = Groupe { nom: "Canal".into(), secret: [7; 32], relais: "wss://relais.exemple.fr".into(), inviteur: None };
            Contenu::nouveau("Norman".into(), identite, groupe)
        };
        let mut coffre = Coffre::creer(&chemin, "pluie tambour 42", contenu(identite())).unwrap();
        let source = racine.path().join("papiers.txt");
        fs::write(&source, "à garder").unwrap();
        let fichier = Reserve::ouvrir(&coffre).deposer(&source, &Suivi::default()).unwrap();
        coffre.changer_code("canal portail lumiere").unwrap();
        drop(coffre);

        assert!(Coffre::ouvrir(&chemin, "pluie tambour 42").is_err());
        let reserve = Reserve::ouvrir(&Coffre::ouvrir(&chemin, "canal portail lumiere").unwrap());
        assert_eq!(reserve.lister().unwrap().fichiers, [fichier.clone()]);
        assert_eq!(*reserve.lire(&fichier.id, 100, &Suivi::default()).unwrap(), "à garder".as_bytes());

        let autre = Coffre::creer(&racine.path().join("autre.aparte"), "pluie tambour 42", contenu(identite())).unwrap();
        let autre = Reserve::ouvrir(&autre);
        assert_eq!(autre.lister().unwrap(), Inventaire { fichiers: vec![], illisibles: 1 });
        assert_eq!(autre.sortir(&fichier.id, racine.path(), &Suivi::default()), Err(Erreur::Abime));
    }

    #[test]
    fn chaque_zone_abimee_est_refusee_sans_reste() {
        let banc = Banc::new();
        let fichier = banc.deposer("plan.bin", &contenu(2 * MIO + 500));
        let sain = fs::read(banc.chiffre(&fichier)).unwrap();
        let bloc = MIO + TAILLE_SCEAU;
        let zones = [0, 7, 8, 39, 40, 2000, DEBUT - TAILLE_SCEAU, DEBUT - 1, DEBUT, DEBUT + MIO / 2, DEBUT + MIO, DEBUT + bloc, DEBUT + 2 * bloc, sain.len() - 1];
        for place in zones {
            let mut abime = sain.clone();
            abime[place] ^= 1;
            fs::write(banc.chiffre(&fichier), &abime).unwrap();
            assert_eq!(banc.sortir(&fichier), Err(Erreur::Abime), "octet {place}");
            assert!(banc.reserve.lire(&fichier.id, u64::MAX, &Suivi::default()).is_err(), "octet {place}");
            assert!(banc.noms("sortie").is_empty(), "octet {place} : il reste un morceau");
        }
        fs::write(banc.chiffre(&fichier), &sain).unwrap();
        assert!(banc.sortir(&fichier).is_ok());
    }

    #[test]
    fn morceaux_echanges_coupes_ou_ajoutes() {
        let banc = Banc::new();
        let fichier = banc.deposer("film.bin", &contenu(3 * MIO));
        let sain = fs::read(banc.chiffre(&fichier)).unwrap();
        let bloc = MIO + TAILLE_SCEAU;
        let (debut, corps) = sain.split_at(DEBUT);
        let blocs: Vec<&[u8]> = corps.chunks(bloc).collect();
        let autre = fs::read(banc.chiffre(&banc.deposer("autre.bin", &contenu(3 * MIO)))).unwrap();

        let trafiques = [
            ("échangés", [debut, blocs[1], blocs[0], blocs[2]].concat()),
            ("dernier au milieu", [debut, blocs[0], blocs[2], blocs[1]].concat()),
            ("répété", [debut, blocs[0], blocs[0], blocs[2]].concat()),
            ("ajouté", [&sain[..], blocs[2]].concat()),
            ("octets ajoutés", [&sain[..], &[0; 9]].concat()),
            ("en-tête d'un autre", [&autre[..DEBUT], corps].concat()),
            ("sel d'un autre", [&sain[..8], &autre[8..40], &sain[40..]].concat()),
        ];
        for (cas, octets) in trafiques {
            fs::write(banc.chiffre(&fichier), octets).unwrap();
            assert_eq!(banc.sortir(&fichier), Err(Erreur::Abime), "{cas}");
        }
        let frontieres = [0, 1, 8, 40, DEBUT - TAILLE_SCEAU, DEBUT - 1, DEBUT, DEBUT + 1, DEBUT + MIO, DEBUT + bloc, DEBUT + 2 * bloc, sain.len() - TAILLE_SCEAU, sain.len() - 1];
        for longueur in frontieres {
            fs::write(banc.chiffre(&fichier), &sain[..longueur]).unwrap();
            assert_eq!(banc.sortir(&fichier), Err(Erreur::Abime), "coupé à {longueur}");
        }
        assert!(banc.noms("sortie").is_empty());

        // Même sans le contrôle de longueur, le drapeau « dernier » trahit une coupe nette entre deux morceaux.
        for taille in [MIO, 2 * MIO, 4 * MIO] {
            fs::write(banc.chiffre(&fichier), [&sain[..], blocs[2]].concat()).unwrap();
            let mut ouvert = banc.reserve.ouvrir_fichier(&fichier.id).unwrap();
            (ouvert.entete.taille, ouvert.entier) = (taille as u64, true);
            assert_eq!(ouvert.dechiffrer(&Suivi::default(), |_| Ok(())), Err(Erreur::Abime), "{taille}");
        }
    }

    #[test]
    fn la_liste_survit_aux_intrus() {
        let banc = Banc::new();
        assert_eq!(banc.reserve.lister(), Ok(Inventaire::default()), "pas encore de dossier");
        let sain = banc.deposer("sain.txt", b"ok");
        let coupe = banc.deposer("coupe.bin", &contenu(MIO + 1));
        let casse = banc.deposer("casse.bin", b"casse");
        File::options().write(true).open(banc.chiffre(&coupe)).unwrap().set_len(DEBUT as u64 + 10).unwrap();
        File::options().write(true).open(banc.chiffre(&casse)).unwrap().write_all(b"?").unwrap();
        let coffre = banc.dossier(DOSSIER);
        fs::write(coffre.join("notes.txt"), b"rien").unwrap();
        fs::write(coffre.join(format!("._{}.aparte", "a".repeat(32))), b"macOS").unwrap();
        fs::write(coffre.join(format!("{}.aparte", "+f".repeat(16))), b"faux").unwrap();
        fs::write(coffre.join(format!("{}.aparte", "b".repeat(32))), b"").unwrap();
        fs::create_dir(coffre.join(format!("{}.aparte", "c".repeat(32)))).unwrap();
        let reste = coffre.join(format!("{}.provisoire", "d".repeat(32)));
        fs::write(&reste, b"clef arrachee").unwrap();

        let inventaire = banc.reserve.lister().unwrap();
        assert_eq!(inventaire.illisibles, 2);
        let etats: Vec<_> = inventaire.fichiers.iter().map(|f| (f.nom.as_str(), f.entier)).collect();
        assert_eq!(etats, [("coupe.bin", false), ("sain.txt", true)]);

        banc.reserve.nettoyer();
        assert!(!reste.exists() && coffre.join("notes.txt").exists() && banc.chiffre(&casse).exists());
        banc.reserve.supprimer(&coupe.id).unwrap();
        assert_eq!(banc.reserve.supprimer(&coupe.id), Err(Erreur::Introuvable));
        assert_eq!(banc.reserve.lister().unwrap().fichiers, [sain]);
    }

    #[test]
    fn annuler_ne_laisse_rien() {
        let banc = Banc::new();
        let source = banc.dossier("ordinateur").join("enorme.bin");
        // Un fichier à trous : 512 Mio annoncés, presque rien sur le disque.
        File::create(&source).unwrap().set_len(512 * MIO as u64).unwrap();
        let annuler_en_route = |suivi: &Suivi| {
            while suivi.avancement().0 == 0 {
                std::thread::yield_now();
            }
            suivi.annuler();
        };
        let suivi = Suivi::default();
        suivi.prevoir(u64::MAX);
        let resultat = std::thread::scope(|fils| {
            fils.spawn(|| annuler_en_route(&suivi));
            banc.reserve.deposer(&source, &suivi)
        });
        assert_eq!(resultat, Err(Erreur::Annule));
        assert!(banc.noms(DOSSIER).is_empty(), "{:?}", banc.noms(DOSSIER));

        let fichier = banc.deposer("moyen.bin", &contenu(40 * MIO));
        let suivi = Suivi::default();
        suivi.prevoir(u64::MAX);
        let resultat = std::thread::scope(|fils| {
            fils.spawn(|| annuler_en_route(&suivi));
            banc.reserve.sortir(&fichier.id, &banc.dossier("sortie"), &suivi)
        });
        assert_eq!(resultat, Err(Erreur::Annule));
        assert!(banc.noms("sortie").is_empty(), "{:?}", banc.noms("sortie"));
    }

    #[test]
    fn fermer_l_appli_attend_le_menage() {
        let banc = Banc::new();
        let source = banc.dossier("ordinateur").join("enorme.bin");
        File::create(&source).unwrap().set_len(512 * MIO as u64).unwrap();
        let (travaux, suivi) = (Travaux::default(), Arc::new(Suivi::default()));
        suivi.prevoir(u64::MAX);
        let reserve = banc.reserve.clone();
        travaux.lancer(&suivi, move |suivi| assert_eq!(reserve.deposer(&source, suivi), Err(Erreur::Annule)));
        while suivi.avancement().0 == 0 {
            std::thread::yield_now();
        }
        assert_eq!(banc.noms(DOSSIER).len(), 1);
        travaux.arreter(Duration::from_secs(10));
        assert!(banc.noms(DOSSIER).is_empty());
    }

    #[test]
    fn noms_hostiles() {
        for (donne, attendu) in [
            ("../../x", ".._.._x"),
            ("..\\..\\x.txt", ".._.._x.txt"),
            ("/etc/passwd", "_etc_passwd"),
            ("a:b", "a_b"),
            ("CON", "_CON"),
            ("con.txt", "_con.txt"),
            ("Nul .tar.gz", "_Nul .tar.gz"),
            ("COM1.log", "_COM1.log"),
            ("lpt²", "_lpt²"),
            ("COM10.log", "COM10.log"),
            ("console.txt", "console.txt"),
            ("..", "file"),
            (".", "file"),
            ("", "file"),
            ("   ", "file"),
            ("fin. . .", "fin"),
            ("question ?*.txt", "question __.txt"),
            ("ligne\nretour\0.txt", "ligne_retour_.txt"),
            ("photo\u{202E}gpj.exe", "photogpj.exe"),
            (".gitignore", ".gitignore"),
            ("été à l'écluse 🌊👩‍🚀.jpg", "été à l'écluse 🌊👩‍🚀.jpg"),
        ] {
            assert_eq!(nom_acceptable(donne), attendu, "{donne:?}");
        }
        for long in ["é".repeat(400) + ".jpeg", "🌊".repeat(300), "a".repeat(300) + "." + &"b".repeat(300)] {
            let nom = nom_acceptable(&long);
            assert!(nom.len() <= NOM_MAX && nom.len() > NOM_MAX - 8, "{} octets", nom.len());
            assert!(numeroter(&nom, 1234).len() <= NOM_MAX && numeroter(&nom, 1234).contains(" (1234)"));
        }
        assert!(nom_acceptable(&("é".repeat(400) + ".jpeg")).ends_with("é.jpeg"));
    }

    #[test]
    fn un_nom_hostile_reste_dans_le_dossier_et_n_ecrase_rien() {
        let banc = Banc::new();
        fs::write(banc.dossier("sortie").join("rapport.pdf"), b"deja la").unwrap();
        let fichier = banc.deposer("rapport.pdf", b"le mien");
        for attendu in ["rapport (2).pdf", "rapport (3).pdf"] {
            let sorti = banc.sortir(&fichier).unwrap();
            assert_eq!(sorti, banc.dossier("sortie").join(attendu));
            assert_eq!(fs::read(sorti).unwrap(), b"le mien");
        }
        assert_eq!(fs::read(banc.dossier("sortie").join("rapport.pdf")).unwrap(), b"deja la");
        assert_eq!(banc.noms("sortie"), ["rapport (2).pdf", "rapport (3).pdf", "rapport.pdf"]);

        #[cfg(unix)]
        for nom in ["a:b", "CON", "..\\..\\x", "fin..."] {
            let sorti = banc.sortir(&banc.deposer(nom, b"x")).unwrap();
            assert_eq!(sorti.parent().unwrap(), banc.dossier("sortie"));
            assert_eq!(sorti.file_name().unwrap().to_str().unwrap(), nom_acceptable(nom));
        }
    }

    #[test]
    fn rien_en_clair_sur_la_cle() {
        let banc = Banc::new();
        let secret = "le portail côté canal est ouvert".repeat(40);
        let fichier = banc.deposer("Plan du braquage.docx", secret.as_bytes());
        let jumeau = banc.deposer("Plan du braquage.docx", secret.as_bytes());
        let noms = banc.noms(DOSSIER);
        assert_eq!(noms.len(), 2);
        assert!(noms.iter().all(|n| n.len() == 39 && n.ends_with(".aparte")), "{noms:?}");
        let octets = fs::read(banc.chiffre(&fichier)).unwrap();
        for trace in [&b"Plan"[..], b"docx", b"braquage", b"portail", b"canal", b"taille", b"nom"] {
            assert!(!octets.windows(trace.len()).any(|f| f == trace), "{} est lisible", String::from_utf8_lossy(trace));
        }
        let autres = fs::read(banc.chiffre(&jumeau)).unwrap();
        assert!(octets[8..].chunks(16).zip(autres[8..].chunks(16)).all(|(a, b)| a != b), "deux dépôts identiques se ressemblent");
    }

    #[test]
    fn refus_expliques() {
        let banc = Banc::new();
        let ordinateur = banc.dossier("ordinateur");
        let deposer = |chemin: &Path| banc.reserve.deposer(chemin, &Suivi::default());
        assert_eq!(deposer(&ordinateur), Err(Erreur::Dossier));
        assert_eq!(deposer(&ordinateur.join("absent")), Err(Erreur::Introuvable));
        fs::write(ordinateur.join("jeu.lnk"), b"L").unwrap();
        assert_eq!(deposer(&ordinateur.join("jeu.lnk")), Err(Erreur::PasOrdinaire));
        let fichier = banc.deposer("vrai.txt", b"vrai");
        assert_eq!(banc.reserve.lire(&fichier.id, 3, &Suivi::default()), Err(Erreur::TropLourd));
        assert_eq!(banc.reserve.sortir(&fichier.id, &ordinateur.join("absent"), &Suivi::default()), Err(Erreur::DossierRefuse));
        assert_eq!(traduire(Erreur::CleEnLectureSeule)(ErrorKind::StorageFull.into()), Erreur::Place);
        assert_eq!(traduire(Erreur::CleEnLectureSeule)(ErrorKind::ReadOnlyFilesystem.into()), Erreur::CleEnLectureSeule);

        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            symlink(ordinateur.join("vrai.txt"), ordinateur.join("lien.txt")).unwrap();
            assert_eq!(deposer(&ordinateur.join("lien.txt")), Err(Erreur::PasOrdinaire));
            let tube = std::ffi::CString::new(ordinateur.join("tube").to_str().unwrap()).unwrap();
            // SAFETY : le chemin est une chaîne valide terminée par un zéro.
            assert_eq!(unsafe { libc::mkfifo(tube.as_ptr(), 0o600) }, 0);
            assert_eq!(deposer(&ordinateur.join("tube")), Err(Erreur::PasOrdinaire));
            assert_eq!(deposer(Path::new("/dev/null")), Err(Erreur::PasOrdinaire));

            let droits = |chemin: &Path, mode| fs::set_permissions(chemin, fs::Permissions::from_mode(mode)).unwrap();
            droits(&ordinateur.join("vrai.txt"), 0o000);
            assert_eq!(deposer(&ordinateur.join("vrai.txt")), Err(Erreur::LectureRefusee));
            droits(&ordinateur.join("vrai.txt"), 0o600);
            droits(&banc.dossier(DOSSIER), 0o500);
            assert_eq!(deposer(&ordinateur.join("vrai.txt")), Err(Erreur::CleEnLectureSeule));
            droits(&banc.dossier(DOSSIER), 0o700);
            droits(&banc.dossier("sortie"), 0o500);
            assert_eq!(banc.sortir(&fichier), Err(Erreur::DossierRefuse));
            droits(&banc.dossier("sortie"), 0o700);
        }
        assert_eq!(banc.noms(DOSSIER).len(), 1, "un refus a laissé un reste");
    }

    fn image() -> Vignette {
        Vignette { corps: Corps::Onde(vec![9; vignette::NIVEAUX]), detail: Some("0:03".into()) }
    }

    #[test]
    fn un_apercu_vide_est_reessaye_ailleurs_et_apres_une_mise_a_jour() {
        let banc = Banc::new();
        let id = banc.deposer("film.mov", b"peu importe").id;
        assert_eq!(banc.reserve.vignette(&id), None, "sans exécutable indiqué, rien n'est rangé");
        assert_eq!(banc.reserve.rattraper_vignette(&id, &Suivi::default()), Ok(Vignette::RIEN));
        assert_eq!(banc.reserve.vignette(&id), None);

        let autre_systeme = TOUS_LES_SYSTEMES ^ SYSTEME;
        for (essais, attendu) in [(SYSTEME, Some(Vignette::RIEN)), (TOUS_LES_SYSTEMES, Some(Vignette::RIEN)), (autre_systeme, None), (0, None)] {
            banc.reserve.ranger_vignette(&id, &Vignette::RIEN, essais).unwrap();
            assert_eq!(banc.reserve.vignette(&id), attendu, "essais {essais:#b}");
        }
        banc.reserve.ranger_vignette(&id, &image(), autre_systeme).unwrap();
        assert_eq!(banc.reserve.vignette(&id), Some(image()), "un aperçu réussi vaut partout");
    }

    #[test]
    fn la_taille_d_un_apercu_ne_dit_rien() {
        let banc = Banc::new();
        banc.deposer("a", b"a");
        let taille = |vignette: &Vignette| {
            banc.reserve.ranger_vignette(&[1; 16], vignette, SYSTEME).unwrap();
            assert_eq!(banc.reserve.vignette(&[1; 16]).as_ref(), Some(vignette));
            fs::metadata(banc.reserve.chemin(&[1; 16], VIGNETTE)).unwrap().len()
        };
        let petite = taille(&Vignette::RIEN);
        assert_eq!(taille(&image()), petite);
        assert_eq!(taille(&Vignette { corps: Corps::Texte("mot ".repeat(499) + "fin"), detail: None }), petite);
        assert_eq!(petite, (DEBUT_VIGNETTE + PALIER_VIGNETTE + TAILLE_SCEAU) as u64);
    }
}
