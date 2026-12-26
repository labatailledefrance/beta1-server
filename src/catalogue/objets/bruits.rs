//! Ce qu'on entend et ce qu'on voit d'un objet, hors du hash d'état (E-02) : les sons d'une arme, d'une munition ou d'un
//! aéronef, le signe d'un fantassin sur la carte. Un son est un fichier de `sons/`, déclaré dans l'`assets.toml` d'un mod.
//! Sans eux, le client prend ceux de la famille : fusil, mitrailleuse, canon, rotor, réacteur ; infanterie.

use beta1_common::affichage::signes::Signe;
use schemars::JsonSchema;
use serde::Deserialize;

/// Sons d'une arme : `sons = { tir = "…", loin = "…" }`.
#[derive(Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SonsArme {
    /// Un coup, ou une rafale.
    #[serde(default)]
    pub tir: Option<String>,
    /// Le même, de loin.
    #[serde(default)]
    pub loin: Option<String>,
}

/// Sons d'une munition : `sons = { depart = "…", arrivee = "…" }`. Son explosion s'entend selon son souffle.
#[derive(Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SonsBombe {
    /// Elle part d'un aéronef.
    #[serde(default)]
    pub depart: Option<String>,
    /// Ses dernières secondes de vol.
    #[serde(default)]
    pub arrivee: Option<String>,
}

/// Sons d'un aéronef : `sons = { vol = "…", montee = "…" }`.
#[derive(Deserialize, JsonSchema, Debug, Clone, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SonsAeronef {
    /// Ses moteurs, en vol.
    #[serde(default)]
    pub vol: Option<String>,
    /// Ses moteurs à pleine puissance, quand il monte.
    #[serde(default)]
    pub montee: Option<String>,
}

/// Signe d'un fantassin dans son cadre, sur la carte.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SigneUnite {
    /// Chef : une barre de commandement.
    Chef,
    /// Il sert une arme collective : une flèche.
    Mitrailleur,
}

impl SigneUnite {
    /// Le signe de l'affichage.
    pub fn compiler(self) -> Signe {
        match self {
            SigneUnite::Chef => Signe::Chef,
            SigneUnite::Mitrailleur => Signe::Mitrailleur,
        }
    }
}
