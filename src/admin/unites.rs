//! Les unités : restaurer un état de tous les soldats à la fois.

use bevy::log::info;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Administration;
use crate::sante::{EtatRestaure, Restauration};

/// Restaurer un état.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Restaurer {
    etat: EtatRestaure,
}

impl Administration {
    /// Demande une restauration : elle se fait au tick suivant.
    pub(super) fn restaurer(&self, x: &Restaurer) -> Result<Value, String> {
        self.restaurations.try_send(Restauration(x.etat)).map_err(|_| "Trop de demandes à la fois. Réessayez.")?;
        info!("administrateur : restaurer {:?} de toutes les unités", x.etat);
        Ok(json!({ "fait": "Toutes les unités sont restaurées." }))
    }
}
