//! Unités amies (UNITS.md, D-01, D-02).
//!
//! Une entité par unité : elles sont des centaines, pas des millions comme les
//! zombies. Chaque unité porte :
//!
//! - [`Unite`] : identité, changements rares (numéro, type, groupe, rang) ;
//! - [`Mobile`] : position, cap, vitesse, écrits à chaque tick ;
//! - [`Ordre`] : l'**état désiré**, que seul un ordre d'un joueur change ;
//! - [`Intention`] : ce que l'unité veut faire à ce tick.
//!
//! Comme un controller Kubernetes, l'unité compare à chaque tick l'état
//! observé à l'état désiré et agit pour s'en rapprocher (phase Decision) ;
//! l'état désiré reste en place une fois atteint : poussée hors de sa
//! position, l'unité y revient. Sans ordre, elle tient sa position (D-02).
//!
//! Les groupes du scénario sont déployés quand leur tile entre en service :
//! chaque membre sur la case praticable à pied la plus proche du point donné.

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::tile::sections::GRID;

use crate::app::{Phase, ScenarioEnCours};
use crate::catalogue::{Catalogue, GroupeInitial, IdUnite};
use crate::tiles::terrain::{CASE, P_EAU, P_PIETON, Terrain, case};
use crate::tiles::{MiseEnService, TileActive, TilesActives};
use crate::zombies::DT;

/// Rayon de recherche d'une case praticable autour du point de déploiement (cases de 2 m).
const RAYON_DEPLOIEMENT: i32 = 50;
/// Distance sous laquelle le but est atteint (m).
const ARRIVEE: f32 = 0.05;
/// Lissage de la vitesse observée (fraction par tick).
const LISSAGE: f32 = 0.25;

/// Identité d'une unité.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unite {
    /// Numéro unique dans le monde, dans l'ordre de création : il ordonne le hash d'état.
    pub numero: u32,
    /// Type (catalogue).
    pub genre: IdUnite,
    /// Numéro du groupe (D-01).
    pub groupe: u32,
    /// Rang dans l'ordre de commandement du groupe (0 : le chef).
    pub rang: u16,
}

/// Position et mouvement, mis à jour ensemble à chaque tick.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Mobile {
    /// Position.
    pub pos: Pos,
    /// Cap (radians, 0 vers l'est).
    pub cap: f32,
    /// Vitesse lissée (m/s), celle que voit un observateur.
    pub vitesse: [f32; 2],
}

/// État désiré de l'unité (D-02) : un seul ordre à la fois, le dernier l'emporte.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub enum Ordre {
    /// Tenir sa position et se défendre (sans ordre).
    #[default]
    Tenir,
    /// Rejoindre un point et y rester.
    Rejoindre {
        /// Point à rejoindre.
        but: Pos,
    },
}

/// Ce que l'unité fait à ce tick, décidé en phase Decision.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct Intention {
    /// Vitesse voulue (m/s).
    pub vitesse: [f32; 2],
}

/// Groupes du scénario pas encore déployés : (numéro du groupe, groupe).
#[derive(Resource, Debug, Clone, Default)]
pub struct GroupesEnAttente(pub Vec<(u32, GroupeInitial)>);

/// Prochain numéro d'unité.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct ProchaineUnite(pub u32);

/// Plugin des unités.
pub struct UnitesPlugin;

impl Plugin for UnitesPlugin {
    fn build(&self, app: &mut App) {
        let groupes = app
            .world()
            .resource::<ScenarioEnCours>()
            .0
            .as_ref()
            .map(|s| s.groupes.iter().cloned().enumerate().map(|(k, g)| (k as u32, g)).collect())
            .unwrap_or_default();
        app.insert_resource(GroupesEnAttente(groupes))
            .init_resource::<ProchaineUnite>()
            .add_systems(FixedUpdate, deployer.in_set(Phase::Tiles).after(MiseEnService))
            .add_systems(FixedUpdate, reconcilier.in_set(Phase::Decision))
            .add_systems(FixedUpdate, avancer.in_set(Phase::Mouvement));
    }
}

/// Tiles où le scénario place des groupes : à activer dès le départ.
pub fn tiles_des_groupes(groupes: &[GroupeInitial]) -> Vec<TileId> {
    groupes.iter().map(|g| g.position.tile).collect()
}

/// Déploie les groupes dont la tile vient d'entrer en service, dans l'ordre du scénario.
fn deployer(
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut attente: ResMut<GroupesEnAttente>,
    mut prochain: ResMut<ProchaineUnite>,
    mut commands: Commands,
) {
    if attente.0.is_empty() {
        return;
    }
    let mut restants = Vec::new();
    for (numero, g) in std::mem::take(&mut attente.0) {
        let Some(tile) = actives.0.get(&g.position.tile).and_then(|&e| tiles.get(e).ok()) else {
            restants.push((numero, g));
            continue;
        };
        let places = places_a_pied(&tile.terrain, g.position, g.membres.len());
        for (rang, (&genre, pos)) in g.membres.iter().zip(places).enumerate() {
            if catalogue.unite(genre).is_none() {
                continue;
            }
            let unite = Unite { numero: prochain.0, genre, groupe: numero, rang: rang as u16 };
            prochain.0 += 1;
            commands.spawn((unite, Mobile { pos, cap: 0.0, vitesse: [0.0; 2] }, Ordre::Tenir, Intention::default()));
        }
        info!(
            "groupe {numero} déployé : {} unités en ({}, {})",
            g.membres.len(),
            g.position.tile.ix,
            g.position.tile.iy
        );
    }
    attente.0 = restants;
}

/// `n` places sur des cases praticables à pied, hors de l'eau, les plus proches
/// de `centre` (spirale carrée, ordre fixe). Faute de cases (hors des données),
/// en ligne derrière le centre, une case par membre.
pub fn places_a_pied(terrain: &Terrain, centre: Pos, n: usize) -> Vec<Pos> {
    let mut places = Vec::with_capacity(n);
    if let Some(k) = case(centre.local) {
        let (i0, j0) = ((k % GRID) as i32, (k / GRID) as i32);
        'anneaux: for r in 0..=RAYON_DEPLOIEMENT {
            for (di, dj) in anneau(r) {
                let (i, j) = (i0 + di, j0 + dj);
                if !(0..GRID as i32).contains(&i) || !(0..GRID as i32).contains(&j) {
                    continue;
                }
                let p = terrain.passage(i as usize, j as usize);
                if p & P_PIETON != 0 && p & P_EAU == 0 {
                    let local = [(i as f32 + 0.5) * CASE - 500.0, (j as f32 + 0.5) * CASE - 500.0];
                    places.push(Pos { tile: centre.tile, local });
                    if places.len() == n {
                        break 'anneaux;
                    }
                }
            }
        }
    }
    while places.len() < n {
        let k = places.len() as f32;
        places.push(centre.offset([0.0, -k * CASE]));
    }
    places
}

/// Cases de l'anneau carré de rayon `r`, dans un ordre fixe.
fn anneau(r: i32) -> Vec<(i32, i32)> {
    if r == 0 {
        return vec![(0, 0)];
    }
    let mut c = Vec::with_capacity(8 * r as usize);
    for d in -r..r {
        c.push((d, -r));
        c.push((r, d));
        c.push((-d, r));
        c.push((-r, -d));
    }
    c
}

/// Boucle de réconciliation : de l'ordre (état désiré) à l'intention de ce tick.
fn reconcilier(catalogue: Res<Catalogue>, mut unites: Query<(&Unite, &Mobile, &Ordre, &mut Intention)>) {
    for (u, m, ordre, mut intention) in &mut unites {
        let Some(t) = catalogue.unite(u.genre) else { continue };
        let vitesse = match *ordre {
            Ordre::Tenir => [0.0; 2],
            Ordre::Rejoindre { but } => {
                let v = m.pos.vector_to(but);
                let d = (v[0] * v[0] + v[1] * v[1]).sqrt();
                if d < ARRIVEE {
                    [0.0; 2]
                } else {
                    // Sans dépasser le but en un tick.
                    let s = t.vitesse_marche.min(d / DT) / d;
                    [v[0] * s, v[1] * s]
                }
            }
        };
        if intention.vitesse != vitesse {
            intention.vitesse = vitesse;
        }
    }
}

/// Déplacement : l'intention appliquée pendant un tick.
fn avancer(mut unites: Query<(&Intention, &mut Mobile)>) {
    for (i, mut m) in &mut unites {
        let v = i.vitesse;
        if v == [0.0; 2] && m.vitesse == [0.0; 2] {
            continue;
        }
        if v != [0.0; 2] {
            m.pos = m.pos.offset([v[0] * DT, v[1] * DT]);
            m.cap = v[1].atan2(v[0]);
        }
        let l = |a: f32, b: f32| {
            let x = a + (b - a) * LISSAGE;
            if x.abs() < 1e-3 { 0.0 } else { x }
        };
        m.vitesse = [l(m.vitesse[0], v[0]), l(m.vitesse[1], v[1])];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anneaux_sans_doublon() {
        let mut vues = std::collections::BTreeSet::new();
        for r in 0..5 {
            let a = anneau(r);
            assert_eq!(a.len(), if r == 0 { 1 } else { 8 * r as usize });
            for c in a {
                assert_eq!(c.0.abs().max(c.1.abs()), r);
                assert!(vues.insert(c));
            }
        }
    }

    #[test]
    fn places_en_mer_en_ligne() {
        let t = TileId { ix: 146, iy: 6837 };
        let p = places_a_pied(&Terrain::mer(t), Pos { tile: t, local: [0.0; 2] }, 3);
        assert_eq!(p.len(), 3);
        assert_eq!(p[2].local, [0.0, -4.0]);
    }
}
