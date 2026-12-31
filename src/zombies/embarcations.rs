//! À l'abordage (G-02) : contre la terre, un navire n'est plus un refuge. Un engin de débarquement échoué s'aborde par son
//! étrave et sur toute sa coque, un navire à quai par sa passerelle. Les zombies voient de loin qu'il porte du monde, comme
//! un véhicule ; au contact, chacun mord un passager par seconde ([`super::chasse::contacts`]). À flot ou au mouillage, un
//! navire reste hors d'atteinte.

use std::collections::BTreeSet;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::emprise::Emprise;
use beta1_common::geo::Pos;
use beta1_common::protocol::cap_octet;

use crate::catalogue::Catalogue;
use crate::navires::{Nage, Navire};
use crate::quais::Quais;
use crate::tiles::TilesActives;
use crate::unites::ABord;

/// Côté de la passerelle d'un navire à quai, à son pied (m).
const PASSERELLE: f32 = 3.0;

/// Un navire qu'on peut aborder, et qui porte quelqu'un.
pub(super) struct Abordable {
    /// Son numéro.
    pub numero: u32,
    /// Ce qu'on en atteint de la terre : sa coque, ou le pied de sa passerelle.
    pub prise: Emprise,
    /// D'où ceux qu'il porte se voient, et où l'on va pour y monter.
    pub entree: Pos,
}

/// Les navires, leurs quais, et qui est à bord.
#[derive(SystemParam)]
pub struct Embarcations<'w, 's> {
    catalogue: Res<'w, Catalogue>,
    actives: Res<'w, TilesActives>,
    quais: Res<'w, Quais>,
    navires: Query<'w, 's, (&'static Navire, &'static Nage)>,
    a_bord: Query<'w, 's, &'static ABord>,
}

impl Embarcations<'_, '_> {
    /// Engins échoués et navires à quai, avec quelqu'un à bord, par numéro.
    pub(super) fn abordables(&self) -> Vec<Abordable> {
        let echoues = self.navires.iter().filter(|(_, nage)| nage.echoue).filter_map(|(n, nage)| {
            let t = self.catalogue.navire(n.genre)?;
            let prise = Emprise::new(nage.pos, cap_octet(nage.cap), t.longueur, t.largeur);
            let ([x, y], avant) = (prise.axe, prise.demi[0]);
            let entree = prise.centre.offset([x * avant, y * avant]).normalized();
            Some(Abordable { numero: n.numero, prise, entree })
        });
        let accostes = self.quais.a_quai.iter().filter(|(_, q)| q.accoste).filter_map(|(&numero, q)| {
            // Sans tile en service, pas de zombie.
            let entree = q.terre.filter(|p| self.actives.0.contains_key(&p.tile))?;
            Some(Abordable { numero, prise: Emprise::new(entree, 0, PASSERELLE, PASSERELLE), entree })
        });
        let mut liste: Vec<Abordable> = echoues.chain(accostes).collect();
        if !liste.is_empty() {
            let vides = self.vides(liste.iter().map(|x| x.numero).collect());
            liste.retain(|x| !vides.contains(&x.numero));
            liste.sort_unstable_by_key(|x| x.numero);
        }
        liste
    }

    /// Ceux de ces navires où il n'y a personne. Des dizaines de milliers d'hommes sont à bord de la flotte : on s'arrête
    /// dès que chacun de ces navires a le sien.
    fn vides(&self, mut navires: BTreeSet<u32>) -> BTreeSet<u32> {
        // Ceux d'un même navire se suivent le plus souvent.
        let mut dernier = None;
        for b in &self.a_bord {
            if dernier.replace(b.vehicule) != Some(b.vehicule) && navires.remove(&b.vehicule) && navires.is_empty() {
                break;
            }
        }
        navires
    }
}
