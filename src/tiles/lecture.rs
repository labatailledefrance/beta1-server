//! Terrains lus sans activer leur tile (A-01, H-02).
//!
//! Le calcul d'un itinéraire a besoin du terrain autour du but, où qu'il soit : sur quelle case
//! s'arrêter, par où y venir. Activer ces tiles pour cela seul y ferait naître leurs zombies :
//! un ordre donné loin coûterait des milliers d'agents pendant une minute, et montrerait à travers
//! le brouillard de guerre ce qui s'y trouve. Une demande [`LireTile`] ne prend donc que le
//! terrain : lu en tâche de fond, en service au tick `demande + DELAI_ACTIVATION` comme une tile
//! active, oublié [`DELAI_OUBLI`] après sa dernière demande.
//!
//! Ce terrain vaut celui d'une tile active : marée, ponts détruits et constructions bâties y
//! changent les cases. Les constructions déjà bâties s'y referment au tick qui suit la lecture
//! (message [`FermerLu`]) : il n'est donné qu'à partir de là ([`TerrainsLus::terrain`]).
//!
//! Au plus [`TERRAINS_LUS_MAX`] à la fois : qui demande regarde d'abord s'il reste de la place
//! ([`TerrainsLus::places`]) et attend son tour sinon.

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::IoTaskPool;

use beta1_common::codec::Reader;
use beta1_common::geo::TileId;

use super::{
    Bloquer, Chargement, DELAI_ACTIVATION, Debloquer, Donnees, Gravats, PontsTombes, Terrain, TileActive, TilesActives,
    a_la_maree, autour, charger,
};
use crate::app::Tick;
use crate::etat::{Section, lire};
use crate::meteo::Horloge;

/// Ticks sans demande au bout desquels un terrain lu est oublié : 3 s.
pub const DELAI_OUBLI: u64 = crate::app::secondes(3);
/// Terrains lus au plus à la fois, lectures en cours comprises : de l'ordre du mégaoctet chacun.
pub const TERRAINS_LUS_MAX: usize = 256;

/// Demande du terrain d'une tile, sans l'activer ; pour un terrain déjà lu, elle le garde.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LireTile(pub TileId);

/// Cases d'un terrain qui vient d'être lu que des constructions déjà bâties ferment (B-05) : le
/// domaine des constructions l'écrit, appliqué au tick suivant. À part de [`Bloquer`], qui
/// annonce un changement du monde : ici, rien n'a changé.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct FermerLu(pub Bloquer);

/// Terrain d'une tile lue sans être activée.
struct Lu {
    terrain: Arc<Terrain>,
    /// Tick de mise en service.
    depuis: u64,
    /// Tick de la dernière demande.
    requis: u64,
}

/// Terrains lus sans activer leur tile, et lectures en cours.
#[derive(Resource, Default)]
pub struct TerrainsLus {
    lus: BTreeMap<TileId, Lu>,
    lectures: BTreeMap<TileId, Chargement>,
}

impl TerrainsLus {
    /// Le terrain de `t` au tick `tick`, s'il est lu et que ses constructions y sont.
    pub fn terrain(&self, t: TileId, tick: u64) -> Option<&Arc<Terrain>> {
        self.lus.get(&t).filter(|l| l.depuis < tick).map(|l| &l.terrain)
    }
    /// Tous les terrains que [`TerrainsLus::terrain`] donne au tick `tick`, dans l'ordre des tiles.
    pub fn terrains(&self, tick: u64) -> impl Iterator<Item = (TileId, &Arc<Terrain>)> {
        self.lus.iter().filter(move |(_, l)| l.depuis < tick).map(|(t, l)| (*t, &l.terrain))
    }
    /// Le terrain de `t` est lu, ou va l'être.
    pub fn connu(&self, t: TileId) -> bool {
        self.lus.contains_key(&t) || self.lectures.contains_key(&t)
    }
    /// Terrains que l'on peut encore demander.
    pub fn places(&self) -> usize {
        TERRAINS_LUS_MAX.saturating_sub(self.lus.len() + self.lectures.len())
    }
    /// Tiles dont le terrain est entré en service au tick `tick`.
    pub fn neufs(&self, tick: u64) -> impl Iterator<Item = TileId> {
        self.lus.iter().filter(move |(_, l)| l.depuis == tick).map(|(t, _)| *t)
    }
    /// Change le terrain de `t`, s'il est lu.
    pub(super) fn changer(&mut self, t: TileId, f: impl FnOnce(&mut Terrain)) {
        if let Some(l) = self.lus.get_mut(&t) {
            f(Arc::make_mut(&mut l.terrain));
        }
    }
    /// Terrains lus, à changer sur place, dans l'ordre des tiles.
    pub(super) fn tous_mut(&mut self) -> impl Iterator<Item = (TileId, &mut Arc<Terrain>)> {
        self.lus.iter_mut().map(|(t, l)| (*t, &mut l.terrain))
    }
    /// Ferme des cases d'un terrain relu à la reprise d'un instantané (constructions bâties).
    pub fn refermer(&mut self, t: TileId, cases: &[u32], obstacle: super::terrain::Obstacle) {
        self.changer(t, |x| x.fermer(cases, obstacle));
    }
    /// Lance la lecture de `t`, en service au tick `pret_au`.
    fn lancer(&mut self, donnees: &Donnees, t: TileId, pret_au: u64) {
        let publication = donnees.0.clone();
        let tache = IoTaskPool::get().spawn(async move { charger(publication.as_deref(), t) });
        self.lectures.insert(t, Chargement { pret_au, tache });
    }
}

/// Les terrains connus, de tiles actives ou lues, et de quoi en faire lire d'autres.
#[derive(SystemParam)]
pub struct Terrains<'w, 's> {
    tick: Res<'w, Tick>,
    actives: Res<'w, TilesActives>,
    tiles: Query<'w, 's, &'static TileActive>,
    lus: Res<'w, TerrainsLus>,
    lire: MessageWriter<'w, LireTile>,
}

impl Terrains<'_, '_> {
    /// Terrain de `t`, si sa tile est active ou lue.
    pub fn terrain(&self, t: TileId) -> Option<&Terrain> {
        match self.actives.0.get(&t) {
            Some(&e) => self.tiles.get(e).ok().map(|x| &*x.terrain),
            None => self.lus.terrain(t, self.tick.0).map(|x| &**x),
        }
    }
    /// Demande le terrain de `t`, s'il y a de la place : il sera là quelques ticks plus tard.
    pub fn demander(&mut self, t: TileId) {
        if self.lus.connu(t) || self.lus.places() > 0 {
            self.lire.write(LireTile(t));
        }
    }
    /// Les terrains de `t` et de ses voisines sont là ; sinon, ceux qui manquent sont demandés,
    /// s'il y a de la place pour tous (deux demandes à moitié servies s'attendraient sans fin).
    pub fn autour_lus(&mut self, t: TileId) -> bool {
        if autour(t).all(|x| self.terrain(x).is_some()) {
            return true;
        }
        let a_lire: Vec<TileId> = autour(t).filter(|x| !self.actives.0.contains_key(x)).collect();
        if a_lire.iter().filter(|x| !self.lus.connu(**x)).count() <= self.lus.places() {
            self.lire.write_batch(a_lire.into_iter().map(LireTile));
        }
        false
    }
}

/// Garde les terrains demandés, lance la lecture des autres tant qu'il y a de la place, oublie
/// ceux que plus rien ne demande et ceux dont la tile est devenue active.
pub(super) fn demander(
    tick: Res<Tick>,
    donnees: Res<Donnees>,
    actives: Res<TilesActives>,
    mut lus: ResMut<TerrainsLus>,
    mut demandes: MessageReader<LireTile>,
) {
    for &LireTile(t) in demandes.read() {
        if let Some(l) = lus.lus.get_mut(&t) {
            l.requis = tick.0;
        } else if !actives.0.contains_key(&t) && !lus.connu(t) && lus.places() > 0 {
            lus.lancer(&donnees, t, tick.0 + DELAI_ACTIVATION);
        }
    }
    if !lus.lus.is_empty() {
        lus.lus.retain(|t, l| tick.0.saturating_sub(l.requis) < DELAI_OUBLI && !actives.0.contains_key(t));
    }
}

/// Applique aux terrains lus les cases que des constructions déjà bâties y ferment, puis celles
/// que d'autres rouvrent, et ferment, depuis : dans cet ordre, une construction détruite au tick
/// même où son terrain est lu ne le referme pas.
pub(super) fn bloquer(
    mut lus: ResMut<TerrainsLus>,
    mut disparues: MessageReader<Debloquer>,
    mut baties: MessageReader<Bloquer>,
    mut deja: MessageReader<FermerLu>,
) {
    for FermerLu(b) in deja.read() {
        lus.changer(b.tile, |x| b.appliquer(x));
    }
    for d in disparues.read() {
        lus.changer(d.tile, |x| d.appliquer(x));
    }
    for b in baties.read() {
        lus.changer(b.tile, |x| b.appliquer(x));
    }
}

/// Met en service les terrains dont le tick est venu, avec la marée de la dernière minute, les ponts
/// détruits et les gravats ; attend leur lecture au besoin.
pub(super) fn mettre_en_service(
    tick: Res<Tick>,
    horloge: Res<Horloge>,
    donnees: Res<Donnees>,
    (tombes, gravats): (Res<PontsTombes>, Res<Gravats>),
    mut lus: ResMut<TerrainsLus>,
    mut sortie: MessageWriter<AppExit>,
) {
    let prets: Vec<TileId> = lus.lectures.iter().filter(|(_, c)| c.pret_au <= tick.0).map(|(t, _)| *t).collect();
    for t in prets {
        let Some(c) = lus.lectures.remove(&t) else { continue };
        match crate::telemetrie::attendre("terrain", c.tache) {
            Ok(mut terrain) => {
                a_la_maree(&mut terrain, &donnees, &horloge, tick.0);
                terrain.ponts_detruits(&tombes.0);
                gravats.poser(&mut terrain);
                lus.lus.insert(t, Lu { terrain: Arc::new(terrain), depuis: tick.0, requis: tick.0 });
            }
            Err(e) => {
                // Comme pour une tile active : une publication contrôlée ne devrait jamais en
                // arriver là.
                error!("{e}");
                sortie.write(AppExit::error());
            }
        }
    }
}

/// Terrains lus (tile, tick de mise en service, dernière demande) et lectures en cours (tile, tick
/// de mise en service) : leur contenu se relit.
pub(super) fn relever(lus: Res<TerrainsLus>) -> Section {
    Section::de(&(
        lus.lus.iter().map(|(t, l)| (*t, l.depuis, l.requis)).collect::<Vec<_>>(),
        lus.lectures.iter().map(|(t, c)| (*t, c.pret_au)).collect::<Vec<_>>(),
    ))
}

/// Relit tout de suite les terrains de l'instantané, relance les lectures pour le même tick. La
/// marée revient au premier tick, les constructions à leur propre reprise.
pub(super) fn reprendre(world: &mut World, r: &mut Reader) -> Result<(), String> {
    let donnees = world.resource::<Donnees>().clone();
    let (lus, lectures) = lire::<(Vec<(TileId, u64, u64)>, Vec<(TileId, u64)>)>(r)?;
    let mut repris = TerrainsLus::default();
    for (t, depuis, requis) in lus {
        let mut terrain = charger(donnees.0.as_deref(), t)?;
        terrain.ponts_detruits(&world.resource::<PontsTombes>().0);
        world.resource::<Gravats>().poser(&mut terrain);
        repris.lus.insert(t, Lu { terrain: Arc::new(terrain), depuis, requis });
    }
    for (t, pret_au) in lectures {
        repris.lancer(&donnees, t, pret_au);
    }
    world.insert_resource(repris);
    Ok(())
}

crate::etat::format::sauver_newtype!(LireTile);
crate::etat::format::sauver_newtype!(FermerLu);
