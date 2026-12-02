//! Corps (A-16, SYSTEMES : corps et maladies).
//!
//! Un zombie abattu, brûlé ou tué par le souffle laisse un corps ; un humain tué
//! aussi (un humain mordu, lui, se relève en zombie : pas de corps). Les corps ne
//! sont **pas des entités** : un compte par case de 10 m, par tile. Analogie : un
//! compteur d'occupation par bloc de disque, pas un inode par fichier. Le client
//! les dessine en tas à partir du compte, avec une graine, comme les bâtiments.
//!
//! Un corps ne se décompose pas : il compte jusqu'à ce qu'il soit traité (fosse
//! commune, incinération). La carte d'une tile est gardée telle quelle quand la
//! tile redevient inerte (A-01) : elle n'est pas liée à l'entité de la tile.
//!
//! Les plugins qui tuent écrivent [`Tombe`] (phase Combat) ; ce plugin les
//! compte en phase Nettoyage, dans l'ordre des messages.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{CASE_CORPS, CASES_CORPS};

use crate::app::{Phase, Tick};

/// Des corps tombent à cet endroit.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Tombe {
    /// Où.
    pub pos: Pos,
    /// Combien.
    pub nombre: u16,
}

/// Corps d'une tile : nombre par case de 10 m (indice `j * 100 + i`), cases qui en ont seulement.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CorpsDeTile {
    /// Nombre de corps par case.
    pub cases: BTreeMap<u16, u16>,
    /// Tick du dernier changement (envoi aux clients).
    pub version: u64,
}

impl CorpsDeTile {
    /// Corps de la tile.
    pub fn total(&self) -> u64 {
        self.cases.values().map(|&n| u64::from(n)).sum()
    }
}

/// Corps de toutes les tiles qui en ont, triées.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Default)]
pub struct Corps {
    /// Par tile.
    pub tiles: BTreeMap<TileId, CorpsDeTile>,
    /// Corps tombés depuis le démarrage.
    pub tombes: u64,
}

impl Corps {
    /// Corps dans la case de 10 m de `pos`.
    pub fn en(&self, pos: Pos) -> u16 {
        let Some(k) = case(pos.local) else { return 0 };
        self.tiles.get(&pos.tile).and_then(|t| t.cases.get(&k)).copied().unwrap_or(0)
    }

    /// Corps en tout.
    pub fn total(&self) -> u64 {
        self.tiles.values().map(CorpsDeTile::total).sum()
    }

    /// Ajoute `nombre` corps dans la case de `pos` (saturé au maximum d'une case).
    pub fn deposer(&mut self, pos: Pos, nombre: u16, tick: u64) {
        let Some(k) = case(pos.local) else { return };
        let t = self.tiles.entry(pos.tile).or_default();
        let n = t.cases.entry(k).or_insert(0);
        *n = n.saturating_add(nombre);
        t.version = tick;
        self.tombes += u64::from(nombre);
    }

    /// Retire jusqu'à `nombre` corps de la case de `pos` ; rend ceux retirés.
    pub fn enlever(&mut self, pos: Pos, nombre: u16, tick: u64) -> u16 {
        let Some(k) = case(pos.local) else { return 0 };
        let Some(t) = self.tiles.get_mut(&pos.tile) else { return 0 };
        let Some(n) = t.cases.get_mut(&k) else { return 0 };
        let pris = nombre.min(*n);
        *n -= pris;
        if *n == 0 {
            t.cases.remove(&k);
        }
        if pris > 0 {
            t.version = tick;
        }
        // Une tile vidée garde son entrée : le client doit apprendre qu'elle n'a plus de corps.
        pris
    }
}

/// Indice de la case de 10 m d'une position locale (m, centrée sur la tile).
pub fn case(local: [f32; 2]) -> Option<u16> {
    let (i, j) = ((local[0] + 500.0) / CASE_CORPS, (local[1] + 500.0) / CASE_CORPS);
    let g = CASES_CORPS as f32;
    ((0.0..g).contains(&i) && (0.0..g).contains(&j)).then(|| (j as usize * CASES_CORPS + i as usize) as u16)
}

/// Plugin des corps.
pub struct CorpsPlugin;

impl Plugin for CorpsPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<Tombe>().init_resource::<Corps>().add_systems(FixedUpdate, compter.in_set(Phase::Nettoyage));
    }
}

/// Compte les corps tombés à ce tick, dans l'ordre des messages.
fn compter(tick: Res<Tick>, mut lus: MessageReader<Tombe>, mut corps: ResMut<Corps>) {
    for t in lus.read() {
        corps.deposer(t.pos, t.nombre, tick.0);
    }
}

crate::sauvegarde::format::sauver_struct!(CorpsDeTile { cases, version });
crate::sauvegarde::format::sauver_struct!(Corps { tiles, tombes });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cases_de_10_m() {
        assert_eq!(case([-500.0, -500.0]), Some(0));
        assert_eq!(case([-490.1, -500.0]), Some(0));
        assert_eq!(case([-490.0, -490.0]), Some(101));
        assert_eq!(case([499.9, 499.9]), Some(9_999));
        assert_eq!(case([500.0, 0.0]), None);
    }

    #[test]
    fn deposer_puis_enlever() {
        let t = TileId { ix: 3, iy: 4 };
        let p = Pos { tile: t, local: [1.0, 2.0] };
        let mut c = Corps::default();
        c.deposer(p, 3, 10);
        c.deposer(Pos { tile: t, local: [4.0, 9.0] }, 2, 11);
        assert_eq!((c.en(p), c.total(), c.tombes, c.tiles[&t].version), (5, 5, 5, 11));
        assert_eq!(c.enlever(p, 7, 12), 5);
        assert_eq!((c.en(p), c.total(), c.tiles[&t].version), (0, 0, 12));
        // Vidée, la tile reste connue : le client apprendra qu'elle n'a plus de corps.
        assert!(c.tiles[&t].cases.is_empty());
        assert_eq!(c.enlever(p, 1, 13), 0);
        assert_eq!(c.tiles[&t].version, 12);
    }
}
