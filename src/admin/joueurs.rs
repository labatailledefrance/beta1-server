//! L'état de la partie et ses joueurs : qui est là, qui est exclu, qui tient quel régiment, ce que l'administrateur dit à
//! tous.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bevy::log::info;
use serde::Deserialize;
use serde_json::{Value, json};

use beta1_common::protocol::TICKS_PER_SECOND;

use super::Administration;
use crate::reseau::verrous::VerrouPris;
use crate::sauvegarde::version_serveur;
use crate::telemetrie::{JAUGES, maintenant_s};

/// Durée d'une exclusion au plus (min) : une semaine.
const EXCLUSION_MAX: u32 = 7 * 24 * 60;

/// Exclure le joueur d'une connexion.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Exclure {
    connexion: u64,
    /// 0 : jusqu'au redémarrage.
    #[serde(default = "dix_minutes")]
    minutes: u32,
}

fn dix_minutes() -> u32 {
    10
}

/// Lever une exclusion.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lever {
    numero: u32,
}

/// Libérer un régiment sous contrôle exclusif.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Liberer {
    regiment: u32,
}

/// Parler à tous.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Annonce {
    texte: String,
}

impl Administration {
    /// L'état de la partie, relu par la page toutes les deux secondes.
    pub(super) fn etat(&self) -> Value {
        let s = &self.shared;
        let instantane = JAUGES.instantane_dernier.load(Ordering::Relaxed);
        json!({
            "version": version_serveur(),
            "tick": s.tick(),
            "duree_s": s.tick() / u64::from(TICKS_PER_SECOND),
            "cadence": s.cadence(),
            "joueurs_max": s.joueurs_max,
            "instantane_age_s": (instantane > 0).then(|| maintenant_s().saturating_sub(instantane)),
            "joueurs": s.connectes(),
            "exclusions": s.exclus(),
            "regiments": self.regiments(),
        })
    }

    /// Les régiments sous contrôle exclusif.
    fn regiments(&self) -> Vec<Value> {
        let vue = |v: VerrouPris| {
            let nom = self.regiment(v.regiment);
            json!({ "numero": v.regiment, "nom": nom, "auteur": v.auteur, "reste_s": v.reste.as_secs() })
        };
        self.shared.verrous.liste().into_iter().map(vue).collect()
    }

    /// Nom du régiment dont la formation porte le numéro `n`.
    fn regiment(&self, n: u32) -> String {
        let nom = self.shared.regiment(n).and_then(|r| self.noms.regiment(r));
        nom.map_or_else(|| format!("Formation {n}"), str::to_owned)
    }

    pub(super) fn liberer(&self, x: &Liberer) -> Result<Value, String> {
        if !self.shared.verrous.liberer(x.regiment) {
            return Err("Ce régiment est déjà libre.".into());
        }
        let nom = self.regiment(x.regiment);
        info!("administrateur : {nom} n'est plus sous contrôle exclusif");
        Ok(json!({ "fait": format!("{nom} est libre.") }))
    }

    pub(super) fn exclure(&self, x: &Exclure) -> Result<Value, String> {
        if x.minutes > EXCLUSION_MAX {
            return Err(format!("Au plus {EXCLUSION_MAX} minutes."));
        }
        let duree = (x.minutes > 0).then(|| Duration::from_secs(u64::from(x.minutes) * 60));
        let (joueur, connexions) = self.shared.exclure(x.connexion, duree).ok_or("Ce joueur est déjà parti.")?;
        let fin = duree.map_or("jusqu'au redémarrage".to_owned(), |_| format!("pour {} min", x.minutes));
        info!(joueur, connexions, "administrateur : joueur exclu {fin}");
        Ok(json!({ "fait": format!("Joueur exclu {fin}.") }))
    }

    pub(super) fn lever(&self, x: &Lever) -> Result<Value, String> {
        let joueur = self.shared.lever(x.numero).ok_or("Cette exclusion est déjà finie.")?;
        info!(joueur, "administrateur : exclusion levée");
        Ok(json!({ "fait": "Exclusion levée." }))
    }

    pub(super) fn annoncer(&self, x: &Annonce) -> Result<Value, String> {
        let texte = self.shared.annoncer(&x.texte).ok_or("Le message est vide.")?;
        info!("administrateur, à tous : {texte}");
        Ok(json!({ "fait": "Annonce envoyée." }))
    }
}
