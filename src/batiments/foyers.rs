//! Bâtiments face aux flammes, à l'eau et à la tempête (A-06).
//!
//! - **Les flammes** d'un lance-flammes ou d'une grenade incendiaire ([`Flammes`]) allument ceux dont elles atteignent les
//!   murs, selon la chance du catalogue (`incendiaire`). Le feu ne connaît pas toujours les bâtiments de leur tile : elles
//!   attendent alors qu'ils soient lus.
//! - **L'eau** ([`Arrosage`]) : un bâtiment en feu s'éteint quand il en a reçu assez pour son emprise
//!   (`eau_batiment` au catalogue, litres par mètre carré) ; il n'est plus en feu, on peut y rentrer.
//!   Mouillé, il ne prend plus feu à ses voisins, à la végétation ni aux flammes ; une explosion l'allume toujours.
//! - **La tempête de feu** : ceux qui brûlent comptent, pour leur emprise, dans les foyers que cherche
//!   [`crate::incendies::tempete`].

use std::collections::BTreeMap;
use std::f32::consts::PI;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::tempete::{Comptes, maille};

use super::{BRULE, BatimentsTile, Degats, EN_FEU, FeuxBatiments, INTACT, tirage};
use crate::app::{ScenarioEnCours, Tick, ticks_de};
use crate::catalogue::Catalogue;
use crate::incendies::Flammes;
use crate::incendies::eau::Arrosage;
use crate::incendies::tempete::{self, Brasier};
use crate::tiles::terrain::{CASE, case};

/// Écart au plus entre un point mouillé et le centre d'un bâtiment d'une tile voisine (m) : la
/// demi-longueur des plus grands.
const MARGE: f32 = 150.0;

/// L'eau qu'a reçue un bâtiment.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Eau {
    /// Litres versés sur son feu.
    litres: f32,
    /// Tick où il sèche.
    seche: u64,
}

crate::etat::format::sauver_struct!(Eau { litres, seche });

impl FeuxBatiments {
    /// Le bâtiment `i` de la tile `t` est encore mouillé au tick `tick`.
    pub(super) fn mouille(&self, t: TileId, i: u32, tick: u64) -> bool {
        self.eau.get(&(t, i)).is_some_and(|e| e.seche > tick)
    }

    /// Bâtiments connus dont un mur est à `d` m au plus de `p`, par tile puis par rang.
    fn a_portee(&self, p: Pos, d: f32) -> impl Iterator<Item = (TileId, &BatimentsTile, usize)> {
        let coins = [[-MARGE, -MARGE], [MARGE, -MARGE], [-MARGE, MARGE], [MARGE, MARGE]];
        let mut tiles = coins.map(|c| p.offset(c).normalized().tile).to_vec();
        tiles.sort_unstable();
        tiles.dedup();
        tiles.into_iter().filter_map(move |t| Some((t, self.tiles.get(&t)?))).flat_map(move |(t, b)| {
            let mur = move |i: &usize| p.distance(Pos { tile: t, local: b.centres[*i] }) - b.rayons[*i];
            (0..b.ids.len()).filter(move |i| mur(i) <= d).map(move |i| (t, b, i))
        })
    }
}

impl BatimentsTile {
    /// Aire de l'emprise du bâtiment `i` (m²).
    fn aire(&self, i: usize) -> f32 {
        PI * self.rayons[i] * self.rayons[i]
    }
}

/// Le mur d'un bâtiment en feu le plus proche de `p`, parmi ceux à `rayon` m au plus de `centre`.
pub fn mur_en_feu(feux: &FeuxBatiments, degats: &Degats, p: Pos, centre: Pos, rayon: f32) -> Option<Pos> {
    let en_feu = crate::tiles::autour(centre.normalized().tile).filter_map(|t| {
        let etat = degats.tiles.get(&t).filter(|_| feux.en_feu > 0)?;
        Some((t, feux.tiles.get(&t)?, etat))
    });
    let murs = en_feu.flat_map(|(t, b, etat)| {
        (0..b.ids.len()).filter(move |&i| etat.feux.get(i) == Some(&EN_FEU)).filter_map(move |i| {
            let c = Pos { tile: t, local: b.centres[i] };
            let v = c.vector_to(p);
            // De `p`, contre le mur ou dans l'emprise, c'est là où il est.
            let part = (b.rayons[i] / v[0].hypot(v[1]).max(1e-3)).min(1.0);
            let mur = c.offset([v[0] * part, v[1] * part]).normalized();
            (mur.distance(centre) <= rayon).then_some(mur)
        })
    });
    murs.min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
}

/// Les flammes de ce tick, et celles qui attendaient que les bâtiments de leur tile soient connus.
pub(super) fn enflammer(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    mut lues: MessageReader<Flammes>,
    mut feux: ResMut<FeuxBatiments>,
    degats: Res<Degats>,
) {
    let Some(regles) = catalogue.batiments() else { return };
    if lues.is_empty() && feux.flammes.is_empty() {
        return;
    }
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine) ^ 0x666c_616d_6d65;
    let flammes: Vec<Flammes> = std::mem::take(&mut feux.flammes).into_iter().chain(lues.read().copied()).collect();
    let (pretes, attendent) =
        flammes.into_iter().partition::<Vec<_>, _>(|f| feux.tiles.contains_key(&f.pos.normalized().tile));
    feux.flammes = attendent;
    let mut allumes: Vec<(TileId, u32)> = Vec::new();
    for f in pretes {
        let prend = |(tile, b, i): &(TileId, &BatimentsTile, usize)| {
            regles.classes[usize::from(b.classes[*i])].feu > 0.0
                && degats.feu(*tile, *i) == INTACT
                && !feux.mouille(*tile, *i as u32, tick.0)
                && tirage(graine, b.ids[*i], tick.0, 1) < regles.incendiaire
        };
        allumes.extend(feux.a_portee(f.pos, f.rayon).filter(prend).map(|(tile, _, i)| (tile, i as u32)));
    }
    allumes.sort_unstable();
    allumes.dedup();
    for (tile, i) in allumes {
        feux.programmer(tick.0 + 1, tile, i, false);
    }
}

/// L'eau de ce tick sur les bâtiments : elle se partage entre ceux qu'elle touche et qui brûlent.
pub(super) fn arroser(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut arrosages: MessageReader<Arrosage>,
    mut feux: ResMut<FeuxBatiments>,
    mut degats: ResMut<Degats>,
) {
    let t = tick.0;
    let Some(regles) = catalogue.feu() else { return };
    for a in arrosages.read() {
        if feux.tiles.is_empty() {
            continue;
        }
        let seche = t + ticks_de(a.extinction.duree);
        let touches: Vec<(TileId, u32, u8, f32)> = feux
            .a_portee(a.pos, a.extinction.rayon)
            .map(|(tile, b, i)| (tile, i as u32, degats.feu(tile, i), b.aire(i)))
            .filter(|x| x.2 != BRULE)
            .collect();
        let en_feu = touches.iter().filter(|x| x.2 == EN_FEU).count().max(1);
        for (tile, i, feu, aire) in touches {
            let eau = feux.eau.entry((tile, i)).or_default();
            eau.seche = eau.seche.max(seche);
            if feu != EN_FEU {
                continue;
            }
            eau.litres += a.litres / en_feu as f32;
            if eau.litres >= regles.eau_batiment * aire {
                eteindre(t, &mut feux, &mut degats, tile, i);
            }
        }
    }
}

/// Le bâtiment `i` de la tile `tile` est éteint avant d'être perdu : sa fin n'est plus à l'agenda.
fn eteindre(t: u64, feux: &mut FeuxBatiments, degats: &mut Degats, tile: TileId, i: u32) {
    let Some(e) = degats.tiles.get_mut(&tile) else { return };
    let Some(f) = e.feux.get_mut(i as usize) else { return };
    *f = INTACT;
    e.version = t;
    degats.version = t;
    feux.en_feu -= 1;
    feux.agenda.retain(|_, v| {
        v.retain(|x| *x != (tile, i, true));
        !v.is_empty()
    });
    if let Some(eau) = feux.eau.get_mut(&(tile, i)) {
        eau.litres = 0.0;
    }
    info!("bâtiment éteint au tick {t} (tile {}, {})", tile.ix, tile.iy);
}

/// Oublie l'eau des bâtiments secs qui ne brûlent pas.
pub(super) fn secher(t: u64, feux: &mut FeuxBatiments, degats: &Degats) {
    feux.eau.retain(|&(tile, i), e| e.seche > t || degats.feu(tile, i as usize) == EN_FEU);
}

/// Les bâtiments en feu, comptés pour les tempêtes de feu : un message par tile où il y en a.
pub(super) fn embraser(
    tick: Res<Tick>,
    (feux, degats): (Res<FeuxBatiments>, Res<Degats>),
    mut brasiers: MessageWriter<Brasier>,
) {
    if feux.en_feu == 0 || !tick.0.is_multiple_of(tempete::PERIODE) {
        return;
    }
    let mut par_tile: BTreeMap<TileId, Comptes> = BTreeMap::new();
    for (&tile, b) in &feux.tiles {
        for i in (0..b.ids.len()).filter(|&i| degats.feu(tile, i) == EN_FEU) {
            let Some(k) = case(b.centres[i]) else { continue };
            let cases = b.aire(i) / (CASE * CASE);
            par_tile.entry(tile).or_default()[maille(k as u32)] += cases.round() as u32;
        }
    }
    brasiers.write_batch(par_tile.into_iter().map(|(tile, cases)| Brasier { tile, cases }));
}
