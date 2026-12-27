//! Escales : devant quels ports un navire mouille, et où (D-03, A-15).
//!
//! Un navire s'arrête devant le port, aussi près que la profondeur et sa longueur le permettent, et le port fait le
//! reste. Au-delà de la portée du port (le type de lieu, [`Escale`]), il n'y est pas : un port trop peu profond pour lui
//! ne le reçoit pas.
//!
//! Assez court pour ses quais, et la marée assez haute pour son tirant d'eau, il y est **à quai** : tout le débit du port
//! est pour lui. Sinon, il reste au mouillage, et les chalands du port n'en font qu'une part
//! ([`beta1_common::catalogue::Bassin`]).

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{Acces, Escale, TypeNavire};
use beta1_common::geo::Pos;
use beta1_common::marees::Arguments;

use super::Carte;
use super::route::{Gabarit, mouillage};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::lieux::Tenue;
use crate::meteo::Horloge;
use crate::navires::ECART_MOUILLAGE;
use crate::tiles::Donnees;

/// Les ports, leurs escales, et qui les tient.
#[derive(SystemParam)]
pub struct Escales<'w> {
    catalogue: Res<'w, Catalogue>,
    carte: Res<'w, Carte>,
    /// Qui tient les lieux.
    pub tenue: Tenue<'w>,
    maree: Maree<'w>,
}

/// La marée, à cette heure.
#[derive(SystemParam)]
pub struct Maree<'w> {
    tick: Res<'w, Tick>,
    horloge: Res<'w, Horloge>,
    donnees: Res<'w, Donnees>,
}

impl Maree<'_> {
    /// Hauteur d'eau au-dessus de la plus basse mer (m) sur la côte la plus proche de `p` ; 0 loin de la mer, ou sans
    /// marées dans la publication.
    fn eau(&self, p: Pos) -> f32 {
        let marees = self.donnees.0.as_deref().and_then(|x| x.marees.as_ref());
        let cote = marees.and_then(|m| Some((m, m.cote(p)?)));
        cote.map_or(0.0, |(m, c)| m.eau(c, &Arguments::new(self.horloge.heure(self.tick.0))) as f32)
    }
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

    /// Le port tenu où est un navire arrêté en `p`, et où est ce port.
    pub fn port_tenu(&self, p: Pos) -> Option<(u32, Pos)> {
        self.ports().find(|&(k, _)| self.y_est(k, p) && self.tenue.tenu(k))
    }

    /// Où se met dans ce port, à cette heure, un navire de type `t`.
    pub fn acces(&self, port: u32, t: &TypeNavire) -> Option<Acces> {
        let (ou, e) = self.escale(port)?;
        // On ne regarde la marée que pour qui l'attend.
        Some(match e.acces(t, 0.0) {
            Acces::TropProfond => e.acces(t, self.maree.eau(ou)),
            autre => autre,
        })
    }

    /// Part du débit et des passages de ce port qu'y trouve, à cette heure, un navire de type `t`.
    pub fn part(&self, port: u32, t: &TypeNavire) -> f32 {
        self.escale(port).zip(self.acces(port, t)).map_or(0.0, |((_, e), acces)| e.part(acces))
    }

    /// Fret qu'y manipulent, à cette heure, les dockers et les chalands pour un navire de type `t` (kg/s).
    pub fn debit(&self, port: u32, t: &TypeNavire) -> f32 {
        self.escale(port).map_or(0.0, |(_, e)| e.debit) * self.part(port, t)
    }

    /// Mouillage le plus proche de ce port pour un navire de type `t`, à l'écart de ceux qui sont déjà `pris` ;
    /// `None` : aucun à portée du port.
    pub fn mouillage(&self, port: u32, t: &TypeNavire, pris: &[Pos]) -> Option<Pos> {
        let (ou, e) = self.escale(port)?;
        let ecart = f64::from(t.longueur * ECART_MOUILLAGE);
        mouillage(&self.carte.0, Gabarit::de(t), ou, pris, ecart).filter(|m| m.distance(ou) <= e.portee)
    }
}
