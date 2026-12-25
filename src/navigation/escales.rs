//! Escales : devant quels ports un navire mouille, et où (D-03, A-15).
//!
//! Un navire ne vient pas à quai : il mouille devant le port, aussi près que la profondeur et sa longueur le
//! permettent, et le port fait le reste. Au-delà de la portée du port (le type de lieu, [`Escale`]), il n'y est
//! pas : un port trop peu profond pour lui ne le reçoit pas.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{Escale, TypeNavire};
use beta1_common::geo::Pos;

use super::Carte;
use super::route::{Gabarit, mouillage};
use crate::catalogue::Catalogue;
use crate::lieux::Tenue;
use crate::navires::ECART_MOUILLAGE;

/// Les ports, leurs escales, et qui les tient.
#[derive(SystemParam)]
pub struct Escales<'w> {
    catalogue: Res<'w, Catalogue>,
    carte: Res<'w, Carte>,
    /// Qui tient les lieux.
    pub tenue: Tenue<'w>,
}

impl Escales<'_> {
    /// Tous les ports, gares exceptées : indice du lieu ([`crate::lieux::Lieux`]), et où il est.
    pub fn ports(&self) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let lieux = &self.tenue.lieux;
        let ports = lieux.types(&self.catalogue).filter(|(_, t)| t.escale.is_some_and(|e| !e.rail));
        ports.filter_map(|(k, _)| Some((k, lieux.position(k)?)))
    }

    /// Où est ce port, et son escale ; `None` : ce lieu n'est pas un port.
    pub fn escale(&self, port: u32) -> Option<(Pos, Escale)> {
        let lieux = &self.tenue.lieux;
        let escale = lieux.genre(&self.catalogue, port)?.escale.filter(|e| !e.rail)?;
        Some((lieux.position(port)?, escale))
    }

    /// Un navire arrêté en `p` est à ce port.
    pub fn y_est(&self, port: u32, p: Pos) -> bool {
        self.escale(port).is_some_and(|(ou, e)| p.distance(ou) <= e.portee)
    }

    /// Mouillage le plus proche de ce port pour un navire de type `t`, à l'écart de ceux qui sont déjà `pris` ;
    /// `None` : aucun à portée du port.
    pub fn mouillage(&self, port: u32, t: &TypeNavire, pris: &[Pos]) -> Option<Pos> {
        let (ou, e) = self.escale(port)?;
        let ecart = f64::from(t.longueur * ECART_MOUILLAGE);
        mouillage(&self.carte.0, Gabarit::de(t), ou, pris, ecart).filter(|m| m.distance(ou) <= e.portee)
    }
}
