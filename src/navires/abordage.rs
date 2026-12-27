//! À l'abordage (G-02) : les zombies mordent les passagers d'une embarcation échouée ou d'un navire à quai
//! ([`crate::zombies::embarcations`]). Un mordu en descend, comme d'un véhicule ouvert : il se changera à terre, pas au
//! milieu des siens.

use std::collections::BTreeMap;
use std::f32::consts::FRAC_PI_2;

use bevy::prelude::*;

use super::{Nage, Navire, etrave};
use crate::catalogue::Catalogue;
use crate::descente::{Descente, Occupees};
use crate::quais::Quais;
use crate::unites::{ABord, Mordue, Unite};

/// Met à terre les passagers mordus, devant l'étrave ou au pied de la passerelle ; faute de place à portée, ils restent à
/// bord. Un navire qui met tout son monde à terre les y met à leur tour.
pub(super) fn descendre(
    catalogue: Res<Catalogue>,
    quais: Res<Quais>,
    navires: Query<(&Navire, &Nage)>,
    mordus: Query<(&Unite, &ABord), With<Mordue>>,
    mut descente: Descente,
) {
    let mut par_navire: BTreeMap<u32, Vec<(u32, bool)>> = BTreeMap::new();
    for (u, b) in &mordus {
        par_navire.entry(b.vehicule).or_default().push((u.numero, false));
    }
    if par_navire.is_empty() {
        return;
    }
    let mut occupees = Occupees::default();
    for (numero, mut unites) in par_navire {
        let echoue = navires.iter().find(|(n, x)| n.numero == numero && x.echoue);
        let devant = echoue.and_then(|(n, x)| Some((etrave(x, catalogue.navire(n.genre)?), x.cap)));
        let a_quai = quais.a_quai.get(&numero).filter(|q| q.accoste && !q.debarque);
        let Some(bord) = devant.or_else(|| Some((a_quai?.terre?, FRAC_PI_2))) else { continue };
        unites.sort_unstable();
        for (unite, _) in descente.descendre(bord, &unites, &mut occupees) {
            info!(numero = unite, "mordu à bord du navire {numero} : il descend à terre");
        }
    }
}
