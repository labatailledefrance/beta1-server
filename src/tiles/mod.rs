//! Tiles : publication, terrain, activation (A-01, P-04, H-06).
//!
//! Une tile s'active sur demande (message [`ActiverTile`]) : sa lecture et son
//! décodage partent en tâche de fond, et le résultat entre en service au tick
//! `demande + DELAI_ACTIVATION`, **que le tick attend** si le disque est lent.
//! Comme un commit à une hauteur de bloc fixée d'avance : le contenu du monde
//! à un tick donné ne dépend ni des threads, ni du disque, ni de la charge.
//!
//! Une tile active est une entité ([`TileActive`]) ; [`TilesActives`] les
//! range par `TileId`, pour tout parcours qui doit être déterministe.
//!
//! Le terrain d'une tile change quand une construction y est bâtie (B-05) : ses
//! cases perdent le passage ([`Bloquer`]). Le terrain est remplacé par une copie
//! modifiée ; les calculs en cours dans les threads gardent l'instantané qu'ils
//! ont pris, comme une lecture à une version donnée d'une base de données.
//!
//! Pour l'instant, les tiles actives sont celles du scénario ; viendront
//! l'activation par les unités, la désactivation et la sauvegarde (A-13).

pub mod publication;
pub mod terrain;

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task, block_on};

use beta1_common::geo::TileId;

use crate::app::{Phase, Tick};
pub use publication::Publication;
pub use terrain::Terrain;

/// Ticks entre la demande d'activation et la mise en service (0,5 s à 20 Hz).
pub const DELAI_ACTIVATION: u64 = 10;

/// Mise en service des tiles : un plugin qui réagit à une nouvelle tile active se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct MiseEnService;

/// Demande d'activation d'une tile.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiverTile(pub TileId);

/// Cases d'une tile qu'une construction bâtie occupe (B-05) : elles perdent le passage
/// des piétons et des zombies ; avec `vue`, elles coupent aussi la vue (élément plus
/// haut que l'œil). Appliqué en phase Tiles du tick suivant.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct Bloquer {
    /// Tile.
    pub tile: TileId,
    /// Indices des cases de 2 m (`j * 500 + i`).
    pub cases: Vec<u32>,
    /// Les cases coupent aussi la vue.
    pub vue: bool,
}

/// Tile active.
#[derive(Component, Debug, Clone)]
pub struct TileActive {
    /// Tile.
    pub id: TileId,
    /// Terrain, partagé ; remplacé par une copie quand une construction y est bâtie.
    pub terrain: Arc<Terrain>,
    /// Tick de mise en service.
    pub depuis: u64,
}

/// Tiles actives, triées : la seule façon déterministe de les parcourir.
#[derive(Resource, Default, Debug)]
pub struct TilesActives(pub BTreeMap<TileId, Entity>);

/// Publication lue (`None` : monde sans données, tout est mer).
#[derive(Resource, Clone)]
pub struct Donnees(pub Option<Arc<Publication>>);

/// Tiles du scénario, activées au premier tick.
#[derive(Resource, Clone, Default)]
struct TilesDuScenario(Vec<TileId>);

struct Chargement {
    pret_au: u64,
    tache: Task<Result<Terrain, String>>,
}

/// Chargements en cours, par tile.
#[derive(Resource, Default)]
pub struct Chargements(BTreeMap<TileId, Chargement>);

impl Chargements {
    /// Tiles en cours de lecture et leur tick de mise en service.
    pub fn en_cours(&self) -> Vec<(TileId, u64)> {
        self.0.iter().map(|(t, c)| (*t, c.pret_au)).collect()
    }
    /// Relance la lecture de `t`, mise en service à `pret_au` (reprise d'un instantané).
    pub fn relancer(&mut self, publication: Option<Arc<Publication>>, t: TileId, pret_au: u64) {
        let tache = IoTaskPool::get().spawn(async move { charger(publication.as_deref(), t) });
        self.0.insert(t, Chargement { pret_au, tache });
    }
}

/// Plugin des tiles.
pub struct TilesPlugin {
    /// Publication ouverte, ou aucune.
    pub publication: Option<Arc<Publication>>,
    /// Tiles actives au démarrage.
    pub scenario: Vec<TileId>,
}

impl Plugin for TilesPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<ActiverTile>()
            .add_message::<Bloquer>()
            .insert_resource(Donnees(self.publication.clone()))
            .insert_resource(TilesDuScenario(self.scenario.clone()))
            .init_resource::<TilesActives>()
            .init_resource::<Chargements>()
            .add_systems(FixedUpdate, demander_le_scenario.in_set(Phase::Entrees).run_if(premier_tick))
            .add_systems(
                FixedUpdate,
                (bloquer, lancer, mettre_en_service.in_set(MiseEnService)).chain().in_set(Phase::Tiles),
            );
    }
}

fn premier_tick(tick: Res<Tick>, depart: Res<crate::app::TickDeDepart>) -> bool {
    tick.0 == depart.0 + 1
}

fn demander_le_scenario(scenario: Res<TilesDuScenario>, mut demandes: MessageWriter<ActiverTile>) {
    demandes.write_batch(scenario.0.iter().map(|t| ActiverTile(*t)));
}

/// Ferme le passage des cases bâties, dans l'ordre des messages (une case fermée le reste).
fn bloquer(actives: Res<TilesActives>, mut lus: MessageReader<Bloquer>, mut tiles: Query<&mut TileActive>) {
    for b in lus.read() {
        let Some(mut tile) = actives.0.get(&b.tile).and_then(|&e| tiles.get_mut(e).ok()) else { continue };
        fermer(Arc::make_mut(&mut tile.terrain), &b.cases, b.vue);
    }
}

/// Ferme le passage des `cases` du terrain (et la vue, avec `vue`).
pub fn fermer(terrain: &mut Terrain, cases: &[u32], vue: bool) {
    for &c in cases {
        let Some(p) = terrain.passage.get_mut(c as usize) else { continue };
        *p &= !(terrain::P_PIETON | terrain::P_ZOMBIE);
        if vue {
            *p |= terrain::P_BATI;
        }
    }
}

/// Lance la lecture des tiles demandées, ni actives ni déjà en chargement.
fn lancer(
    tick: Res<Tick>,
    donnees: Res<Donnees>,
    actives: Res<TilesActives>,
    mut chargements: ResMut<Chargements>,
    mut demandes: MessageReader<ActiverTile>,
) {
    for &ActiverTile(t) in demandes.read() {
        if actives.0.contains_key(&t) || chargements.0.contains_key(&t) {
            continue;
        }
        let publication = donnees.0.clone();
        let tache = IoTaskPool::get().spawn(async move { charger(publication.as_deref(), t) });
        chargements.0.insert(t, Chargement { pret_au: tick.0 + DELAI_ACTIVATION, tache });
    }
}

/// Lit et décode une tile (tâche de fond).
pub fn charger(publication: Option<&Publication>, t: TileId) -> Result<Terrain, String> {
    let octets = match publication {
        Some(p) => p.lire(t).map_err(|e| e.to_string())?,
        None => None,
    };
    match octets {
        Some(b) => Terrain::decoder(t, &b).map_err(|e| format!("tile ({}, {}) : {e}", t.ix, t.iy)),
        None => Ok(Terrain::mer(t)),
    }
}

/// Met en service, dans l'ordre des tiles, celles dont le tick est venu ; attend leur lecture au besoin.
fn mettre_en_service(
    tick: Res<Tick>,
    mut chargements: ResMut<Chargements>,
    mut actives: ResMut<TilesActives>,
    mut commands: Commands,
    mut sortie: MessageWriter<AppExit>,
) {
    let prets: Vec<TileId> = chargements.0.iter().filter(|(_, c)| c.pret_au <= tick.0).map(|(t, _)| *t).collect();
    for t in prets {
        let Some(c) = chargements.0.remove(&t) else { continue };
        match block_on(c.tache) {
            Ok(terrain) => {
                let e = commands.spawn(TileActive { id: t, terrain: Arc::new(terrain), depuis: tick.0 }).id();
                actives.0.insert(t, e);
            }
            Err(e) => {
                // Une publication contrôlée ne devrait jamais en arriver là : on s'arrête
                // plutôt que de simuler un monde différent de celui des données.
                error!("{e}");
                sortie.write(AppExit::error());
            }
        }
    }
}
