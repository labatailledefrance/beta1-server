//! Arbres abattus par le souffle des explosions (B-04, G-05) : couchés en éventail depuis le point zéro,
//! ils barrent le passage comme des gravats (B-05).
//!
//! Les arbres ne sont ni stockés ni transmis : [`beta1_common::arbres`] les sème d'après l'occupation du
//! sol, au serveur comme chez les clients. On ne retient que la **recette**, tile par tile : les souffles
//! qui en ont abattu, dans l'ordre ([`Abattis`]). Chacun en tire les mêmes arbres couchés, comme on
//! rejoue un journal de transactions.
//!
//! Une tile compte des dizaines de milliers d'arbres : leur chute se calcule en tâche de fond. Une fois
//! le front passé, le calcul part à un tick fixé, une tile après l'autre, et ses cases se ferment à un
//! tick fixé aussi ([`CALCUL`]), que la simulation attend au besoin. Un souffle qui arrive pendant le
//! calcul d'une tile attend le suivant : sous un tir d'artillerie, une tile n'est refaite qu'une fois par
//! [`CALCUL`]. Les cases barrées passent par le domaine des tiles, avec les gravats des bâtiments
//! ([`crate::tiles::Gravats`]) : routes coupées, zombies qui les escaladent, déblaiement par le génie.

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use beta1_common::arbres::{barrees, coucher, portee, semer};
use beta1_common::catalogue::{TypeEssence, TypePeuplement};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{MAX_SOUFFLES_TILE, SouffleArbres};
use beta1_common::surcharges::Grilles;
use beta1_common::tile::sections::{self, Network};
use beta1_common::tile::{self, SectionId};

use crate::app::{Tick, secondes, ticks_de};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::explosions::{Eclair, Effets};
use crate::tiles::publication::Publication;
use crate::tiles::terrain::{Obstacle, a_pied};
use crate::tiles::{self, Bloquer, Donnees, Fermeture};

/// Délai entre le passage du front au milieu d'une tile et la fermeture des cases sous ses arbres, au
/// moins (ticks) : le temps qu'ils se couchent.
const CHUTE: u64 = secondes(2);
/// Dont celui laissé au calcul de la tile (ticks).
const CALCUL: u64 = secondes(1);
/// Tiles dont le calcul part au même tick, au plus : une explosion nucléaire en touche des centaines, et
/// une forêt couchée change des dizaines de milliers de cases.
const PAR_TICK: usize = 1;

/// Souffles qui ont abattu des arbres d'une tile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AbattisTile {
    /// Tick du dernier changement.
    pub version: u64,
    /// Dans l'ordre où ils les ont couchés, [`MAX_SOUFFLES_TILE`] au plus.
    pub souffles: Vec<SouffleArbres>,
}

/// Arbres abattus de toutes les tiles, actives ou non.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Abattis {
    /// Par tile.
    pub tiles: BTreeMap<TileId, AbattisTile>,
    /// Tick du dernier changement, toutes tiles.
    pub version: u64,
}

/// Souffles dont les arbres ne sont pas encore au sol.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Chutes {
    /// En route ou en attente, par tile : tick à partir duquel le calcul peut partir, souffle.
    a_venir: BTreeMap<TileId, Vec<(u64, SouffleArbres)>>,
    /// En calcul : tick de leur chute et tile.
    en_cours: BTreeMap<(u64, TileId), Vec<SouffleArbres>>,
}

/// Leurs calculs (hors de l'état sauvé : un calcul perdu se refait au tick de sa chute).
#[derive(Resource, Default)]
pub struct Calculs(BTreeMap<(u64, TileId), Task<Abattus>>);

/// Plugin des arbres.
pub struct ArbresPlugin;

impl Plugin for ArbresPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Abattis>("arbres.abattis").inscrire_ressource::<Chutes>("arbres.chutes");
        app.init_resource::<Abattis>()
            .init_resource::<Chutes>()
            .init_resource::<Calculs>()
            .add_systems(FixedUpdate, (noter, tomber, lancer).chain().in_set(Effets));
    }
}

/// Les explosions de ce tick : leur souffle est en route vers les tiles dont il peut abattre des arbres.
fn noter(
    catalogue: Res<Catalogue>,
    donnees: Res<Donnees>,
    mut eclairs: MessageReader<Eclair>,
    mut chutes: ResMut<Chutes>,
) {
    for Eclair(x) in eclairs.read() {
        let souffle = SouffleArbres::new(x.pos, &x.loi);
        let rayon = portee(&souffle, catalogue.essences());
        if rayon <= 0.0 {
            continue;
        }
        for t in x.tiles(rayon).into_iter().filter(|t| donnees.0.as_ref().is_some_and(|p| p.contient(*t))) {
            let front = x.loi.arrivee(x.pos.distance(Pos { tile: t, local: [0.0; 2] }));
            let depart = x.tick + ticks_de(front) + CHUTE - CALCUL;
            chutes.a_venir.entry(t).or_default().push((depart, souffle));
        }
    }
}

/// Les arbres dont le tick est venu sont au sol : leur souffle entre dans la recette de la tile, leurs
/// cases se ferment.
fn tomber(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    donnees: Res<Donnees>,
    mut chutes: ResMut<Chutes>,
    mut calculs: ResMut<Calculs>,
    mut abattis: ResMut<Abattis>,
    mut bloquer: MessageWriter<Bloquer>,
) {
    while chutes.en_cours.first_key_value().is_some_and(|((quand, _), _)| *quand <= tick.0) {
        let Some((cle, souffles)) = chutes.en_cours.pop_first() else { break };
        let t = cle.1;
        let a = match calculs.0.remove(&cle) {
            Some(tache) => crate::telemetrie::attendre("arbres", tache),
            None => Entree::new(&catalogue, &donnees, &abattis, t, souffles).calculer(),
        };
        if a.souffles.is_empty() {
            continue;
        }
        let nb: usize = a.cases.values().map(Vec::len).sum();
        info!(ix = t.ix, iy = t.iy, "tile : {} arbres abattus, {nb} cases barrées", a.arbres);
        let tile = abattis.tiles.entry(t).or_default();
        tile.souffles.extend(a.souffles);
        tile.version = tick.0;
        abattis.version = tick.0;
        let Some(par) = catalogue.gravats().map(|r| Fermeture::Gravats(Obstacle::des_gravats(r))) else { continue };
        bloquer.write_batch(a.cases.into_iter().map(|(tile, cases)| Bloquer { tile, cases, par }));
    }
}

/// Lance le calcul des tiles que le front a passées, la plus ancienne d'abord, une seule fois par tile à
/// la fois : la recette dont il part est alors complète.
fn lancer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    donnees: Res<Donnees>,
    abattis: Res<Abattis>,
    mut chutes: ResMut<Chutes>,
    mut calculs: ResMut<Calculs>,
) {
    if chutes.a_venir.is_empty() {
        return;
    }
    for t in chutes.pretes(tick.0) {
        let souffles = chutes.partir(t, tick.0);
        let cle = (tick.0 + CALCUL, t);
        let entree = Entree::new(&catalogue, &donnees, &abattis, t, souffles.clone());
        calculs.0.insert(cle, AsyncComputeTaskPool::get().spawn(async move { entree.calculer() }));
        chutes.en_cours.insert(cle, souffles);
    }
}

impl Chutes {
    /// Tiles dont le calcul part au tick `tick`, [`PAR_TICK`] au plus.
    fn pretes(&self, tick: u64) -> Vec<TileId> {
        let en_calcul = |t: &TileId| self.en_cours.keys().any(|(_, x)| x == t);
        let mut v: Vec<(u64, TileId)> = self
            .a_venir
            .iter()
            .filter_map(|(t, v)| Some((v.iter().map(|(depart, _)| *depart).min()?, *t)))
            .filter(|(depart, t)| *depart <= tick && !en_calcul(t))
            .collect();
        v.sort_unstable();
        v.into_iter().take(PAR_TICK).map(|(_, t)| t).collect()
    }

    /// Retire et rend les souffles qui ont passé la tile `t` au tick `tick`, dans l'ordre des explosions ;
    /// ceux qui sont encore en route restent.
    fn partir(&mut self, t: TileId, tick: u64) -> Vec<SouffleArbres> {
        let tous = self.a_venir.remove(&t).unwrap_or_default();
        let (passes, en_route): (Vec<_>, Vec<_>) = tous.into_iter().partition(|(depart, _)| *depart <= tick);
        if !en_route.is_empty() {
            self.a_venir.insert(t, en_route);
        }
        passes.into_iter().map(|(_, s)| s).collect()
    }
}

/// Ce que le calcul d'une tile prend avec lui.
struct Entree {
    publication: Option<Arc<Publication>>,
    essences: Vec<TypeEssence>,
    peuplements: Vec<TypePeuplement>,
    tile: TileId,
    /// Souffles qui y ont déjà abattu des arbres.
    deja: Vec<SouffleArbres>,
    /// Ceux qui viennent d'y passer.
    souffles: Vec<SouffleArbres>,
}

/// Ce que des souffles ont abattu sur une tile.
#[derive(Debug, Default, PartialEq)]
struct Abattus {
    /// Ceux qui ont abattu un arbre au moins.
    souffles: Vec<SouffleArbres>,
    /// Arbres abattus.
    arbres: usize,
    /// Cases praticables que barrent leurs troncs, par tile, croissantes.
    cases: BTreeMap<TileId, Vec<u32>>,
}

impl Entree {
    fn new(
        catalogue: &Catalogue,
        donnees: &Donnees,
        abattis: &Abattis,
        tile: TileId,
        mut souffles: Vec<SouffleArbres>,
    ) -> Entree {
        let deja = abattis.tiles.get(&tile).map(|a| a.souffles.clone()).unwrap_or_default();
        souffles.truncate(MAX_SOUFFLES_TILE.saturating_sub(deja.len()));
        Entree {
            publication: donnees.0.clone(),
            essences: catalogue.essences().to_vec(),
            peuplements: catalogue.peuplements().to_vec(),
            tile,
            deja,
            souffles,
        }
    }

    /// Le calcul (tâche de fond) : sème la tile, rejoue sa recette, puis couche ce que les nouveaux
    /// souffles abattent. Il ne dépend que de ce qu'il a pris.
    fn calculer(self) -> Abattus {
        let mut a = Abattus::default();
        if self.souffles.is_empty() {
            return a;
        }
        let Some((occupation, reseau)) = lire(self.publication.as_deref(), self.tile) else { return a };
        let arbres = semer(self.tile, &occupation, reseau.as_ref(), &self.peuplements);
        let mut couches = vec![None; arbres.len()];
        for s in &self.deja {
            coucher(s, self.tile, &arbres, &self.essences, &mut couches);
        }
        let mut cases = Vec::new();
        for s in &self.souffles {
            let tombes = coucher(s, self.tile, &arbres, &self.essences, &mut couches);
            if tombes.is_empty() {
                continue;
            }
            a.souffles.push(*s);
            a.arbres += tombes.len();
            for k in tombes.into_iter().map(|k| k as usize) {
                let Some(sens) = couches[k] else { continue };
                cases.extend(barrees(self.tile, &arbres[k], sens, &self.essences));
            }
        }
        cases.sort_unstable();
        cases.dedup();
        for (t, k) in cases {
            a.cases.entry(t).or_default().push(k);
        }
        // Un tronc ne ferme que ce qu'on passe à pied : ni l'eau, ni un bâtiment.
        a.cases.retain(|t, cases| {
            let Ok(terrain) = tiles::charger(self.publication.as_deref(), *t, None) else { return false };
            cases.retain(|&k| terrain.passage.get(k as usize).is_some_and(|p| a_pied(*p)));
            !cases.is_empty()
        });
        a
    }
}

/// Occupation du sol et réseau de la tile `t`, ce dont ses arbres sont semés.
fn lire(p: Option<&Publication>, t: TileId) -> Option<(Vec<u8>, Option<Network>)> {
    let p = p?;
    let octets = p.lire(t).ok().flatten()?;
    let tl = tile::decode(&octets, true).ok()?;
    let section = |id| tl.section(id).ok().flatten();
    let occupation = sections::occupation(&section(SectionId::Occupation)?).ok()?.to_vec();
    // Rien ne pousse sous un bâtiment ajouté.
    let mut g = Grilles { occupation, franchissable: None, exclues: None };
    if let Some(r) = p.retouche(t) {
        r.batir(&mut g);
    }
    Some((g.occupation, section(SectionId::Network).and_then(|b| sections::network(&b).ok())))
}

crate::etat::format::sauver_struct!(SouffleArbres { pied, kt, hauteur });
crate::etat::format::sauver_struct!(AbattisTile { version, souffles });
crate::etat::format::sauver_struct!(Abattis { tiles, version });
crate::etat::format::sauver_struct!(Chutes { a_venir, en_cours });

#[cfg(test)]
mod tests {
    use super::*;

    const A: TileId = TileId { ix: 146, iy: 6837 };
    const B: TileId = TileId { ix: 147, iy: 6837 };

    fn souffle(x: f32) -> SouffleArbres {
        SouffleArbres { pied: Pos { tile: A, local: [x, 0.0] }, kt: 1.0, hauteur: 0.0 }
    }

    #[test]
    fn une_tile_a_la_fois_les_souffles_dans_leur_ordre() {
        let mut c = Chutes::default();
        c.a_venir.insert(A, vec![(30, souffle(1.0)), (12, souffle(2.0)), (10, souffle(3.0))]);
        c.a_venir.insert(B, vec![(11, souffle(4.0))]);
        assert!(c.pretes(9).is_empty(), "le front n'est pas passé");
        // Celle qui attend depuis le plus longtemps, avec tous les souffles déjà passés.
        assert_eq!(c.pretes(12), [A]);
        let partis = c.partir(A, 12);
        assert_eq!(partis, [souffle(2.0), souffle(3.0)]);
        assert_eq!(c.a_venir[&A], [(30, souffle(1.0))], "encore en route");
        c.en_cours.insert((12 + CALCUL, A), partis);
        assert_eq!(c.pretes(13), [B]);
        c.partir(B, 13);
        // Le souffle suivant attend la fin du calcul en cours.
        assert!(c.pretes(30).is_empty());
        c.en_cours.clear();
        assert_eq!(c.pretes(30), [A]);
    }

    #[test]
    fn sans_publication_rien_ne_tombe() {
        let entree = |souffles| Entree {
            publication: None,
            essences: Vec::new(),
            peuplements: Vec::new(),
            tile: A,
            deja: Vec::new(),
            souffles,
        };
        assert_eq!(entree(vec![souffle(0.0)]).calculer(), Abattus::default());
        assert_eq!(entree(Vec::new()).calculer(), Abattus::default());
    }
}
