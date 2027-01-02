//! La vraie forme d'un son : 96 niveaux et la durée.

use std::time::{Duration, Instant};

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::Time;

use super::{Corps, Matiere, NIVEAUX, Vignette, duree, extension};

/// Au-delà, le son est écouté par sauts : décoder une heure entière prendrait plusieurs secondes.
const TOUT_ECOUTER: f64 = 90.0;
/// Ce qui est écouté à chaque saut, en secondes.
const ECOUTE: f64 = 0.12;
const PAQUETS_PAR_SAUT: usize = 16;
/// Un son sans durée connue, ou un support très lent : l'aperçu se contente de ce qui a été entendu.
const PATIENCE: Duration = Duration::from_secs(2);
const TRANCHES_PAR_SECONDE: u32 = 50;

pub fn onde(nom: &str, matiere: &Matiere) -> Option<Vignette> {
    let flux = MediaSourceStream::new(matiere.source()?, Default::default());
    let mut indice = Hint::new();
    indice.with_extension(&extension(nom));
    let mut lecture = symphonia::default::get_probe().probe(&indice, flux, FormatOptions::default(), MetadataOptions::default()).ok()?;
    let piste = lecture.default_track(TrackType::Audio)?.clone();
    let annoncee = duree_annoncee(lecture.as_ref(), &piste);
    let Some(oreille) = Oreille::new(&piste) else {
        return Some(Vignette { corps: Corps::Rien, detail: duree(annoncee?) });
    };
    let (niveaux, entendue) = match annoncee.filter(|d| *d > TOUT_ECOUTER) {
        Some(annoncee) => (par_sauts(lecture.as_mut(), oreille, annoncee), None),
        None => d_un_trait(lecture.as_mut(), oreille),
    };
    let corps = normaliser(&niveaux).map_or(Corps::Rien, Corps::Onde);
    Some(Vignette { corps, detail: entendue.or(annoncee).and_then(duree) })
}

fn duree_annoncee(lecture: &dyn FormatReader, piste: &Track) -> Option<f64> {
    let media = lecture.media_info();
    let de_la_piste = piste.time_base.zip(piste.duration);
    de_la_piste.or(media.time_base.zip(media.duration)).and_then(|(base, longueur)| base.calc_duration(longueur)).map(|d| d.as_secs_f64()).filter(|d| *d > 0.0)
}

struct Oreille {
    decodeur: Box<dyn AudioDecoder>,
    piste: u32,
    echantillons: Vec<f32>,
}

/// Le carré moyen d'un passage, à mesure qu'il est entendu.
#[derive(Clone, Copy, Default)]
struct Energie {
    somme: f64,
    nombre: f64,
}

impl Energie {
    fn ajouter(&mut self, echantillons: &[f32]) {
        self.somme += echantillons.iter().filter(|e| e.is_finite()).map(|e| f64::from(*e) * f64::from(*e)).sum::<f64>();
        self.nombre += echantillons.len() as f64;
    }

    fn niveau(self) -> f64 {
        if self.nombre > 0.0 { (self.somme / self.nombre).sqrt() } else { 0.0 }
    }
}

enum Ecoute {
    /// Images entendues, à tant par seconde.
    Entendu(usize, u32),
    /// Un paquet d'une autre piste, ou abîmé.
    Rien,
    Fini,
}

impl Oreille {
    fn new(piste: &Track) -> Option<Self> {
        let decodeur = symphonia::default::get_codecs().make_audio_decoder(piste.codec_params.as_ref()?.audio()?, &AudioDecoderOptions::default()).ok()?;
        Some(Self { decodeur, piste: piste.id, echantillons: Vec::new() })
    }

    fn ecouter(&mut self, lecture: &mut dyn FormatReader) -> Ecoute {
        let paquet = match lecture.next_packet() {
            Ok(Some(paquet)) if paquet.track_id == self.piste => paquet,
            Ok(Some(_)) => return Ecoute::Rien,
            _ => return Ecoute::Fini,
        };
        match self.decodeur.decode(&paquet) {
            Ok(son) => {
                son.copy_to_vec_interleaved(&mut self.echantillons);
                if son.frames() == 0 { Ecoute::Rien } else { Ecoute::Entendu(son.frames(), son.spec().rate()) }
            }
            Err(Error::DecodeError(_) | Error::IoError(_)) => Ecoute::Rien,
            Err(_) => Ecoute::Fini,
        }
    }
}

fn par_sauts(lecture: &mut dyn FormatReader, mut oreille: Oreille, annoncee: f64) -> Vec<f64> {
    let limite = Instant::now() + PATIENCE;
    let mut niveaux = vec![0.0; NIVEAUX];
    for (i, niveau) in niveaux.iter_mut().enumerate() {
        let Some(time) = Time::try_from_secs_f64(annoncee * (i as f64 + 0.5) / NIVEAUX as f64) else { break };
        // Un saut refusé, souvent tout à la fin, laisse un silence.
        if lecture.seek(SeekMode::Coarse, SeekTo::Time { time, track_id: Some(oreille.piste) }).is_err() {
            continue;
        }
        oreille.decodeur.reset();
        *niveau = ecouter_un_peu(lecture, &mut oreille);
        if Instant::now() > limite {
            break;
        }
    }
    niveaux
}

fn ecouter_un_peu(lecture: &mut dyn FormatReader, oreille: &mut Oreille) -> f64 {
    // Juste après un saut, un son compressé commence de travers : chaque paquet s'appuie sur celui d'avant.
    let (mut premier, mut energie, mut entendu) = (None, Energie::default(), 0.0);
    for _ in 0..PAQUETS_PAR_SAUT {
        match oreille.ecouter(lecture) {
            Ecoute::Entendu(images, rythme) => {
                energie.ajouter(&oreille.echantillons);
                if premier.is_none() {
                    premier = Some(std::mem::take(&mut energie));
                    continue;
                }
                entendu += images as f64 / f64::from(rythme.max(1));
            }
            Ecoute::Rien => {}
            Ecoute::Fini => break,
        }
        if entendu >= ECOUTE {
            break;
        }
    }
    if energie.nombre > 0.0 { energie } else { premier.unwrap_or_default() }.niveau()
}

/// Renvoie aussi la durée exacte si le son a été entendu jusqu'au bout.
fn d_un_trait(lecture: &mut dyn FormatReader, mut oreille: Oreille) -> (Vec<f64>, Option<f64>) {
    let limite = Instant::now() + PATIENCE;
    let (mut tranches, mut tranche) = (Vec::new(), Energie::default());
    let mut total = 0.0;
    loop {
        match oreille.ecouter(lecture) {
            Ecoute::Entendu(images, rythme) => {
                let voies = (oreille.echantillons.len() / images).max(1);
                let pas = (rythme / TRANCHES_PAR_SECONDE).max(1) as usize * voies;
                for morceau in oreille.echantillons.chunks(pas) {
                    tranche.ajouter(morceau);
                    if tranche.nombre >= pas as f64 {
                        tranches.push(std::mem::take(&mut tranche).niveau());
                    }
                }
                total += images as f64 / f64::from(rythme.max(1));
            }
            Ecoute::Rien => {}
            Ecoute::Fini => break,
        }
        if Instant::now() > limite {
            return (tranches, None);
        }
    }
    if tranches.is_empty() && tranche.nombre > 0.0 {
        tranches.push(tranche.niveau());
    }
    (tranches, Some(total).filter(|t| *t > 0.0))
}

/// Ramène à 96 niveaux, le plus fort à 255. `None` si rien n'a été entendu.
fn normaliser(tranches: &[f64]) -> Option<Vec<u8>> {
    let place = |i: usize| i * tranches.len() / NIVEAUX;
    let niveaux: Vec<f64> = (0..NIVEAUX)
        .filter_map(|i| tranches.get(place(i)..place(i + 1).max(place(i) + 1)))
        .map(|groupe| (groupe.iter().map(|n| n * n).sum::<f64>() / groupe.len() as f64).sqrt())
        .collect();
    let sommet = niveaux.iter().copied().fold(0.0, f64::max);
    (niveaux.len() == NIVEAUX).then(|| niveaux.iter().map(|n| if sommet > 1e-6 { (n / sommet * 255.0).round() as u8 } else { 0 }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niveaux_ramenes_a_96() {
        assert_eq!(normaliser(&[]), None);
        assert_eq!(normaliser(&[0.3]), Some(vec![255; NIVEAUX]));
        assert_eq!(normaliser(&[0.0; 1000]), Some(vec![0; NIVEAUX]));
        let montee: Vec<f64> = (0..5000).map(f64::from).collect();
        let niveaux = normaliser(&montee).unwrap();
        assert!(niveaux.is_sorted() && niveaux[0] < 3 && niveaux[95] == 255);
        let deux = normaliser(&[1.0, 0.5]).unwrap();
        assert!(deux[..48].iter().all(|n| *n == 255) && deux[48..].iter().all(|n| *n == 128));
    }
}
