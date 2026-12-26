//! Zones de travail des chantiers (CONSTRUCTIONS.md, « Une pose, une zone ») : une ligne ou un
//! plan part en plusieurs ordres, mais ses bâtisseurs et ses camions travaillent dans **une seule
//! zone**, qui couvre toute la pose. Chaque chantier la retient ([`Construction::pose`]) : un
//! ordre donné ensuite sur l'un d'eux la reprend.

use bevy::prelude::Query;

use beta1_common::catalogue::{IdConstruction, IdUnite};
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, ElementPose, ZonePose};

use super::{Construction, Emprise, RAYON_ZONE};
use crate::catalogue::Catalogue;

/// Écart (m) sous lequel un point est le centre d'une zone : une formation garde l'ordre de bâtir
/// une pose par le centre de sa zone.
const AU_CENTRE: f32 = 0.1;

/// Zone d'un ordre `Construire` : celle qu'il donne ; si elle ne couvre pas ses éléments, la leur.
pub fn de_la_pose(elements: &[ElementPose], zone: ZonePose) -> ZonePose {
    if zone.couvre(elements) { zone } else { ZonePose::de(elements).unwrap_or(zone) }
}

/// Zone (centre, rayon) d'un ordre donné en `point` : celle de la pose dont un élément y est, ou
/// dont c'est le centre ; sinon [`RAYON_ZONE`] autour du point.
fn autour<'a>(point: Pos, catalogue: &Catalogue, constructions: impl Iterator<Item = &'a Construction>) -> (Pos, f32) {
    constructions
        .filter_map(|c| {
            let pose = c.pose?;
            let au_centre = pose.centre.distance(point) < AU_CENTRE;
            let dessus =
                || catalogue.construction(c.genre).is_some_and(|t| Emprise::de(t, c.pos, c.cap).contient(point, 0.0));
            (au_centre || dessus()).then_some((!au_centre, c.numero, pose))
        })
        .min_by_key(|&(dessus, numero, _)| (dessus, numero))
        .map_or((point, RAYON_ZONE), |(.., z)| (z.centre, f32::from(z.rayon)))
}

/// Ce que devient, pour les unités, un ordre qui les envoie à des chantiers.
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneDeTravail {
    /// Centre de la zone.
    pub centre: Pos,
    /// Rayon de la zone (m).
    pub rayon: f32,
    /// Types qu'on y bâtit ou démonte ; `None` : tous.
    genres: Option<Vec<IdConstruction>>,
}

impl ZoneDeTravail {
    /// Zone de `consigne` ; `None` si elle n'envoie à aucun chantier.
    pub fn de(consigne: &Consigne, catalogue: &Catalogue, constructions: &Query<&Construction>) -> Option<Self> {
        let ((centre, rayon), genres) = match consigne {
            Consigne::Construire { elements, zone, .. } => {
                let z = de_la_pose(elements, *zone);
                let genres = elements.iter().map(|e| IdConstruction(e.construction)).collect();
                ((z.centre, f32::from(z.rayon)), Some(genres))
            }
            Consigne::Batir { zone } | Consigne::Approvisionner { zone } => {
                (autour(*zone, catalogue, constructions.iter()), None)
            }
            Consigne::Demonter { constructions: numeros, annuler: false } => {
                let mut visees: Vec<&Construction> =
                    constructions.iter().filter(|c| numeros.contains(&c.numero)).collect();
                visees.sort_unstable_by_key(|c| c.numero);
                let en = |c: &&Construction| ElementPose {
                    construction: c.genre.0,
                    pos: c.pos,
                    cap: c.cap,
                    niveau: c.niveau,
                };
                let zone = ZonePose::de(&visees.iter().map(en).collect::<Vec<_>>())?;
                ((zone.centre, f32::from(zone.rayon)), Some(visees.iter().map(|c| c.genre).collect()))
            }
            _ => return None,
        };
        Some(ZoneDeTravail { centre, rayon, genres })
    }

    /// Une unité du type `genre` sait y bâtir quelque chose.
    pub fn emploie(&self, catalogue: &Catalogue, genre: IdUnite) -> bool {
        let sait = |t: &beta1_common::catalogue::TypeConstruction| t.batisseurs.contains(&genre);
        match &self.genres {
            Some(v) => v.iter().any(|&c| catalogue.construction(c).is_some_and(sait)),
            None => catalogue.constructions().iter().any(sait),
        }
    }
}
