//! Mairies en ruine (B-02, A-14) : une mairie dont le bâtiment brûle ou s'effondre ne sert plus à rien,
//! jusqu'à ce qu'on le rebâtisse.
//!
//! La BD TOPO ne donne que le centre de la zone « Mairie » : son bâtiment est le plus proche
//! ([`batiments::le_plus_proche`]). Quand il est perdu ([`BatimentPerdu`]), sa porte et ses murs se lisent
//! dans la publication en tâche de fond, rendue à un tick fixé ([`ATTENTE`]). La mairie est alors en ruine
//! ([`Ruines`]) : son dépôt n'est plus utilisable ([`crate::logistique`]) et son stock reste dessous.
//!
//! Un chantier de reconstruction ([`Remise::Mairie`]) se pose devant sa porte. Achevé, le bâtiment se dresse
//! de nouveau, intact, ses gravats dégagés, et la mairie se reprend comme une autre.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use beta1_common::catalogue::Remise;
use beta1_common::emprise::Emprise;
use beta1_common::geo::{Pos, TileId};
use beta1_common::gravats;

use crate::app::{Phase, Tick, secondes};
use crate::batiments::{self, BatimentPerdu, BatimentRebati, Effondrements, FeuxBatiments};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::explosions::RemiseFaite;
use crate::logistique::Depot;
use crate::tiles::terrain::{P_BATI, centre_de_case};
use crate::tiles::{Bloquer, Debloquer, Donnees, Fermeture, Publication, Rouverture, autour, charger};

/// Délai entre la perte du bâtiment et la mise en ruine de la mairie (ticks).
const ATTENTE: u64 = secondes(2);

/// Cases de 2 m, par tile.
type Cases = BTreeMap<TileId, Vec<u32>>;

/// Le bâtiment perdu d'une mairie.
#[derive(Debug, Clone, PartialEq)]
pub struct Ruine {
    /// Tile qui le possède.
    pub tile: TileId,
    /// Son identifiant.
    pub batiment: u64,
    /// Devant sa porte : où se pose le chantier de sa reconstruction.
    pub porte: Pos,
    /// Cases de ses murs et de ses pièces, quand il était debout.
    pub murs: Cases,
    /// Cases que couvrent ses gravats, s'il s'est effondré.
    pub gravats: Cases,
}

/// Mairies en ruine.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Ruines {
    /// Par numéro du dépôt de la mairie.
    pub mairies: BTreeMap<u32, Ruine>,
    /// Bâtiments perdus dont la ruine reste à lire : (tick de sa mise en service, dépôt).
    a_lire: BTreeMap<(u64, u32), (TileId, u64)>,
}

impl Ruines {
    /// Dépôt de la mairie en ruine dont la porte est sous l'emprise.
    pub fn sous(&self, e: &Emprise) -> Option<u32> {
        self.mairies.iter().find(|(_, r)| e.contient(r.porte, 0.0)).map(|(n, _)| *n)
    }
}

/// Lectures en cours (hors de l'état sauvé : une lecture perdue se refait au tick de sa mise en service).
#[derive(Resource, Default)]
pub struct Lectures(BTreeMap<u32, Task<Ruine>>);

/// Plugin des mairies.
pub struct MairiesPlugin;

impl Plugin for MairiesPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Ruines>("mairies.ruines")
            .init_resource::<Ruines>()
            .init_resource::<Lectures>()
            .add_systems(
                FixedUpdate,
                // Leurs cases s'ouvrent et se ferment après celles des effondrements du même tick.
                (ruiner, rebatir).chain().in_set(Phase::Nettoyage).after(Effondrements),
            );
    }
}

/// Lance la lecture des mairies dont le bâtiment vient d'être perdu ; met en ruine celles dont le tick est
/// venu.
fn ruiner(
    (tick, catalogue, donnees): (Res<Tick>, Res<Catalogue>, Res<Donnees>),
    feux: Res<FeuxBatiments>,
    depots: Query<&Depot>,
    mut perdus: MessageReader<BatimentPerdu>,
    mut ruines: ResMut<Ruines>,
    mut lectures: ResMut<Lectures>,
) {
    let etalement = catalogue.gravats().map_or(0.0, |r| r.etalement);
    let perdus: BTreeSet<(TileId, u64)> = perdus.read().map(|p| (p.tile, p.batiment)).collect();
    if !perdus.is_empty() {
        let tiles: BTreeSet<TileId> = perdus.iter().flat_map(|(t, _)| autour(*t)).collect();
        let debout = |d: &&Depot| d.mairie && tiles.contains(&d.pos.tile) && !ruines.mairies.contains_key(&d.numero);
        let perdue = |d: &Depot| batiments::le_plus_proche(&feux, d.pos).filter(|b| perdus.contains(b));
        let tombees: BTreeMap<u32, (TileId, u64)> =
            depots.iter().filter(debout).filter_map(|d| Some((d.numero, perdue(d)?))).collect();
        for (n, batiment) in tombees {
            let publication = donnees.0.clone();
            let tache = async move { lire(publication.as_deref(), batiment, etalement) };
            lectures.0.insert(n, AsyncComputeTaskPool::get().spawn(tache));
            ruines.a_lire.insert((tick.0 + ATTENTE, n), batiment);
        }
    }
    while ruines.a_lire.first_key_value().is_some_and(|((quand, _), _)| *quand <= tick.0) {
        let Some(((_, n), batiment)) = ruines.a_lire.pop_first() else { break };
        let ruine = match lectures.0.remove(&n) {
            Some(tache) => crate::telemetrie::attendre("mairies", tache),
            None => lire(donnees.0.as_deref(), batiment, etalement),
        };
        info!("mairie {n} en ruine");
        ruines.mairies.insert(n, ruine);
    }
}

/// Lit dans la publication la porte du bâtiment, ses murs, et ce que ses gravats couvrent.
fn lire(publication: Option<&Publication>, (tile, batiment): (TileId, u64), etalement: f32) -> Ruine {
    let bats = batiments::souffle::lire_batiments(publication, tile);
    let mut gravats = Cases::new();
    if let Some(rang) = bats.iter().position(|b| b.id == batiment) {
        for (t, k) in gravats::cases(tile, &bats, rang, etalement) {
            gravats.entry(t).or_default().push(k);
        }
    }
    let milieu = |k: &Vec<u32>| k.get(k.len() / 2).map(|&k| centre_de_case(tile, k as usize));
    let mut porte = gravats.get(&tile).and_then(milieu).unwrap_or(Pos { tile, local: [0.0; 2] });
    let mut murs = Cases::new();
    for (&t, cases) in &gravats {
        // Le terrain de la tile a déjà été lu, ou le sera : une tile illisible arrête le serveur ailleurs.
        let Ok(terrain) = charger(publication, t, None) else { continue };
        if let Some(b) = terrain.batiment(batiment).filter(|_| t == tile) {
            porte = Pos { tile, local: b.porte };
        }
        murs.insert(t, cases.iter().copied().filter(|&k| terrain.passage[k as usize] & P_BATI != 0).collect());
    }
    Ruine { tile, batiment, porte, murs, gravats }
}

/// Les mairies dont la reconstruction s'achève se dressent de nouveau.
fn rebatir(
    mut faites: MessageReader<RemiseFaite>,
    mut ruines: ResMut<Ruines>,
    mut rebatis: MessageWriter<BatimentRebati>,
    (mut debloquer, mut bloquer): (MessageWriter<Debloquer>, MessageWriter<Bloquer>),
) {
    for f in faites.read().filter(|f| f.quoi == Remise::Mairie) {
        let Some((n, r)) = ruines.sous(&f.emprise).and_then(|n| ruines.mairies.remove_entry(&n)) else { continue };
        info!("mairie {n} rebâtie");
        rebatis.write(BatimentRebati { tile: r.tile, batiment: r.batiment });
        debloquer.write_batch(r.gravats.into_iter().map(|(tile, cases)| Debloquer {
            tile,
            cases,
            de: Rouverture::Gravats,
        }));
        bloquer.write_batch(r.murs.into_iter().map(|(tile, cases)| Bloquer { tile, cases, par: Fermeture::Murs }));
    }
}

crate::etat::format::sauver_struct!(Ruine { tile, batiment, porte, murs, gravats });
crate::etat::format::sauver_struct!(Ruines { mairies, a_lire });
