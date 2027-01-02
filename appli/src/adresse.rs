//! L'adresse d'un membre, écrite comme une adresse Bitcoin récente (bech32m) : un condensé de sa clé publique,
//! suivi de six caractères de contrôle qui repèrent une faute de frappe.
//! Elle est publique. La poignée de main prouve que celui qui la présente possède la clé privée qui va avec.

use std::fmt;

use bech32::primitives::decode::CheckedHrpstring;
use bech32::{Bech32m, Hrp};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const PREFIXE: Hrp = Hrp::parse_unchecked("aparte");
const DOMAINE: &[u8] = b"aparte/adresse";
pub const TAILLE_ADRESSE: usize = 20;
/// Longueur de « aparte1 ».
const DEBUT: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Adresse(pub [u8; TAILLE_ADRESSE]);

impl Adresse {
    pub fn de_cle(cle_publique: &[u8; 32]) -> Self {
        let condense = Sha256::new().chain_update(DOMAINE).chain_update(cle_publique).finalize();
        Self(condense[..TAILLE_ADRESSE].try_into().expect("un SHA-256 fait 32 octets"))
    }

    pub fn lire(texte: &str) -> Result<Self, &'static str> {
        // L'adresse s'affiche par groupes de quatre : on accepte qu'elle revienne avec ses espaces.
        let texte: String = texte.split_whitespace().collect();
        if texte.is_empty() {
            return Err("Paste the address they gave you first.");
        }
        let lue = CheckedHrpstring::new::<Bech32m>(&texte).map_err(|_| "This address is incomplete or has a typo.")?;
        if lue.hrp() != PREFIXE {
            return Err("That's not an aparte address, those start with aparte1.");
        }
        let octets: Vec<u8> = lue.byte_iter().collect();
        octets.try_into().map(Self).map_err(|_| "This address is incomplete or has a typo.")
    }

    /// Le préfixe, puis des groupes de quatre, comme on les lit à voix haute.
    pub fn groupes(&self) -> Vec<String> {
        let entiere = self.to_string();
        let (prefixe, suite) = entiere.split_at(DEBUT);
        std::iter::once(prefixe).chain((0..suite.len()).step_by(4).map(|i| &suite[i..suite.len().min(i + 4)])).map(str::to_owned).collect()
    }

    /// Pour quelqu'un dont on ne connaît encore que l'adresse.
    pub fn en_guise_de_nom(&self) -> String {
        let texte = self.to_string();
        format!("{}…{}", &texte[..DEBUT], &texte[texte.len() - 4..])
    }

    /// Le début et la fin, pour s'y retrouver dans une liste. Trop court pour servir de preuve.
    pub fn courte(&self) -> String {
        let entiere = self.to_string();
        format!("{}…{}", &entiere[..DEBUT + 4], &entiere[entiere.len() - 4..])
    }
}

impl fmt::Display for Adresse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        bech32::encode_lower_to_fmt::<Bech32m, _>(f, PREFIXE, &self.0).map_err(|_| fmt::Error)
    }
}
