//! **Abris** (A-17, A-11) : qui est à l'abri du froid et de la chaleur, et ce que le temps coûte aux
//! autres.
//!
//! - **À l'abri** : à bord d'un véhicule ou d'un aéronef, dans un bâtiment, ou logé par une tente ou un
//!   abri modulaire bâti. Une construction prend ceux qui se tiennent autour d'elle, à l'arrêt, dans
//!   la limite de ses places ([`Loges`]) ; personne n'y entre vraiment, comme dans un hôpital de
//!   campagne. Une base militaire tenue prend de même ceux qui se tiennent dans son emprise. Un
//!   **blessé de guerre** (A-18) l'est aussi chez l'habitant, à l'arrêt près d'une mairie reprise :
//!   il y a chaud, et mange et boit de ce qu'elle a, comme un colon.
//! - **Chauffé** : quand il fait froid, chacun demande sa part de bois pour une heure au dépôt à portée
//!   ([`Sante::chauffe`]) ; un abri sans bois protège moins.
//! - **Froid** : il use les vêtements chauds et les couvertures, au hasard des heures passées dehors ;
//!   usés, ils sont redemandés au dépôt.
//! - **Chaleur** : au-dessus d'une température ressentie (humidité comprise), on boit et on se fatigue
//!   davantage.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};

use super::{ARRET, Activite, Contexte, H, Sante};
use crate::app::{Tick, secondes};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::lieux::{Lieux, Tenue};
use crate::logistique::{Depot, Depots};
use crate::ressenti::{chaleur_brute, froid_brut, porter};
use crate::tiles::autour;
use crate::unites::{ABord, Dedans, Mobile, Unite};

/// Période où l'on compte qui loge où (ticks) : 10 s.
const PERIODE: u64 = secondes(10);
/// Tick de ce compte dans sa période, à l'écart des autres tâches.
const PHASE: u64 = secondes(7);

/// Personnes logées : numéro de la personne, puis de la construction, du dépôt de la mairie ou du lieu qui la loge.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Loges(pub BTreeMap<u32, u32>);

crate::etat::format::sauver_newtype!(Loges);

/// Une construction bâtie qui loge des gens, et les places qu'il lui reste.
struct Logis {
    numero: u32,
    pos: Pos,
    rayon: f32,
    places: u16,
}

/// Une personne au sol, dehors : ni à bord ni dans un bâtiment.
type Dehors = (With<Sante>, Without<ABord>, Without<Dedans>);

/// Loge ceux qui se tiennent à l'arrêt autour d'une tente ou d'un abri modulaire, par numéro : chacun
/// au plus proche qui a une place, sinon dans les bâtiments du lieu tenu où il est ; et d'abord, chez l'habitant,
/// les blessés de guerre près d'une mairie.
pub(super) fn loger(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (constructions, depots, tenue): (Query<&Construction>, Depots, Tenue),
    personnes: Query<(&Unite, &Mobile, &Sante), Dehors>,
    mut loges: ResMut<Loges>,
) {
    if tick.0 % PERIODE != PHASE {
        return;
    }
    let mut par_tile: BTreeMap<TileId, Vec<Logis>> = BTreeMap::new();
    for c in constructions.iter().filter(|c| c.batie()) {
        if let Some(l) = catalogue.construction(c.genre).and_then(|t| t.logement) {
            let x = Logis { numero: c.numero, pos: c.pos, rayon: l.rayon, places: l.places };
            par_tile.entry(c.pos.tile).or_default().push(x);
        }
    }
    let logent = tenue.lieux.types(&catalogue).filter(|(k, t)| t.logement > 0 && tenue.tenu(*k));
    let mut lits: BTreeMap<u32, u16> = logent.map(|(k, t)| (k, t.logement)).collect();
    let mut loges_ici = BTreeMap::new();
    let arret = |m: &Mobile| m.vitesse[0].hypot(m.vitesse[1]) < ARRET;
    let blesses = personnes.iter().filter(|(_, m, s)| s.blesse_guerre && arret(m));
    let blesses: Vec<(u32, Pos)> = blesses.map(|(u, m, _)| (u.numero, m.pos)).collect();
    if !blesses.is_empty() {
        let mairies: Vec<&Depot> = depots.ouverts().filter(|d| d.mairie).collect();
        loges_ici.extend(blesses.into_iter().filter_map(|(n, p)| Some((n, chez_l_habitant(&mairies, p)?))));
    }
    if !par_tile.is_empty() || !lits.is_empty() {
        let mut liste: Vec<(u32, Pos)> =
            personnes.iter().filter(|(_, m, _)| arret(m)).map(|(u, m, _)| (u.numero, m.pos)).collect();
        liste.retain(|(numero, _)| !loges_ici.contains_key(numero));
        liste.sort_unstable_by_key(|x| x.0);
        for (numero, p) in liste {
            if let Some(n) = au_plus_proche(&mut par_tile, p).or_else(|| dans_un_lieu(&tenue.lieux, &mut lits, p)) {
                loges_ici.insert(numero, n);
            }
        }
    }
    if loges.0 != loges_ici {
        loges.0 = loges_ici;
    }
}

/// Dépôt de la mairie reprise la plus proche de `p`, à sa portée : ses habitants le logent.
fn chez_l_habitant(mairies: &[&Depot], p: Pos) -> Option<u32> {
    let a_portee = mairies.iter().map(|d| (d.pos.distance(p), d)).filter(|(e, d)| *e <= d.rayon);
    a_portee.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.numero.cmp(&b.1.numero))).map(|(_, d)| d.numero)
}

/// Numéro du logis le plus proche de `p` à sa portée où il reste une place, qu'elle prend.
fn au_plus_proche(par_tile: &mut BTreeMap<TileId, Vec<Logis>>, p: Pos) -> Option<u32> {
    let (_, numero, tile) = autour(p.tile)
        .filter_map(|t| Some((t, par_tile.get(&t)?)))
        .flat_map(|(t, logis)| logis.iter().map(move |x| (x.pos.distance(p), x, t)))
        .filter(|(d, x, _)| x.places > 0 && *d <= x.rayon)
        .map(|(d, x, t)| (d, x.numero, t))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))?;
    let logis = par_tile.get_mut(&tile)?.iter_mut().find(|x| x.numero == numero)?;
    logis.places -= 1;
    Some(numero)
}

/// Le lieu le plus proche dont l'emprise couvre `p` et où il reste un lit, qu'elle prend ; `lits` : ceux des lieux tenus.
fn dans_un_lieu(lieux: &Lieux, lits: &mut BTreeMap<u32, u16>, p: Pos) -> Option<u32> {
    let libres = lieux.autour(p).filter(|(k, _)| lits.get(k).is_some_and(|n| *n > 0));
    let (k, _) = libres.min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))?;
    *lits.get_mut(&k)? -= 1;
    Some(k)
}

/// Le froid et la chaleur que ressent une personne là où elle est, son abri et ce qu'elle porte
/// compris. Le froid qui passe use ses vêtements chauds et sa couverture. À bord, ni l'un ni l'autre.
pub(super) fn temps(c: &Contexte, numero: u32, a: &Activite, s: &mut Sante) -> (f32, f32) {
    let Some(p) = a.pos else { return (0.0, 0.0) };
    let (r, m) = (&c.r, c.meteo.au_point(p, c.heure));
    let abri = |protection: f32| if a.logee { 1.0 - protection } else { 1.0 };
    let froid = froid_brut(r, m) * abri(if s.chauffe > c.t { r.protection_chauffage } else { r.protection_abri });
    let froid = porter(r, froid, &mut s.equipement, [c.alea(numero, 8), c.alea(numero, 9)], H);
    (froid, chaleur_brute(r, m) * abri(r.protection_abri))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chacun_au_plus_proche_qui_a_une_place() {
        let t = TileId { ix: 146, iy: 6837 };
        let en = |x: f32| Pos { tile: t, local: [x, 0.0] };
        let logis = |numero, x, places| Logis { numero, pos: en(x), rayon: 15.0, places };
        let mut par_tile = BTreeMap::from([(t, vec![logis(4, 0.0, 1), logis(9, 20.0, 2)])]);
        let mut loge = |x| au_plus_proche(&mut par_tile, en(x));
        assert_eq!(loge(8.0), Some(4));
        // La tente la plus proche est pleine : la suivante, à portée.
        assert_eq!(loge(8.0), Some(9));
        assert_eq!(loge(-8.0), None);
        assert_eq!([loge(30.0), loge(30.0)], [Some(9), None]);
    }
}
