//! Hash d'état (A-12) : même valeur quel que soit le nombre de threads, ce
//! que la CI vérifie à 1 et 16 threads.
//!
//! Il part du hash du catalogue et de l'identifiant de la publication de
//! tiles : deux serveurs aux mods ou aux données différents n'ont jamais le
//! même hash d'état. Chaque plugin y versera son état, dans un ordre
//! fixe (entités triées par identifiant, jamais par ordre d'itération).

use bevy::prelude::*;

use beta1_common::rng::hash3;

use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::meteo::Meteo;
use crate::tiles::{Donnees, TilesActives};
use crate::unites::{Feu, Mobile, Mordue, Ordre, Trajet, Unite};
use crate::zombies::{Stocks, Zombies};

/// Ce que le hash lit d'une unité.
type EtatUnite =
    (&'static Unite, &'static Mobile, &'static Ordre, &'static Trajet, Option<&'static Mordue>, Option<&'static Feu>);

/// Hash de l'état, mis à jour à la fin de chaque tick.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateHash(pub u64);

/// Plugin du hash d'état ; demande les ressources [`Catalogue`] et [`Donnees`].
pub struct DeterminismePlugin;

impl Plugin for DeterminismePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<StateHash>().add_systems(FixedUpdate, hacher.in_set(Phase::Sortie));
    }

    fn finish(&self, app: &mut App) {
        let catalogue = app.world().resource::<Catalogue>().hash_court();
        let publication = match &app.world().resource::<Donnees>().0 {
            Some(p) => u64::from_le_bytes(blake3::hash(p.id.as_bytes()).as_bytes()[..8].try_into().unwrap_or([0; 8])),
            None => 0,
        };
        app.insert_resource(StateHash(hash3(catalogue, publication, 0)));
    }
}

fn hacher(
    tick: Res<Tick>,
    actives: Res<TilesActives>,
    stocks: Res<Stocks>,
    zombies: Query<&Zombies>,
    unites: Query<EtatUnite>,
    meteo: Res<Meteo>,
    mut hash: ResMut<StateHash>,
) {
    let mut h = hash3(hash.0, tick.0, actives.0.len() as u64);
    // Prévision en vigueur : une entrée, comme un ordre.
    h = hash3(h, meteo.run() as u64, 0);
    // Tiles inertes : empreinte d'ensemble des compteurs, tenue à jour à chaque écriture.
    h = hash3(h, stocks.total(), stocks.empreinte());
    for (t, &e) in &actives.0 {
        h = hash3(h, t.ix as u32 as u64, t.iy as u32 as u64);
        let Ok(z) = zombies.get(e) else { continue };
        h = hash3(h, z.liste.len() as u64, z.sans_place as u64);
        for zombie in &z.liste {
            let position = (zombie.local[0].to_bits() as u64) << 32 | zombie.local[1].to_bits() as u64;
            h = hash3(h ^ position, zombie.id as u64, zombie.cap.to_bits() as u64);
            if zombie.etat != crate::zombies::Etat::Errance {
                h = hash3(h, zombie.etat as u64, 0);
                h = hash3(h ^ pos_bits(zombie.but), zombie.alerte, zombie.fin);
            }
        }
    }
    // Unités, par numéro (jamais dans l'ordre d'itération).
    let mut u: Vec<_> = unites.iter().collect();
    u.sort_unstable_by_key(|(u, ..)| u.numero);
    h = hash3(h, u.len() as u64, 0);
    for (u, m, o, t, mordue, feu) in u {
        if let Some(f) = feu {
            h = hash3(h ^ f.attente.to_bits() as u64, u64::from(f.munitions) | u64::from(f.rafale) << 32, f.total);
            h = hash3(h, f.cible.map_or(u64::MAX, |(_, id)| u64::from(id)), f.dernier);
        }
        if let Some(x) = mordue {
            h = hash3(h, x.depuis, x.au);
        }
        h = hash3(h, t.pas.len() as u64, u64::from(t.echec) | u64::from(t.pour.is_some()) << 1);
        if let Some(p) = t.pas.front() {
            h = hash3(h, pos_bits(p.pos), p.vitesse.to_bits() as u64);
        }
        h = hash3(h ^ pos_bits(m.pos), u64::from(u.numero), m.cap.to_bits() as u64);
        h = match *o {
            Ordre::Tenir => hash3(h, 0, 0),
            Ordre::Rejoindre { but } => hash3(h, 1, pos_bits(but)),
        };
    }
    hash.0 = h;
}

/// Une position en 64 bits : tile et position locale.
fn pos_bits(p: beta1_common::geo::Pos) -> u64 {
    let tile = hash3(p.tile.ix as u32 as u64, p.tile.iy as u32 as u64, 0);
    tile ^ ((p.local[0].to_bits() as u64) << 32 | p.local[1].to_bits() as u64)
}
