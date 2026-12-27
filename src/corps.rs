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
//!
//! **Décontamination** (A-16) : une personne apte qui a l'ordre `Decontaminer` et se tient
//! sur sa case ramasse les corps, au débit des règles de santé ; chaque corps ramassé va au
//! tas, au centre de la zone ([`CorpsRamasses`]) : un dépôt au sol de corps, que la
//! logistique tient et que les camions chargent ensuite vers une fosse ou un incinérateur. Il use un sac mortuaire de qui
//! le prend ([`CorpsPris`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{CASE_CORPS, CASES_CORPS};

use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::logistique::Service;

/// Des corps tombent à cet endroit.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Tombe {
    /// Où.
    pub pos: Pos,
    /// Combien.
    pub nombre: u16,
}

/// Des corps ramassés vont au tas de la zone (phase Logistique) : la logistique les y pose.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct CorpsRamasses {
    /// Centre de la zone, où est le tas.
    pub zone: Pos,
    /// Combien.
    pub nombre: u16,
}

/// Une personne a ramassé un corps (phase Logistique) : elle y use un sac mortuaire, si elle en a
/// ([`crate::sante`]) ; affectée à un site de traitement, elle le porte ([`crate::unites::traitement`]).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CorpsPris {
    /// Numéro de l'unité.
    pub unite: u32,
}

/// Ramassage des corps (phase Logistique, avant le service des dépôts).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ramassage;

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

    /// Cases qui ont des corps à moins de `rayon` m de `zone` (au plus une tile) : leur centre,
    /// et leur nombre de corps ; par tile, puis par case.
    pub fn autour(&self, zone: Pos, rayon: f32) -> impl Iterator<Item = (Pos, u16)> {
        let voisines = (-1..=1).flat_map(|di| (-1..=1).map(move |dj| (di, dj)));
        voisines
            .map(move |(di, dj)| TileId { ix: zone.tile.ix + di, iy: zone.tile.iy + dj })
            .filter_map(|t| self.tiles.get(&t).map(|c| (t, c)))
            .flat_map(|(tile, c)| c.cases.iter().map(move |(&k, &n)| (centre(tile, k), n)))
            .filter(move |(p, _)| p.distance(zone) <= rayon)
    }

    /// Corps des cases que touche le carré de demi-côté `demi` m (moins d'une tile) autour de `p`.
    pub fn alentour(&self, p: Pos, demi: f32) -> u32 {
        let g = CASES_CORPS as i32;
        let bornes = |x: f32| [x - demi, x + demi].map(|x| ((x + 500.0) / CASE_CORPS).floor() as i32);
        let ([i0, i1], [j0, j1]) = (bornes(p.local[0]), bornes(p.local[1]));
        let mut total = 0;
        for dy in j0.div_euclid(g)..=j1.div_euclid(g) {
            for dx in i0.div_euclid(g)..=i1.div_euclid(g) {
                let Some(c) = self.tiles.get(&TileId { ix: p.tile.ix + dx, iy: p.tile.iy + dy }) else { continue };
                let (a, b) = ((i0 - dx * g).max(0), (i1 - dx * g).min(g - 1));
                for j in (j0 - dy * g).max(0)..=(j1 - dy * g).min(g - 1) {
                    let rangee = c.cases.range((j * g + a) as u16..=(j * g + b) as u16);
                    total += rangee.map(|(_, &n)| u32::from(n)).sum::<u32>();
                }
            }
        }
        total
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

/// Centre de la case `k` de la tile.
fn centre(tile: TileId, k: u16) -> Pos {
    let (i, j) = (usize::from(k) % CASES_CORPS, usize::from(k) / CASES_CORPS);
    Pos { tile, local: [(i as f32 + 0.5) * CASE_CORPS - 500.0, (j as f32 + 0.5) * CASE_CORPS - 500.0] }
}

/// Indice de la case de 10 m d'une position locale (m, centrée sur la tile).
pub fn case(local: [f32; 2]) -> Option<u16> {
    let (i, j) = ((local[0] + 500.0) / CASE_CORPS, (local[1] + 500.0) / CASE_CORPS);
    let g = CASES_CORPS as f32;
    ((0.0..g).contains(&i) && (0.0..g).contains(&j)).then(|| (j as usize * CASES_CORPS + i as usize) as u16)
}

/// Une unité qui ramasse des corps là où elle est (phase Logistique, à chaque période de santé,
/// avant le ramassage) : le plugin des unités, qui connaît ses ordres et sa santé, l'annonce.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Ramasseur {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Zone qu'elle décontamine (A-16) ; `None` : elle cherche un corps pour un site de traitement.
    pub zone: Option<Pos>,
    /// Où elle ramasse.
    pub but: Pos,
}

/// Comptage des corps tombés (phase Nettoyage) : qui écrit [`Tombe`] en Nettoyage se range avant.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Comptage;

/// Plugin des corps.
pub struct CorpsPlugin;

impl Plugin for CorpsPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Corps>("corps").inscrire_messages::<CorpsPris>("corps.pris");
        app.add_message::<Tombe>()
            .add_message::<Ramasseur>()
            .add_message::<CorpsRamasses>()
            .init_resource::<Corps>()
            .add_systems(FixedUpdate, compter.in_set(Phase::Nettoyage).in_set(Comptage))
            .add_systems(FixedUpdate, ramasser.in_set(Phase::Logistique).in_set(Ramassage).before(Service));
    }
}

/// Compte les corps tombés à ce tick, dans l'ordre des messages.
fn compter(tick: Res<Tick>, mut lus: MessageReader<Tombe>, mut corps: ResMut<Corps>) {
    for t in lus.read() {
        corps.deposer(t.pos, t.nombre, tick.0);
    }
}

/// Une fois par seconde, ceux qui ramassent des corps sur leur case ([`Ramasseur`]), par numéro
/// croissant : chacun un corps avec la chance que donne le débit des règles de santé. Ceux qui
/// décontaminent les mettent en tas ([`CorpsRamasses`]) ; ceux d'un site de traitement les portent
/// ensuite. Chacun l'annonce ([`CorpsPris`]).
fn ramasser(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    mut lus: MessageReader<Ramasseur>,
    mut corps: ResMut<Corps>,
    mut ramasses: MessageWriter<CorpsRamasses>,
    mut pris: MessageWriter<CorpsPris>,
) {
    let mut liste: Vec<(u32, Option<Pos>, Pos)> = lus.read().map(|r| (r.unite, r.zone, r.but)).collect();
    if !tick.0.is_multiple_of(crate::sante::PERIODE) {
        return;
    }
    let Some(r) = catalogue.sante() else { return };
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let chance = r.debit_decontamination * crate::sante::PERIODE as f32
        / (60.0 * beta1_common::protocol::TICKS_PER_SECOND as f32);
    liste.sort_unstable_by_key(|x| x.0);
    for (numero, zone, b) in liste {
        let x = beta1_common::rng::uniform(beta1_common::rng::hash3(graine ^ 0x434f_5250, u64::from(numero), tick.0));
        if x < chance && corps.enlever(b, 1, tick.0) > 0 {
            pris.write(CorpsPris { unite: numero });
            if let Some(zone) = zone {
                ramasses.write(CorpsRamasses { zone, nombre: 1 });
            }
        }
    }
}

crate::etat::format::sauver_struct!(CorpsPris { unite });
crate::etat::format::sauver_struct!(CorpsDeTile { cases, version });
crate::etat::format::sauver_struct!(Corps { tiles, tombes });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corps_alentour() {
        let t = TileId { ix: 146, iy: 6837 };
        let en = |x: f32, y: f32| Pos { tile: t, local: [x, y] };
        let mut c = Corps::default();
        for p in [en(495.0, 0.0), en(-495.0, 0.0), en(495.0, 60.0)] {
            c.deposer(p, 3, 1);
        }
        // Dans la tile voisine.
        c.deposer(Pos { tile: TileId { ix: 147, ..t }, local: [-495.0, 0.0] }, 5, 1);
        assert_eq!(c.alentour(en(480.0, 0.0), 50.0), 8);
        assert_eq!(c.alentour(en(480.0, 30.0), 50.0), 11);
        assert_eq!(c.alentour(en(0.0, 0.0), 50.0), 0);
    }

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
