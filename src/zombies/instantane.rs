//! L'état des zombies, inscrit au registre ([`crate::etat`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::codec::{Reader, Writer};
use beta1_common::geo::TileId;

use super::champs::{Champs, ChampsSauves};
use super::chasse::{Abattus, Bruit, Bruits};
use super::feu::Pertes;
use super::migration::Appels;
use super::rangees::Rangees;
use super::{Peuplement, ProchainZombie, Stocks, Zombie, Zombies, batiments::ZombiesDedans};
use crate::etat::format::{Sauver, sauver_newtype, sauver_struct};
use crate::etat::{Inscrire, Morceaux, Rang, Section, lire, reprendre_ressource};
use crate::routes::grille::Grille;
use crate::tiles::{TileActive, TilesActives};

sauver_newtype!(ProchainZombie, Abattus, Appels, Bruits, ZombiesDedans);
sauver_struct!(Pertes { souffle, brules, enflammes });
sauver_struct!(Bruit { de, portee, tick, derive });

/// Taille moyenne d'un zombie écrit (octets), pour répartir les tiles entre les threads.
const OCTETS_PAR_ZOMBIE: usize = 64;

/// Zombies d'une tile active : ceux en place, ceux sans place, et le peuplement en cours.
type DeTile = (Vec<Zombie>, u32, Option<Peuplement>);

/// Inscrit l'état des zombies.
pub fn inscrire(app: &mut App) {
    app.inscrire("zombies", Rang::Reste, relever, reprendre)
        .inscrire("zombies.champs", Rang::Reste, |c: Res<Champs>| Section::de(&c.sauver()), reprendre_champs)
        // Les compteurs de toutes les tiles et les zombies rangés tiennent leur empreinte à jour.
        .inscrire(
            "zombies.stocks",
            Rang::Reste,
            |s: Res<Stocks>| Section::copie(s.clone(), s.empreinte()),
            reprendre_ressource::<Stocks>,
        )
        .inscrire(
            "zombies.rangees",
            Rang::Reste,
            |r: Res<Rangees>| Section::copie(r.clone(), r.empreinte()),
            reprendre_ressource::<Rangees>,
        )
        .inscrire_ressource::<ProchainZombie>("zombies.prochain")
        .inscrire_ressource::<Bruits>("zombies.bruits")
        .inscrire_ressource::<Appels>("zombies.appels")
        .inscrire_ressource::<Abattus>("zombies.abattus")
        .inscrire_ressource::<Pertes>("zombies.pertes")
        .inscrire_ressource::<ZombiesDedans>("zombies.dedans");
}

/// Zombies des tiles actives, dans l'ordre des tiles, puis dans le leur.
fn relever(actives: Res<TilesActives>, zombies: Query<&Zombies>) -> Section {
    let v: Vec<(&TileId, &Zombies)> =
        actives.0.iter().filter_map(|(t, &e)| zombies.get(e).ok().map(|z| (t, z))).collect();
    let ecrire = |(t, z): &(&TileId, &Zombies), w: &mut Writer| {
        t.ecrire(w);
        z.liste.ecrire(w);
        z.sans_place.ecrire(w);
        z.peuplement.ecrire(w);
    };
    let mut m = Morceaux::default();
    m.liste(v.into_iter(), |(_, z)| z.liste.len() * OCTETS_PAR_ZOMBIE, ecrire);
    m.section()
}

fn reprendre(world: &mut World, r: &mut Reader) -> Result<(), String> {
    let v: Vec<(TileId, DeTile)> = lire(r)?;
    for (t, (liste, sans_place, peuplement)) in v {
        let e =
            *world.resource::<TilesActives>().0.get(&t).ok_or_else(|| format!("tile ({}, {}) absente", t.ix, t.iy))?;
        world.entity_mut(e).insert(Zombies::repris(liste, sans_place, peuplement));
    }
    Ok(())
}

/// Les champs se recalculent sur le terrain repris, constructions bâties comprises.
fn reprendre_champs(world: &mut World, r: &mut Reader) -> Result<(), String> {
    let champs: ChampsSauves = lire(r)?;
    let actives = &world.resource::<TilesActives>().0;
    let terrains: BTreeMap<TileId, _> =
        actives.iter().filter_map(|(t, &e)| Some((*t, world.get::<TileActive>(e)?.terrain.clone()))).collect();
    world.insert_resource(Champs::reprendre(&champs, &Grille::new(terrains)));
    Ok(())
}
