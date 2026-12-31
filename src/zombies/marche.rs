//! Marche des zombies (phase Mouvement) : ils errent, courent vers leur but, glissent le long des
//! obstacles, et passent d'une tile à l'autre.
//!
//! 1. [`marcher`] : chaque zombie choisit son pas, en parallèle par tranches de [`TRANCHE`]. Il n'y regarde que lui, le
//!    terrain et le champ : une horde de milliers de zombies dans une tile se partage entre les threads.
//! 2. Il le fait, en parallèle par tile, dans l'ordre de la sienne, selon la place que lui laissent les autres. Une tile ne
//!    lit et n'écrit que la sienne : comme des partitions d'une base, chacune a son seul rédacteur, et personne n'attend
//!    personne. Qui en sort s'arrête au bord et s'inscrit ([`Sortie`]).
//! 3. [`passer`], une tile après l'autre, dans leur ordre : ceux qui sortent entrent chez la voisine, s'il
//!    y a de la place.
//!
//! Le résultat ne dépend donc pas du nombre de threads.

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::rng::{hash3, uniform};

use super::entassement::{self, Grimpeur};
use super::migration::{self, Inertes};
use super::veille::{Eveil, Rythme};
use super::{Etat, PAR_CASE, Peuplee, SUR_PLACE, Stocks, Zombie, Zombies, champs, chasse, peuplees, rangees};
use crate::app::{DT, ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, TypeZombie};
use crate::corps::Corps;
use crate::paquets::en_parallele;
use crate::tiles::terrain::{self, P_ZOMBIE, Terrain};
use crate::tiles::{Donnees, TileActive, TilesActives};

/// Zombies d'une tile qui choisissent leur pas d'un seul tenant : assez pour qu'un thread de plus vaille la peine.
const TRANCHE: usize = 512;

/// Le pas que veut faire un zombie.
struct Pas {
    /// Son rang dans la liste de sa tile.
    rang: usize,
    /// Le pas (m), et les ticks qu'il couvre.
    pas: [f32; 2],
    duree: u32,
}

/// Des zombies qui se suivent dans la liste de leur tile, et les pas qu'ils veulent faire.
struct Tranche<'a> {
    tile: &'a TileActive,
    eveil: Eveil,
    /// Rang du premier.
    premier: usize,
    zombies: &'a mut [Zombie],
    pas: Vec<Pas>,
}

/// Un zombie passe dans une autre tile.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sortie {
    /// Son rang dans la liste de sa tile.
    rang: usize,
    arrivee: Pos,
    /// La case qu'il quitte.
    case: usize,
    /// Ce qu'il peut franchir de l'autre côté.
    grimpeur: Grimpeur,
}

/// Marche dans chaque tile. En veille profonde, un zombie ne fait un pas que quand vient son tour (A-01).
pub(super) fn marcher(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    champs: Res<champs::Champs>,
    corps: Res<Corps>,
    mut tiles: Query<(&TileActive, &mut Zombies)>,
) {
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let rythmes = Rythme::tous(catalogue.zombies());
    let mut tiles = peuplees(&mut tiles, |z| z.sorties.clear());
    let choix = crate::mesure!("marcher:choisir");
    let mut tranches: Vec<Tranche> = Vec::new();
    for (tile, z) in &mut tiles {
        let (tile, eveil) = (*tile, z.eveil);
        let suivantes = z.liste.chunks_mut(TRANCHE).enumerate();
        tranches.extend(suivantes.map(|(n, zombies)| Tranche {
            tile,
            eveil,
            premier: n * TRANCHE,
            zombies,
            pas: Vec::new(),
        }));
    }
    en_parallele(
        &mut tranches,
        SUR_PLACE,
        |x| x.zombies.len(),
        |x| {
            let champs = champs.dans(x.tile.id);
            for (k, zombie) in x.zombies.iter_mut().enumerate() {
                // Le genre vient du scénario, validé au chargement : toujours dans le catalogue.
                let genre = zombie.genre.0 as usize;
                let Some(duree) = rythmes[genre].pas(zombie, x.eveil, tick.0) else { continue };
                let tz = &catalogue.zombies()[genre];
                let (cap, pas) = match direction(zombie, tz, x.tile, &champs, (tick.0, graine)) {
                    Some(dir) => pas_de_course(zombie, tz, &x.tile.terrain, dir),
                    None => pas_d_errance(zombie, tz, &x.tile.terrain, (tick.0, duree), graine),
                };
                zombie.cap = cap;
                x.pas.push(Pas { rang: x.premier + k, pas, duree });
            }
        },
    );
    drop(choix);
    let _marche = crate::mesure!("marcher:avancer");
    let choisis: Vec<Vec<Pas>> = tranches.into_iter().map(|x| x.pas).collect();
    let mut choisis = choisis.into_iter();
    // Les pas de chaque tile, dans l'ordre de sa liste ; où personne n'en fait, il n'y a rien à faire.
    let mut tiles: Vec<(Peuplee, Vec<Pas>)> = tiles
        .into_iter()
        .map(|(tile, z)| {
            let n = z.liste.len().div_ceil(TRANCHE);
            ((tile, z), choisis.by_ref().take(n).flatten().collect())
        })
        .collect();
    tiles.retain(|(_, pas)| !pas.is_empty());
    en_parallele(
        &mut tiles,
        SUR_PLACE,
        |(_, pas)| pas.len(),
        |((tile, z), pas)| {
            let z = &mut **z;
            for p in pas.iter() {
                let zombie = &mut z.liste[p.rang];
                let tz = &catalogue.zombies()[zombie.genre.0 as usize];
                z.sorties.extend(avancer((p.rang, zombie), tz, (p.pas, p.duree), tile, &mut z.occupation, &corps));
            }
        },
    );
}

/// Direction de la course de `zombie` ; `None` : il erre. Loin du but, la pente du champ contourne les obstacles ;
/// près, ou hors du champ, tout droit.
fn direction(
    zombie: &mut Zombie,
    tz: &TypeZombie,
    tile: &TileActive,
    champs: &champs::Pages,
    (tick, graine): (u64, u64),
) -> Option<[f32; 2]> {
    if zombie.etat == Etat::Errance {
        return None;
    }
    let (dir, distance) = chasse::vers_le_but(zombie, tz, tile.id, tick)?;
    if distance < champs::DROIT {
        return Some(dir);
    }
    let pente = champs.pente(zombie.etat, zombie.local);
    Some(pente.map_or(dir, |pente| ecarter(pente, zombie, tz, tick, graine)))
}

/// Un zombie qui erre se détourne d'un obstacle, d'un bord fermé ou d'une case pleine. Celui qui court ou attend y reste
/// tourné vers son but.
fn se_detourner(zombie: &mut Zombie) {
    if zombie.etat == Etat::Errance {
        zombie.cap = (zombie.cap + 2.0) % std::f32::consts::TAU;
    }
}

/// Fait le pas `pas` (m), qui couvre `duree` ticks : entier, sinon en glissant le long d'un obstacle (x seul, puis y
/// seul), sinon il se détourne. Rend sa sortie s'il quitte la tile.
fn avancer(
    (rang, zombie): (usize, &mut Zombie),
    tz: &TypeZombie,
    (pas, duree): ([f32; 2], u32),
    tile: &TileActive,
    occupation: &mut [u8],
    corps: &Corps,
) -> Option<Sortie> {
    let terrain = &tile.terrain;
    let k0 = terrain::case(zombie.local)?;
    // Devant un obstacle : sa hauteur et le tas à son pied, le même pour les trois pas essayés.
    let mut devant: Option<Grimpeur> = None;
    let mut sortie = None;
    let mut fait = None;
    for essai in [pas, [pas[0], 0.0], [0.0, pas[1]]] {
        if essai == [0.0, 0.0] {
            continue;
        }
        let n = Pos { tile: tile.id, local: [zombie.local[0] + essai[0], zombie.local[1] + essai[1]] }.normalized();
        let mut grimpeur = || *devant.get_or_insert_with(|| Grimpeur::new(zombie, tile.id, terrain, occupation, corps));
        if n.tile != tile.id {
            sortie = Some(Sortie { rang, arrivee: n, case: k0, grimpeur: grimpeur() });
            fait = Some(essai);
            break;
        }
        let Some(k1) = terrain::case(n.local) else { continue };
        if (k1 != k0 && occupation[k1] >= PAR_CASE) || !entre(terrain, k1, tz, grimpeur) {
            continue;
        }
        occupation[k0] -= 1;
        occupation[k1] += 1;
        zombie.local = n.local;
        fait = Some(essai);
        break;
    }
    // Lissage sur une seconde environ (P-26) ; un pas d'une seconde l'est déjà.
    let neuf = if duree > 1 { 1.0 } else { 0.15 };
    let parcouru = fait.unwrap_or_default();
    for k in 0..2 {
        let v = parcouru[k] / (DT * duree as f32);
        zombie.vitesse[k] = zombie.vitesse[k] * (1.0 - neuf) + v * neuf;
    }
    if fait.is_none() {
        se_detourner(zombie);
    }
    sortie
}

/// Pas en errance, pour `duree` ticks : nouveau cap de temps en temps, tout droit devant soi. Rend son cap et
/// son pas.
fn pas_d_errance(
    z: &Zombie,
    tz: &TypeZombie,
    terrain: &Terrain,
    (tick, duree): (u64, u32),
    graine: u64,
) -> (f32, [f32; 2]) {
    let mut cap = z.cap;
    // Sa période de cap tombe pendant ce pas.
    if (z.id as u64 + tick) % (tz.periode_cap as u64) < u64::from(duree) {
        cap = uniform(hash3(graine, z.id as u64, tick)) * std::f32::consts::TAU;
    }
    let mut v = tz.vitesse_errance * entassement::allure(z, tz, terrain);
    // Chacun sa vitesse, de -écart à +écart.
    v *= 1.0 - tz.ecart_vitesse + 2.0 * tz.ecart_vitesse * (z.id % 64) as f32 / 64.0;
    let (s, c) = cap.sin_cos();
    let d = v * DT * duree as f32;
    (cap, [c * d, s * d])
}

/// Pente du champ mêlée à l'écart individuel du zombie (ZOMBIES.md, P-24) : un vecteur à lui,
/// réorienté à chaque période de cap, de poids `ecart_direction`. La foule s'étale au lieu
/// d'avancer en colonne, et descend toujours le champ (poids sous 1).
fn ecarter(pente: [f32; 2], z: &Zombie, tz: &TypeZombie, tick: u64, graine: u64) -> [f32; 2] {
    if tz.ecart_direction <= 0.0 {
        return pente;
    }
    let periode = u64::from(tz.periode_cap).max(1);
    let a =
        uniform(hash3(graine ^ 0xEC47, u64::from(z.id), (tick + u64::from(z.id)) / periode)) * std::f32::consts::TAU;
    let (s, c) = a.sin_cos();
    let v = [pente[0] + tz.ecart_direction * c, pente[1] + tz.ecart_direction * s];
    let n = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if n > 0.0 { [v[0] / n, v[1] / n] } else { pente }
}

/// Course dans la direction `dir` (unitaire, ou nulle : il attend) : son cap et son pas.
fn pas_de_course(z: &Zombie, tz: &TypeZombie, terrain: &Terrain, dir: [f32; 2]) -> (f32, [f32; 2]) {
    let mut v = tz.vitesse_course * entassement::allure(z, tz, terrain);
    v *= 1.0 - tz.ecart_vitesse + 2.0 * tz.ecart_vitesse * (z.id % 64) as f32 / 64.0;
    let cap = if dir == [0.0; 2] { z.cap } else { dir[1].atan2(dir[0]) };
    (cap, [dir[0] * v * DT, dir[1] * v * DT])
}

/// Un zombie entre-t-il sur la case `k` ? Praticable, ou fermée par un obstacle qu'il franchit
/// (A-05) ; `grimpeur` n'est calculé que devant un obstacle.
fn entre(terrain: &Terrain, k: usize, tz: &TypeZombie, grimpeur: impl FnOnce() -> Grimpeur) -> bool {
    terrain.passage[k] & P_ZOMBIE != 0 || terrain.fermees.get(&(k as u32)).is_some_and(|f| grimpeur().passe(f, tz))
}

/// Passages de tile, dans l'ordre des tiles de départ puis des zombies.
pub(super) fn passer(
    actives: Res<TilesActives>,
    catalogue: Res<Catalogue>,
    donnees: Res<Donnees>,
    (mut stocks, mut rangees): (ResMut<Stocks>, ResMut<rangees::Rangees>),
    mut tiles: Query<(&TileActive, &mut Zombies)>,
) {
    // Le genre vient du scénario, validé au chargement : toujours dans le catalogue.
    let type_de = |z: &Zombie| &catalogue.zombies()[z.genre.0 as usize];
    let mut sorties: Vec<(Entity, Sortie)> = Vec::new();
    for &e in actives.0.values() {
        if let Ok((_, z)) = tiles.get(e) {
            sorties.extend(z.sorties.iter().map(|s| (e, *s)));
        }
    }
    let mut partis: Vec<(Entity, usize)> = Vec::new();
    for (e, s) in &sorties {
        let arrivee = actives.0.get(&s.arrivee.tile).copied();
        let tz = tiles.get(*e).ok().and_then(|(_, z)| z.liste.get(s.rang)).map(type_de);
        let place = arrivee.zip(tz).and_then(|(a, tz)| {
            let (tile, z) = tiles.get(a).ok()?;
            // Tile qui se peuple, ou pleine : il attend au bord (A-01).
            if !z.accueille() {
                return None;
            }
            let k1 = terrain::case(s.arrivee.local)?;
            (z.occupation[k1] < PAR_CASE && entre(&tile.terrain, k1, tz, || s.grimpeur)).then_some((a, k1))
        });
        let Ok((tile, mut depart)) = tiles.get_mut(*e) else { continue };
        let Some((a, k1)) = place else {
            // Il poursuit quelque chose dans une tile inerte : il en rejoint le compteur (P-04).
            let zombie = &depart.liste[s.rang];
            let suit = arrivee.is_none() && zombie.etat != Etat::Errance && zombie.brule == 0;
            if let Some(p) = donnees.0.as_ref().filter(|_| suit) {
                let mut inertes = Inertes { index: &p.national, stocks: &mut stocks, rangees: &mut rangees };
                if inertes.arriver(s.arrivee.tile, migration::entree(tile.id, s.arrivee.tile), 1) == 1 {
                    depart.occupation[s.case] -= 1;
                    partis.push((*e, s.rang));
                    continue;
                }
            }
            // Bord d'une tile inerte, qui se peuple ou pleine, ou case pleine : il se détourne
            // (bord réfléchissant, P-04).
            se_detourner(&mut depart.liste[s.rang]);
            continue;
        };
        depart.occupation[s.case] -= 1;
        let mut zombie = depart.liste[s.rang].clone();
        zombie.local = s.arrivee.local;
        partis.push((*e, s.rang));
        if let Ok((_, mut z)) = tiles.get_mut(a) {
            z.occupation[k1] += 1;
            z.liste.push(zombie);
        }
    }
    // Retrait des partis, en ordre décroissant de rang pour garder les indices valides.
    partis.sort_by_key(|p| std::cmp::Reverse(p.1));
    for (e, rang) in partis {
        if let Ok((_, mut z)) = tiles.get_mut(e) {
            z.liste.remove(rang);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::IdZombie;

    #[test]
    fn l_ecart_individuel_descend_toujours_le_champ() {
        let catalogue = crate::catalogue::charger(
            std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/mods")),
            &["base".to_owned()],
        )
        .unwrap();
        let mut tz = catalogue.zombies()[0].clone();
        let pente = [0.6, 0.8];
        let mut directions = std::collections::BTreeSet::new();
        for id in 0..200 {
            let z = Zombie::new(id, IdZombie(0), [0.0; 2], 0.0);
            let d = ecarter(pente, &z, &tz, 1000, 7);
            assert!((d[0].hypot(d[1]) - 1.0).abs() < 1e-5);
            // Toujours vers le bas du champ, à moins d'une vingtaine de degrés.
            assert!(d[0] * pente[0] + d[1] * pente[1] > 0.93, "{d:?}");
            assert_eq!(d, ecarter(pente, &z, &tz, 1000, 7), "même tick, même écart");
            directions.insert((d[0] * 100.0).round() as i32);
        }
        assert!(directions.len() > 20, "des écarts différents d'un zombie à l'autre");
        // Une période de cap plus tard, il s'est réorienté.
        let z = Zombie::new(3, IdZombie(0), [0.0; 2], 0.0);
        let p = u64::from(tz.periode_cap);
        assert_ne!(ecarter(pente, &z, &tz, 1000, 7), ecarter(pente, &z, &tz, 1000 + p, 7));
        tz.ecart_direction = 0.0;
        assert_eq!(ecarter(pente, &z, &tz, 1000, 7), pente);
    }

    #[test]
    fn seul_un_zombie_qui_erre_se_detourne_d_un_obstacle() {
        for (etat, tourne) in [(Etat::Errance, true), (Etat::Chasse, false), (Etat::Attire, false)] {
            let mut z = Zombie { etat, ..Zombie::new(1, IdZombie(0), [0.0; 2], 6.0) };
            se_detourner(&mut z);
            assert_eq!(z.cap != 6.0, tourne, "{etat:?}");
            assert!((0.0..std::f32::consts::TAU).contains(&z.cap), "{}", z.cap);
        }
    }
}
