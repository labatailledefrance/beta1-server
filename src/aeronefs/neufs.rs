//! Aéronefs neufs (A-09) : une usine les a montés, il leur faut une place. Un hélicoptère sort au plus près d'elle, sur
//! une case dégagée ; un avion prend l'emplacement libre de son gabarit le plus proche, à la portée que dit la recette.
//! Tant qu'il n'y en a pas, l'usine garde l'appareil et redemande ([`EnginAPlacer`]).

use std::collections::BTreeSet;

use bevy::prelude::*;

use beta1_common::catalogue::{Engin, Gabarit, IdRecette};
use beta1_common::geo::{Pos, cap_radians};

use super::avion::{self, Avion, Emplacement};
use super::zones::{aux_avions, case_libre};
use super::{Vol, mettre_en_service};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::production::{EnginAPlacer, EnginPlace};
use crate::tiles::{ActiverTile, TileActive, TilesActives};
use crate::unites::ProchaineUnite;

/// Met en service les aéronefs finis à ce tick, le plein fait, sans munitions.
#[allow(clippy::too_many_arguments)]
pub(super) fn livrer(
    (catalogue, actives, tiles): (Res<Catalogue>, Res<TilesActives>, Query<&TileActive>),
    constructions: Query<&Construction>,
    deja: Query<(&Vol, Option<&Avion>)>,
    mut finis: MessageReader<EnginAPlacer>,
    mut places: MessageWriter<EnginPlace>,
    mut activer: MessageWriter<ActiverTile>,
    mut prochain: ResMut<ProchaineUnite>,
    mut commands: Commands,
) {
    if finis.is_empty() {
        return;
    }
    let mut au_sol: Vec<Pos> = deja.iter().map(|(v, _)| v.pos).collect();
    let mut pris: BTreeSet<u32> = deja.iter().filter_map(|(_, a)| a.and_then(|a| a.emplacement)).collect();
    let emplacements = avion::emplacements(constructions.iter(), &catalogue);
    for f in finis.read() {
        let Some(neuf) = catalogue.recette(IdRecette(f.recette)).and_then(|r| r.engin) else { continue };
        let Engin::Aeronef(genre) = neuf.quoi else { continue };
        let Some(t) = catalogue.aeronef(genre) else { continue };
        let place = if let Some(v) = &t.voilure_fixe {
            let libres: Vec<&Emplacement> = emplacements.iter().filter(|e| !pris.contains(&e.numero)).collect();
            let portees: Vec<(Pos, f32, Gabarit)> = libres.iter().map(|e| (e.pos, neuf.portee, e.gabarit)).collect();
            let e = beta1_common::piste::affecter(&[(f.pos, v.gabarit)], &portees)[0].map(|k| libres[k]);
            e.map(|e| (e.pos, cap_radians(e.cap), Some(Avion::sur(e.numero, e.pos, e.piste))))
        } else if let Some(tile) = actives.0.get(&f.pos.tile).and_then(|&e| tiles.get(e).ok()) {
            let sol = |t| actives.0.get(&t).and_then(|&e| tiles.get(e).ok()).map(|x| &*x.terrain);
            let reservees = aux_avions(&catalogue, &constructions, f.pos, sol);
            case_libre(&tile.terrain, f.pos, &au_sol, &reservees).map(|p| (p, 0.0, None))
        } else {
            activer.write(ActiverTile(f.pos.tile));
            None
        };
        let Some((pos, cap, avion)) = place else { continue };
        au_sol.push(pos);
        pris.extend(avion.as_ref().and_then(|a| a.emplacement));
        let numero = prochain.0;
        prochain.0 += 1;
        let mut e = mettre_en_service(&mut commands, t, (numero, genre), Vol::pose(pos, 0.0, cap), 1.0, None);
        if let Some(avion) = avion {
            e.insert(avion);
        }
        places.write(EnginPlace { lieu: f.lieu, equipage: neuf.equipage });
        info!(numero, "aéronef ({}) sorti d'usine", t.id);
    }
}
