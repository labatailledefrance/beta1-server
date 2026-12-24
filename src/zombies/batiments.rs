//! Zombies et bâtiments occupés (B-02, ZOMBIES.md).
//!
//! Un bâtiment où des humains sont entrés est, pour les zombies, **un seul point devant
//! sa porte** : ses occupants s'y tiennent ([`crate::unites::Dedans`]). Les zombies les y
//! voient par les fenêtres et les y entendent tirer ; un zombie qui arrive à la porte
//! **entre** au lieu de mordre ([`entrer`]) : il quitte la liste de sa tile pour celle
//! du bâtiment ([`ZombiesDedans`]). L'intérieur n'est pas simulé.
//!
//! Le combat à l'intérieur est **auto-résolu** chaque seconde : les occupants tirent
//! d'abord ([`crate::unites::combat::tirer_dedans`] : un coup qui abat écrit
//! [`AbattuDedans`], retiré ici par [`abattre`]), puis chaque zombie encore entré expose un
//! humain avec la chance `morsure_interieur` de son type ([`mordre`]) ; un humain exposé
//! devient zombie au bout du délai, comme dehors, devant la porte : il entre aussitôt
//! s'il reste des humains.
//!
//! Un bâtiment perdu (brûlé ou effondré) emporte les zombies qui y étaient entrés ([`perir`]).
//!
//! Quand un bâtiment n'a plus d'humains (morts, zombifiés ou sortis), ses zombies en
//! **sortent aussitôt**, devant la porte, en chasse ([`sortir`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::rng::{hash3, uniform};

use super::{Etat, ProchainZombie, Zombie, Zombies};
use crate::app::{ScenarioEnCours, Tick};
use crate::batiments::BatimentPerdu;
use crate::catalogue::{Catalogue, IdZombie};
use crate::tiles::terrain;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{Dedans, Mobile, Mordue, Unite};

/// Période du combat intérieur (ticks) : 1 s.
pub const PERIODE: u64 = crate::app::secondes(1);

/// Zombies entrés dans chaque bâtiment occupé, par (tile, bâtiment), dans l'ordre d'entrée.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct ZombiesDedans(pub BTreeMap<(TileId, u64), Vec<IdZombie>>);

impl ZombiesDedans {
    /// Zombies entrés dans le bâtiment.
    pub fn nombre(&self, tile: TileId, batiment: u64) -> u32 {
        self.0.get(&(tile, batiment)).map_or(0, |v| v.len() as u32)
    }
}

/// Un occupant a abattu un zombie entré dans son bâtiment (phase Combat).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbattuDedans {
    /// Tile qui possède le bâtiment.
    pub tile: TileId,
    /// Identifiant du bâtiment.
    pub batiment: u64,
    /// Numéro du tireur.
    pub tireur: u32,
}

/// Bâtiments occupés : (tile, bâtiment) → devant la porte.
fn portes(occupants: &Query<(&Unite, &Mobile, &Dedans)>) -> BTreeMap<(TileId, u64), Pos> {
    occupants.iter().map(|(_, m, d)| ((d.tile, d.batiment), m.pos)).collect()
}

/// Les zombies arrivés devant la porte d'un bâtiment occupé y entrent, bâtiment par
/// bâtiment, dans l'ordre des tiles puis de leurs listes.
pub fn entrer(
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    occupants: Query<(&Unite, &Mobile, &Dedans)>,
    mut tiles: Query<&mut Zombies>,
    mut dedans: ResMut<ZombiesDedans>,
) {
    let portes = portes(&occupants);
    if portes.is_empty() {
        return;
    }
    let rayon = catalogue.zombies().iter().map(|z| z.rayon_contact).fold(0.0f32, f32::max);
    for (cle, porte) in portes {
        let mut voisines = Vec::new();
        for dy in -1..=1 {
            for dx in -1..=1 {
                let t = TileId { ix: porte.tile.ix + dx, iy: porte.tile.iy + dy };
                let c = Pos { tile: t, local: [0.0; 2] }.vector_to(porte);
                if c[0].abs() < 500.0 + rayon && c[1].abs() < 500.0 + rayon {
                    voisines.push(t);
                }
            }
        }
        voisines.sort_unstable();
        for t in voisines {
            let Some(mut z) = actives.0.get(&t).and_then(|&e| tiles.get_mut(e).ok()) else { continue };
            let entres: Vec<usize> = z
                .liste
                .iter()
                .enumerate()
                .filter(|(_, x)| {
                    let tz = &catalogue.zombies()[x.genre.0 as usize];
                    Pos { tile: t, local: x.local }.distance(porte) < tz.rayon_contact
                })
                .map(|(k, _)| k)
                .collect();
            if entres.is_empty() {
                continue;
            }
            let liste = dedans.0.entry(cle).or_default();
            for &k in entres.iter().rev() {
                let x = z.liste.remove(k);
                if let Some(c) = terrain::case(x.local) {
                    z.occupation[c] = z.occupation[c].saturating_sub(1);
                }
                liste.push(x.genre);
            }
        }
    }
}

/// Retire les zombies abattus à l'intérieur, dans l'ordre des messages : un corps devant
/// la porte, compté avec les autres abattus.
pub fn abattre(
    occupants: Query<(&Unite, &Mobile, &Dedans)>,
    mut lus: MessageReader<AbattuDedans>,
    mut dedans: ResMut<ZombiesDedans>,
    mut compte: ResMut<super::chasse::Abattus>,
    mut tombes: MessageWriter<crate::corps::Tombe>,
) {
    let abattus: Vec<AbattuDedans> = lus.read().copied().collect();
    if abattus.is_empty() {
        return;
    }
    let portes = portes(&occupants);
    for a in abattus {
        let Some(liste) = dedans.0.get_mut(&(a.tile, a.batiment)) else { continue };
        if liste.pop().is_none() {
            continue;
        }
        if let Some(&pos) = portes.get(&(a.tile, a.batiment)) {
            tombes.write(crate::corps::Tombe { pos, nombre: 1 });
        }
        compte.0 += 1;
    }
}

/// Les zombies entrés dans un bâtiment perdu à ce tick y meurent avec ses occupants : leurs corps
/// sont devant la porte, comptés avec les autres abattus.
pub fn perir(
    occupants: Query<(&Unite, &Mobile, &Dedans)>,
    mut lus: MessageReader<BatimentPerdu>,
    mut dedans: ResMut<ZombiesDedans>,
    mut compte: ResMut<super::chasse::Abattus>,
    mut tombes: MessageWriter<crate::corps::Tombe>,
) {
    let perdus: Vec<(TileId, u64)> = lus.read().map(|b| (b.tile, b.batiment)).collect();
    if perdus.is_empty() || dedans.0.is_empty() {
        return;
    }
    let portes = portes(&occupants);
    for cle in perdus {
        let Some(liste) = dedans.0.remove(&cle).filter(|l| !l.is_empty()) else { continue };
        if let Some(&pos) = portes.get(&cle) {
            tombes.write(crate::corps::Tombe { pos, nombre: liste.len() as u16 });
        }
        compte.0 += liste.len() as u64;
    }
}

/// Une fois par seconde, chaque zombie entré expose un humain du bâtiment, avec la chance
/// `morsure_interieur` de son type ; la victime est tirée parmi les occupants pas encore
/// mordus. Le hasard est un hachage de (graine, bâtiment, tick, rang du zombie).
pub fn mordre(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    dedans: Res<ZombiesDedans>,
    occupants: Query<(&Unite, &Dedans), Without<Mordue>>,
    mut morsures: MessageWriter<super::chasse::Morsure>,
) {
    if !tick.0.is_multiple_of(PERIODE) || dedans.0.is_empty() {
        return;
    }
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut par_batiment: BTreeMap<(TileId, u64), Vec<u32>> = BTreeMap::new();
    for (u, d) in &occupants {
        par_batiment.entry((d.tile, d.batiment)).or_default().push(u.numero);
    }
    for ((t, b), zombies) in &dedans.0 {
        let Some(victimes) = par_batiment.get_mut(&(*t, *b)) else { continue };
        victimes.sort_unstable();
        let cle = hash3(*b, t.ix as u32 as u64, t.iy as u32 as u64);
        for (k, g) in zombies.iter().enumerate() {
            if victimes.is_empty() {
                break;
            }
            let p = catalogue.zombie(*g).map_or(0.0, |z| z.morsure_interieur);
            let tirage = hash3(graine ^ 0xB0_7E, cle, tick.0.wrapping_mul(1 << 20) ^ k as u64);
            if uniform(tirage) >= p {
                continue;
            }
            let i = (uniform(hash3(tirage, 1, 0)) * victimes.len() as f32) as usize;
            let unite = victimes.remove(i.min(victimes.len() - 1));
            morsures.write(super::chasse::Morsure { unite, genre: *g });
        }
    }
}

/// Les zombies d'un bâtiment qui n'a plus d'humains en sortent, devant sa porte, en chasse.
#[allow(clippy::too_many_arguments)]
pub fn sortir(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    terrains: Query<&TileActive>,
    occupants: Query<&Dedans>,
    mut dedans: ResMut<ZombiesDedans>,
    mut prochain: ResMut<ProchainZombie>,
    mut tiles: Query<&mut Zombies>,
) {
    if dedans.0.is_empty() {
        return;
    }
    let occupes: std::collections::BTreeSet<(TileId, u64)> = occupants.iter().map(|d| (d.tile, d.batiment)).collect();
    let vides: Vec<(TileId, u64)> = dedans.0.keys().filter(|k| !occupes.contains(k)).copied().collect();
    for (t, b) in vides {
        let Some(zombies) = dedans.0.remove(&(t, b)) else { continue };
        let Some(&e) = actives.0.get(&t) else { continue };
        let Some(porte) = terrains.get(e).ok().and_then(|x| x.terrain.batiment(b).map(|b| b.porte)) else { continue };
        let Ok(mut zs) = tiles.get_mut(e) else { continue };
        let Some(c) = terrain::case(porte) else { continue };
        for g in zombies {
            let tz = &catalogue.zombies()[g.0 as usize];
            let id = prochain.0;
            prochain.0 = prochain.0.wrapping_add(1);
            zs.occupation[c] = zs.occupation[c].saturating_add(1);
            let mut z = Zombie::new(id, g, porte, 0.0);
            (z.etat, z.but, z.alerte, z.fin) =
                (Etat::Chasse, Pos { tile: t, local: porte }, tick.0, tick.0 + u64::from(tz.memoire_proie));
            zs.liste.push(z);
        }
    }
}
