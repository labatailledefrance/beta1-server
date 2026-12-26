//! **Écopage** (A-06) : un bombardier d'eau qui en est capable refait son plein sur le plan d'eau le
//! plus proche de l'axe qu'il arrose, et recommence, passe après passe, tant qu'il reste de l'axe à
//! couvrir ou que ça y brûle.
//!
//! Le plan d'eau est cherché une fois par axe, en tâche de fond, dans la carte de fond de la
//! publication ([`beta1_common::carte`]) : mer ou eau douce, assez longue et assez large dans une des
//! huit directions. Le résultat est connu à un tick fixé ; aucune tile n'est activée.

use std::collections::BTreeMap;

use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task};

use beta1_common::carte::{self, EAU, MER, N, Tuile};
use beta1_common::formation::anneau;
use beta1_common::geo::Pos;

use super::Aeronef;
use super::Vol;
use super::avion::Avion;
use super::axe::{Frappe, Largue, PlanDEau, Plein};
use crate::app::{Tick, secondes};
use crate::catalogue::{Catalogue, Ecopage, TypeAeronef, TypeBombe};
use crate::incendies::Incendies;
use crate::tiles::Donnees;
use crate::tiles::publication::Publication;

/// Délai de la recherche d'un plan d'eau (ticks).
const ATTENTE: u64 = secondes(5);
/// Niveau de la carte où il le cherche : des tuiles de 4 km, des pixels de 16 m.
const NIVEAU: u32 = 2;
/// Côté d'un pixel (m).
const PIXEL: f32 = 4.0 * (1 << NIVEAU) as f32;
/// Côté d'une tuile (m).
const COTE: f32 = N as f32 * PIXEL;
/// Eau libre de chaque côté de sa trajectoire (pixels).
const MARGE: usize = 2;
/// Période du regard sur ce qui brûle encore (ticks).
const PERIODE: u64 = secondes(1);
/// Distance de l'axe où un feu le fait revenir (m), et pas des points regardés.
const PRES: f32 = 150.0;

/// Recherches en cours, par numéro d'avion (hors de l'état sauvé : une recherche perdue se refait au
/// tick de son résultat).
#[derive(Resource, Default)]
pub struct Recherches(BTreeMap<u32, Task<Option<PlanDEau>>>);

/// Vide, il repart écoper plutôt que de rentrer : l'axe n'est pas couvert, ou ça y brûle encore.
pub(super) fn reprend(tick: u64, t: &TypeAeronef, frappe: Option<&Frappe>, incendies: &Incendies) -> bool {
    let encore = |fr: &Frappe| {
        fr.plein != Plein::Rien && (fr.fin() < fr.longueur() || !tick.is_multiple_of(PERIODE) || brule(fr, incendies))
    };
    t.ecopage.is_some() && frappe.is_none_or(encore)
}

/// Ça brûle près de l'axe.
fn brule(fr: &Frappe, incendies: &Incendies) -> bool {
    let n = (fr.longueur() / PRES).ceil().max(1.0);
    let v = fr.de.vector_to(fr.a);
    (0..=n as u32).any(|k| {
        let f = k as f32 / n;
        incendies.proche(fr.de.offset([v[0] * f, v[1] * f]), PRES)
    })
}

/// Au bout de son plan d'eau, il a fait le plein de `total` largages : la passe suivante reprend où
/// finit la précédente, ou au début de l'axe s'il est couvert. Rend vrai si c'est fait.
pub(super) fn ecoper(v: &Vol, fr: &mut Frappe, total: u16, bombe: &TypeBombe) -> bool {
    let Plein::Plan(p) = &mut fr.plein else { return false };
    if !p.parcouru(v) {
        return false;
    }
    p.sur_axe = false;
    let fin = fr.fin();
    fr.passe(if fin < fr.longueur() { fin } else { 0.0 }, total, Some(Largue::Bombe(bombe)));
    true
}

/// Cherche le plan d'eau des avions qui écopent et ont un axe à arroser (phase Decision).
pub(super) fn chercher(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    donnees: Res<Donnees>,
    mut recherches: ResMut<Recherches>,
    mut avions: Query<(&Aeronef, &mut Avion)>,
) {
    for (a, mut av) in &mut avions {
        let ecopage = catalogue.aeronef(a.genre).and_then(|t| t.ecopage);
        let Some((e, fr)) = ecopage.zip(av.frappe) else { continue };
        let plein = match fr.plein {
            Plein::Inconnu => {
                let publication = donnees.0.clone();
                let tache = async move { plan_d_eau(publication.as_deref(), &fr, e) };
                recherches.0.insert(a.numero, IoTaskPool::get().spawn(tache));
                Plein::Cherche { quand: tick.0 + ATTENTE }
            }
            Plein::Cherche { quand } if quand <= tick.0 => {
                let plan = match recherches.0.remove(&a.numero) {
                    Some(tache) => crate::telemetrie::attendre("ecopage", tache),
                    None => plan_d_eau(donnees.0.as_deref(), &fr, e),
                };
                info!(
                    numero = a.numero,
                    "avion : {}",
                    if plan.is_some() { "plan d'eau trouvé" } else { "aucun plan d'eau" }
                );
                plan.map_or(Plein::Rien, Plein::Plan)
            }
            _ => continue,
        };
        av.frappe = Some(Frappe { plein, ..fr });
    }
}

/// Le plan d'eau le plus proche du milieu de l'axe, à `e.rayon` m au plus ; il le prend dans le sens
/// qui le rapproche du feu.
fn plan_d_eau(publication: Option<&Publication>, fr: &Frappe, e: Ecopage) -> Option<PlanDEau> {
    let publication = publication?;
    let v = fr.de.vector_to(fr.a);
    let milieu = fr.de.offset([v[0] / 2.0, v[1] / 2.0]);
    let (x0, y0) = carte::repere(milieu.tile.ix, milieu.tile.iy, NIVEAU);
    let mut mieux: Option<(f32, [Pos; 2])> = None;
    for r in 0..=(e.rayon / COTE).ceil() as i32 {
        // Les tuiles de cet anneau sont à `r - 1` côtés au moins.
        if mieux.is_some_and(|(d, _)| d <= (r - 1) as f32 * COTE) {
            break;
        }
        for (dx, dy) in anneau(r) {
            let (x, y) = (x0 + dx, y0 + dy);
            let Ok(Some(tuile)) = publication.lire_carte(NIVEAU, x, y) else { continue };
            for plan in plans(&tuile, e.longueur) {
                let [p, q] = plan.map(|c| Pos::new(x << NIVEAU, y << NIVEAU, c[0] - 500.0, c[1] - 500.0));
                let w = p.vector_to(q);
                let d = p.offset([w[0] / 2.0, w[1] / 2.0]).distance(milieu);
                if d <= e.rayon && mieux.is_none_or(|(m, _)| d < m) {
                    mieux = Some((d, [p, q]));
                }
            }
        }
    }
    mieux.map(|(_, [p, q])| {
        let (de, a) = if p.distance(milieu) >= q.distance(milieu) { (p, q) } else { (q, p) };
        PlanDEau { de, a, sur_axe: false }
    })
}

/// Lignes droites de `longueur` m d'eau libre dans une tuile : une par suite de pixels assez longue,
/// en son milieu (m, depuis le coin sud-ouest de la tuile).
fn plans(tuile: &Tuile, longueur: f32) -> Vec<[[f32; 2]; 2]> {
    let libre = eau_libre(tuile);
    let eau = |i: i32, j: i32| {
        let n = N as i32;
        (0..n).contains(&i) && (0..n).contains(&j) && libre[(j * n + i) as usize]
    };
    // Lignes 0 au nord.
    let metres = |i: f32, j: f32| [(i + 0.5) * PIXEL, COTE - (j + 0.5) * PIXEL];
    let mut v = Vec::new();
    for (di, dj, pas) in [(1, 0, 1.0), (0, 1, 1.0), (1, 1, std::f32::consts::SQRT_2), (1, -1, std::f32::consts::SQRT_2)]
    {
        let besoin = longueur / (PIXEL * pas);
        for k in 0..(N * N) as i32 {
            let (i, j) = (k % N as i32, k / N as i32);
            // Au début d'une suite seulement.
            if !eau(i, j) || eau(i - di, j - dj) {
                continue;
            }
            let suite = (1..).take_while(|n| eau(i + di * n, j + dj * n)).count() as f32;
            if suite >= besoin {
                let bout = |n: f32| metres(i as f32 + di as f32 * n, j as f32 + dj as f32 * n);
                v.push([bout((suite - besoin) / 2.0), bout((suite + besoin) / 2.0)]);
            }
        }
    }
    v
}

/// Pixels d'eau dont tous les voisins, à [`MARGE`] pixels au plus, sont de l'eau.
fn eau_libre(tuile: &Tuile) -> Vec<bool> {
    let eau: Vec<bool> = tuile.classe.iter().map(|&c| c == MER || c == EAU).collect();
    // Une direction après l'autre ; le bord de la tuile compte comme une rive.
    let eroder = |m: &[bool], pas: usize, rang: fn(usize) -> usize| -> Vec<bool> {
        let dedans = |k: usize| (MARGE..N - MARGE).contains(&rang(k));
        (0..N * N).map(|k| dedans(k) && (0..=2 * MARGE).all(|d| m[k + d * pas - MARGE * pas])).collect()
    };
    let m = eroder(&eau, 1, |k| k % N);
    eroder(&m, N, |k| k / N)
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::carte::PRE;

    /// Tuile de prairie avec un lac de `l` × `h` pixels, coin nord-ouest en (100, 50).
    fn lac(l: usize, h: usize) -> Tuile {
        let mut t = Tuile::vide();
        t.classe.fill(PRE);
        for j in 50..50 + h {
            t.classe[j * N + 100..j * N + 100 + l].fill(EAU);
        }
        t
    }

    #[test]
    fn un_lac_assez_long_et_assez_large() {
        // 100 pixels font 1 600 m : 1 500 m entre les marges, sur dix pixels de large.
        let v = plans(&lac(100, 10), 1300.0);
        assert!(!v.is_empty());
        for [p, q] in &v {
            assert!(((q[0] - p[0]).hypot(q[1] - p[1]) - 1300.0).abs() < 1.0, "{p:?} {q:?}");
            // Dans le lac, à deux pixels au moins des rives : la ligne 50 est à 3 200 m du sud.
            assert!(p[0] >= 1632.0 && q[0] <= 3168.0, "{p:?} {q:?}");
            assert!(p[1] <= 3168.0 && p[1] >= 3072.0, "{p:?}");
        }
        assert!(plans(&lac(100, 10), 1700.0).is_empty(), "trop court");
        assert!(plans(&lac(100, 4), 1300.0).is_empty(), "trop étroit");
    }
}
