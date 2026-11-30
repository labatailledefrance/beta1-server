//! Tir des unités (D-02, P-25, P-26).
//!
//! L'unité choisit seule sa cible, sans micro-management : parmi les six
//! zombies les plus proches à portée (un zombie qui erre seulement de près,
//! pour ne pas réveiller la horde), le premier que le bâti ne cache pas. Elle
//! tire en rafales, avec pauses, chargeur et rechargement de son arme ; au
//! premier contact après un silence, un temps de réaction. Chaque coup abat
//! le zombie avec une probabilité qui baisse avec la distance, moindre en
//! mouvement. Le hasard est un hachage de (graine, unité, tick, coup) : le
//! résultat ne dépend ni des threads ni de l'ordre d'itération.
//!
//! Un coup qui abat écrit [`Abattu`] ; le plugin des zombies retire le zombie
//! (il est seul à écrire leurs listes).

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::rng::{hash3, uniform};

use super::{Intention, Mobile, Unite};
use crate::app::{ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, TypeArme};
use crate::routes::grille::Grille;
use crate::tiles::terrain::P_BATI;
use crate::tiles::{TileActive, TilesActives};
use crate::zombies::{DT, Etat, Zombies};

/// Zombies candidats au plus, les plus proches, pour la ligne de vue.
const CANDIDATS: usize = 6;
/// Coups au plus par tick et par unité.
const COUPS_PAR_TICK: u32 = 4;
/// Silence après lequel le contact suivant demande un temps de réaction (ticks).
const SILENCE: u64 = 80;
/// Pas d'échantillonnage de la ligne de vue (m).
const PAS_VUE: f32 = 1.5;

/// État du tir d'une unité armée.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Feu {
    /// Secondes avant le prochain coup possible (≤ 0 : prêt).
    pub attente: f32,
    /// Coups restants de la rafale en cours.
    pub rafale: u16,
    /// Coups tirés depuis le dernier rechargement.
    pub tires: u16,
    /// Munitions portées.
    pub munitions: u32,
    /// Cible de la rafale en cours : (tile, identifiant du zombie).
    pub cible: Option<(TileId, u32)>,
    /// Tick du dernier coup, ou du dernier contact.
    pub dernier: u64,
    /// Coups tirés depuis le déploiement.
    pub total: u64,
}

impl Feu {
    /// Arme approvisionnée de `munitions` coups.
    pub fn new(munitions: u32) -> Feu {
        Feu { attente: 0.0, rafale: 0, tires: 0, munitions, cible: None, dernier: 0, total: 0 }
    }
}

/// Un coup a abattu un zombie (phase Combat).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Abattu {
    /// Tile du zombie.
    pub tile: TileId,
    /// Identifiant du zombie.
    pub zombie: u32,
}

/// Un coup tiré (phase Combat) : pour les clients, et le bruit qui attire les zombies.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct TirEffectue {
    /// Tireur.
    pub de: Pos,
    /// Portée du bruit (m).
    pub bruit: f32,
    /// Point visé.
    pub vers: Pos,
    /// Le coup a abattu le zombie.
    pub abat: bool,
}

/// Tirs des unités : le plugin des zombies retire les abattus après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tirs;

/// Aléa uniforme dans [a, b[ pour l'unité `numero`, au tick `t`, tirage `sel`.
fn entre(graine: u64, numero: u32, t: u64, sel: u64, [a, b]: [f32; 2]) -> f32 {
    a + (b - a) * uniform(hash3(graine ^ sel.rotate_left(40), u64::from(numero), t))
}

fn vue_libre(g: &Grille, a: Pos, b: Pos) -> bool {
    g.ligne_libre(a, b, PAS_VUE, P_BATI)
}

/// Côté d'une case de l'index des zombies (m).
const CASE_INDEX: f32 = 50.0;
/// Cases de l'index par côté de tile.
const CASES_INDEX: usize = (1000.0 / CASE_INDEX) as usize;

/// Zombies des tiles actives rangés par cases de 50 m, construit tile par tile
/// à la première recherche qui la touche, pour ce tick : une recherche ne lit
/// que les cases à portée, au lieu de tous les zombies des tiles voisines
/// (comme un index de base de données plutôt qu'un parcours de table).
#[derive(Default)]
struct IndexZombies {
    /// Par tile : rangs dans la liste des zombies, par case (j × 20 + i).
    tiles: std::collections::HashMap<TileId, Vec<Vec<u32>>>,
}

impl IndexZombies {
    fn cases(&mut self, t: TileId, z: &Zombies) -> &Vec<Vec<u32>> {
        self.tiles.entry(t).or_insert_with(|| {
            let mut cases = vec![Vec::new(); CASES_INDEX * CASES_INDEX];
            for (rang, zombie) in z.liste.iter().enumerate() {
                let c = |v: f32| (((v + 500.0) / CASE_INDEX) as usize).min(CASES_INDEX - 1);
                cases[c(zombie.local[1]) * CASES_INDEX + c(zombie.local[0])].push(rang as u32);
            }
            cases
        })
    }
}

/// Cible pour une unité en `p` : (tile, identifiant, position, distance).
fn chercher(
    p: Pos,
    arme: &TypeArme,
    actives: &TilesActives,
    zombies: &Query<&Zombies>,
    index: &mut IndexZombies,
    g: &Grille,
    abattus: &[(TileId, u32)],
) -> Option<(TileId, u32, Pos, f32)> {
    let n = (arme.portee / 1000.0).ceil() as i32 + 1;
    let mut cand: Vec<(f32, TileId, u32, Pos)> = Vec::new();
    for dx in -n..=n {
        for dy in -n..=n {
            let t = TileId { ix: p.tile.ix + dx, iy: p.tile.iy + dy };
            let Some(z) = actives.0.get(&t).and_then(|&e| zombies.get(e).ok()) else { continue };
            // Unité dans le repère de la tile : cases qui touchent le carré de la portée.
            let c = Pos { tile: t, local: [0.0; 2] }.vector_to(p);
            if c[0].abs() > 500.0 + arme.portee || c[1].abs() > 500.0 + arme.portee {
                continue;
            }
            let borne = |v: f32| (((v + 500.0) / CASE_INDEX).floor() as i32).clamp(0, CASES_INDEX as i32 - 1) as usize;
            let (i0, i1) = (borne(c[0] - arme.portee), borne(c[0] + arme.portee));
            let (j0, j1) = (borne(c[1] - arme.portee), borne(c[1] + arme.portee));
            let cases = index.cases(t, z);
            for j in j0..=j1 {
                for i in i0..=i1 {
                    for &rang in &cases[j * CASES_INDEX + i] {
                        let zombie = &z.liste[rang as usize];
                        let q = Pos { tile: t, local: zombie.local };
                        let d = p.distance(q);
                        let lim = if zombie.etat == Etat::Errance { arme.portee_errants } else { arme.portee };
                        if d < lim && !abattus.contains(&(t, zombie.id)) {
                            cand.push((d, t, zombie.id, q));
                        }
                    }
                }
            }
        }
    }
    let ordre = |a: &(f32, TileId, u32, Pos), b: &(f32, TileId, u32, Pos)| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2));
    if cand.len() > CANDIDATS {
        cand.select_nth_unstable_by(CANDIDATS - 1, ordre);
        cand.truncate(CANDIDATS);
    }
    cand.sort_by(ordre);
    cand.into_iter().find(|c| vue_libre(g, p, c.3)).map(|(d, t, id, q)| (t, id, q, d))
}

/// Position de la cible de la rafale en cours, si elle est encore là, à portée et visible.
fn suivre(
    p: Pos,
    cible: (TileId, u32),
    arme: &TypeArme,
    actives: &TilesActives,
    zombies: &Query<&Zombies>,
    g: &Grille,
) -> Option<(TileId, u32, Pos, f32)> {
    let (t, id) = cible;
    let z = actives.0.get(&t).and_then(|&e| zombies.get(e).ok())?;
    let q = Pos { tile: t, local: z.liste.iter().find(|z| z.id == id)?.local };
    let d = p.distance(q);
    (d < arme.portee && vue_libre(g, p, q)).then_some((t, id, q, d))
}

/// Tirs de ce tick, unités par numéro croissant.
#[allow(clippy::too_many_arguments)]
pub fn tirer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    actives: Res<TilesActives>,
    terrains: Query<&TileActive>,
    zombies: Query<&Zombies>,
    mut unites: Query<(&Unite, &Mobile, &Intention, &mut Feu)>,
    mut abattus_ecrits: MessageWriter<Abattu>,
    mut tirs: MessageWriter<TirEffectue>,
) {
    let t = tick.0;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut liste: Vec<_> = unites.iter_mut().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    let mut grille: Option<Grille> = None;
    let mut index = IndexZombies::default();
    let mut abattus: Vec<(TileId, u32)> = Vec::new();
    for (u, m, intention, feu) in liste {
        let Some(arme) = catalogue.unite(u.genre).and_then(|t| t.arme).and_then(|a| catalogue.arme(a)) else {
            continue;
        };
        // Le temps hors combat ne s'accumule pas.
        let mut f = *feu;
        f.attente = (f.attente - DT).max(-DT);
        let en_mouvement = intention.vitesse != [0.0; 2];
        let mut coups = 0;
        while f.attente <= 0.0 && f.munitions > 0 && coups < COUPS_PAR_TICK {
            coups += 1;
            let g = grille.get_or_insert_with(|| {
                Grille::new(
                    actives
                        .0
                        .iter()
                        .filter_map(|(id, &e)| terrains.get(e).ok().map(|x| (*id, x.terrain.clone())))
                        .collect(),
                )
            });
            let suite = f.rafale > 0;
            let vise = f
                .cible
                .filter(|c| suite && !abattus.contains(c))
                .and_then(|c| suivre(m.pos, c, arme, &actives, &zombies, g))
                .or_else(|| chercher(m.pos, arme, &actives, &zombies, &mut index, g, &abattus));
            let Some((tile, id, q, d)) = vise else {
                // Rien à portée : nouvelle recherche dans un instant, propre à chacun.
                f.rafale = 0;
                f.cible = None;
                f.attente = entre(graine, u.numero, t, 1, [0.2, 0.7]);
                break;
            };
            // Premier contact après un silence : temps de réaction.
            if f.dernier == 0 || t - f.dernier > SILENCE {
                f.dernier = t.max(1);
                f.attente = entre(graine, u.numero, t, 2, arme.reaction);
                break;
            }
            if f.rafale == 0 {
                let x = entre(graine, u.numero, t, 3 ^ f.total << 8, [0.0, 1.0]);
                let (a, b) = (arme.rafale[0], arme.rafale[1]);
                f.rafale = a + ((x * f32::from(b - a + 1)) as u16).min(b - a);
            }
            let touche = entre(graine, u.numero, t, 4 ^ f.total << 8, [0.0, 1.0]) < arme.probabilite(d, en_mouvement);
            f.munitions -= 1;
            f.tires += 1;
            f.total += 1;
            f.rafale -= 1;
            f.dernier = t.max(1);
            f.cible = Some((tile, id));
            f.attente += if f.tires >= arme.chargeur {
                f.tires = 0;
                f.rafale = 0;
                arme.rechargement * entre(graine, u.numero, t, 5 ^ f.total << 8, [0.85, 1.25])
            } else if f.rafale > 0 {
                arme.intervalle
            } else {
                entre(graine, u.numero, t, 6 ^ f.total << 8, arme.pause)
            };
            tirs.write(TirEffectue { de: m.pos, bruit: arme.portee_bruit, vers: q, abat: touche });
            if touche {
                abattus.push((tile, id));
                abattus_ecrits.write(Abattu { tile, zombie: id });
                f.cible = None;
                f.rafale = 0;
            }
        }
        if *feu != f {
            let mut feu = feu;
            *feu = f;
        }
    }
}
