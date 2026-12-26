//! Mobilisation (A-18) : des colons deviennent ouvriers ou miliciens.
//!
//! L'ordre ([`Consigne::Mobiliser`]) donne un point et une formation du catalogue, faite de seuls civils.
//! Les colons valides les plus proches du point quittent leur dossier au tick même, et la formation se lève
//! ([`Leves`]) : [`crate::commandement`] la crée, [`crate::unites`] met chacun devant sa porte. S'ils ne sont
//! pas assez nombreux à portée, personne ne sort : une formation se lève entière.
//!
//! Chacun garde sa faim, sa soif, son expérience et ce qu'il porte contre le froid. Il sort sans provisions ni munitions : il
//! les prend à la mairie, comme toute unité à portée d'un dépôt.

use bevy::prelude::*;

use beta1_common::catalogue::IdFormation;
use beta1_common::geo::Pos;
use beta1_common::protocol::Consigne;

use super::{Cle, Colonies, phase};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::unites::OrdreJoueur;

/// Des colons se lèvent en formation (phase Entrees, [`super::Mobilisation`]).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Leves {
    /// Modèle de la formation.
    pub modele: IdFormation,
    /// Où ils se rassemblent.
    pub zone: Pos,
    /// Ceux qui sortent : autant que l'effectif du modèle, les plus proches de la zone d'abord.
    pub recrues: Vec<Leve>,
}

/// Un colon qui se lève : ce qu'il garde de sa vie d'avant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leve {
    /// Devant quelle porte il sort.
    pub porte: Pos,
    /// Sa faim.
    pub faim: f32,
    /// Sa soif.
    pub soif: f32,
    /// Ce qu'il porte contre le froid.
    pub equipement: u8,
    /// Son expérience du travail.
    pub experience: f32,
}

/// Lève les formations demandées, dans l'ordre des demandes.
pub(super) fn lever(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut lus: MessageReader<OrdreJoueur>,
    mut colonies: ResMut<Colonies>,
    mut leves: MessageWriter<Leves>,
) {
    for o in lus.read() {
        let Consigne::Mobiliser { zone, modele } = o.consigne else { continue };
        let (zone, modele) = (zone.normalized(), IdFormation(modele));
        let Some(r) = catalogue.colons().filter(|_| catalogue.civile(modele)) else { continue };
        let effectif = catalogue.effectif(modele) as usize;
        let Some(colons) = colonies.appeler(zone, r.rayon, effectif, tick.0) else {
            info!("mobilisation : moins de {effectif} colons valides à {} m", r.rayon);
            continue;
        };
        leves.write(Leves { modele, zone, recrues: colons });
    }
}

impl Colonies {
    /// Retire de leurs dossiers les `nombre` colons valides les plus proches de `zone`, à `rayon` m au plus :
    /// ceux qui se lèvent. `None`, et personne ne bouge, s'ils ne sont pas assez nombreux.
    fn appeler(&mut self, zone: Pos, rayon: f32, nombre: usize, tick: u64) -> Option<Vec<Leve>> {
        let foyers = self.tiles().flat_map(|(t, h)| h.habites().map(move |(b, f)| ((t, b), f.devant(t))));
        let mut proches: Vec<(f32, Cle, Pos)> = foyers.map(|(cle, porte)| (zone.distance(porte), cle, porte)).collect();
        proches.retain(|x| x.0 <= rayon);
        proches.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // Combien chaque logement en donne, jusqu'au compte.
        let (mut reste, mut appels) = (nombre, Vec::new());
        for (_, cle, porte) in proches {
            let valides = |d: &super::Dossier| d.colons.iter().filter(|c| c.valide()).count();
            let n = self.phases[phase(cle)].get(&cle).map_or(0, valides).min(reste);
            appels.push((cle, porte, n));
            reste -= n;
            if reste == 0 {
                break;
            }
        }
        if reste > 0 {
            return None;
        }
        let mut appeles = Vec::with_capacity(nombre);
        for (cle, porte, mut n) in appels.into_iter().filter(|x| x.2 > 0) {
            let Some(d) = self.phases[phase(cle)].get_mut(&cle) else { continue };
            d.colons.retain(|c| {
                let part = n > 0 && c.valide();
                if part {
                    n -= 1;
                    appeles.push(c.leve(porte));
                }
                !part
            });
            self.recompter(cle, tick);
        }
        Some(appeles)
    }
}
