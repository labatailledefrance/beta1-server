//! À l'abordage (G-02) : les zombies mordent les passagers d'une embarcation échouée ou d'un navire à quai
//! ([`crate::zombies::embarcations`]). Un mordu en descend, comme d'un véhicule ouvert : il se changera à terre, pas au
//! milieu des siens.

use std::collections::BTreeMap;
use std::f32::consts::FRAC_PI_2;

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::{Nage, Navire, etrave};
use crate::aeronefs::Debarque;
use crate::catalogue::Catalogue;
use crate::quais::{MiseATerre, Quais};
use crate::tiles::greve::Greve;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{ABord, Mobile, Mordue, Unite};

/// Met à terre les passagers mordus, devant l'étrave ou au pied de la passerelle ; faute de place à portée, ils restent à
/// bord. Un navire qui met tout son monde à terre les y met à leur tour.
pub(super) fn descendre(
    catalogue: Res<Catalogue>,
    (actives, tiles, quais): (Res<TilesActives>, Query<&'static TileActive>, Res<Quais>),
    navires: Query<(&Navire, &Nage)>,
    mordus: Query<(&Unite, &ABord), With<Mordue>>,
    au_sol: Query<(&Unite, &Mobile)>,
    (mut sortie, mut a_terre): (MessageWriter<Debarque>, MessageWriter<MiseATerre>),
) {
    let mut par_navire: BTreeMap<u32, Vec<(u32, bool)>> = BTreeMap::new();
    for (u, b) in &mordus {
        par_navire.entry(b.vehicule).or_default().push((u.numero, false));
    }
    if par_navire.is_empty() {
        return;
    }
    let greve = Greve { actives: &actives, tiles: &tiles };
    let pris: Vec<(Pos, bool)> = au_sol.iter().map(|(u, m)| (m.pos, catalogue.est_vehicule(u.genre))).collect();
    for (numero, mut unites) in par_navire {
        let echoue = navires.iter().find(|(n, x)| n.numero == numero && x.echoue);
        let devant = echoue.and_then(|(n, x)| Some((etrave(x, catalogue.navire(n.genre)?), x.cap)));
        let a_quai = quais.a_quai.get(&numero).filter(|q| q.accoste && !q.debarque);
        let Some((bord, cap)) = devant.or_else(|| Some((a_quai?.terre?, FRAC_PI_2))) else { continue };
        unites.sort_unstable();
        for (unite, pos) in greve.places(bord, cap, &unites, &pris) {
            sortie.write(Debarque { unite, pos });
            a_terre.write(MiseATerre { unite });
            info!(numero = unite, "mordu à bord du navire {numero} : il descend à terre");
        }
    }
}
