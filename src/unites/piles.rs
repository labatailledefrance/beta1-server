//! Les constructions, retrouvées par leur numéro et par leur pile : une FOB en a des milliers, qui ne bougent jamais. Leur
//! rangement est gardé d'un tick à l'autre, et refait quand l'une est posée ou disparaît.

use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;

use super::evitement::cellule;
use crate::constructions::{Construction, EMPILE};

/// Côté d'une cellule (m) : une pile se retrouve au mètre.
const COTE: f64 = 1.0;

/// Les constructions, et leur rangement.
#[derive(SystemParam)]
pub(super) struct Chantiers<'w, 's> {
    constructions: Query<'w, 's, (Entity, &'static Construction)>,
    posees: Query<'w, 's, (), Added<Construction>>,
    disparues: RemovedComponents<'w, 's, Construction>,
    rangees: Local<'s, Rangees>,
}

#[derive(Debug, Default)]
struct Rangees {
    par_numero: HashMap<u32, Entity>,
    piles: HashMap<[i64; 2], Vec<Entity>>,
}

impl Chantiers<'_, '_> {
    /// Tient le rangement à jour : à chaque passage du système, même s'il n'a rien à chercher.
    pub(super) fn suivre(&mut self) {
        // Toutes lues : celles de ce tick ne comptent plus au suivant.
        let disparues = self.disparues.read().count();
        if disparues == 0 && self.posees.is_empty() {
            return;
        }
        let Rangees { par_numero, piles } = &mut *self.rangees;
        par_numero.clear();
        piles.clear();
        for (e, c) in &self.constructions {
            par_numero.insert(c.numero, e);
            piles.entry(cellule(c.pos, COTE)).or_default().push(e);
        }
    }

    /// Celle de ce numéro.
    pub(super) fn construction(&self, numero: u32) -> Option<&Construction> {
        self.lire(*self.rangees.par_numero.get(&numero)?)
    }

    /// Celles qui peuvent être de la pile de `c`, elle comprise, dans un ordre quelconque.
    pub(super) fn pile(&self, c: &Construction) -> impl Iterator<Item = &Construction> {
        let n = (f64::from(EMPILE) / COTE).ceil() as i64;
        let [x, y] = cellule(c.pos, COTE);
        (-n..=n)
            .flat_map(move |dy| (-n..=n).map(move |dx| [x + dx, y + dy]))
            .filter_map(move |c| self.rangees.piles.get(&c))
            .flatten()
            .filter_map(move |e| self.lire(*e))
    }

    /// Toutes, par numéro croissant.
    pub(super) fn toutes(&self) -> Vec<&Construction> {
        let mut toutes: Vec<&Construction> = self.constructions.iter().map(|x| x.1).collect();
        toutes.sort_unstable_by_key(|c| c.numero);
        toutes
    }

    fn lire(&self, e: Entity) -> Option<&Construction> {
        self.constructions.get(e).ok().map(|x| x.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use beta1_common::geo::{Pos, TileId};

    /// Ce que le système a lu : la pile de la construction 1, par numéros croissants, et toutes les constructions.
    #[derive(Resource, Debug, Default, PartialEq)]
    struct Lu(Vec<u32>, Vec<u32>);

    fn lire(mut chantiers: Chantiers, mut lu: ResMut<Lu>) {
        chantiers.suivre();
        let numeros = |v: Vec<&Construction>| v.iter().map(|c| c.numero).collect::<Vec<_>>();
        let mut pile = chantiers.construction(1).map_or(Vec::new(), |c| numeros(chantiers.pile(c).collect()));
        pile.sort_unstable();
        *lu = Lu(pile, numeros(chantiers.toutes()));
    }

    /// Le rangement suit ce qui est posé et ce qui disparaît, sans être refait entre-temps.
    #[test]
    fn suit_les_constructions() {
        let mods = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mods");
        let catalogue = crate::catalogue::charger(&mods, &["base".to_owned()]).unwrap();
        let genre = catalogue.id_construction("hesco").unwrap();
        let t = catalogue.construction(genre).unwrap();
        // Au bord d'une tile : la pile se retrouve de l'autre côté.
        let construction = |numero, x: f32, niveau| {
            let (ix, x) = if x > 500.0 { (141, x - 1000.0) } else { (140, x) };
            let pos = Pos { tile: TileId { ix, iy: 6828 }, local: [x, 0.0] };
            Construction::nouvelle(numero, (genre, t), (pos, 0, niveau), true)
        };
        let mut app = App::new();
        app.init_resource::<Lu>().add_systems(Update, lire);
        let lu = |app: &mut App| {
            app.update();
            std::mem::take(&mut *app.world_mut().resource_mut::<Lu>())
        };
        assert_eq!(lu(&mut app), Lu::default());
        let [_, haut] =
            [(1, 499.9, 0), (4, 499.95, 1)].map(|(n, x, k)| app.world_mut().spawn(construction(n, x, k)).id());
        app.world_mut().spawn(construction(2, 520.0, 0));
        assert_eq!(lu(&mut app), Lu(vec![1, 4], vec![1, 2, 4]));
        assert_eq!(lu(&mut app), Lu(vec![1, 4], vec![1, 2, 4]), "rien n'a changé");
        app.world_mut().spawn(construction(3, 500.1, 2));
        assert_eq!(lu(&mut app), Lu(vec![1, 3, 4], vec![1, 2, 3, 4]), "posée");
        app.world_mut().despawn(haut);
        assert_eq!(lu(&mut app), Lu(vec![1, 3], vec![1, 2, 3]), "disparue");
    }
}
