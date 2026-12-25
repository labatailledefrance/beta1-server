//! Soins des blessés (A-18) : infirmiers qui pansent et stabilisent, hôpitaux qui opèrent.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::ReglesSante;
use beta1_common::geo::Pos;

use super::{Blessure, H, HOPITAL_FIXE, Lue, PERIODE, Personne, Registre, creneau};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::energie::Courant;

/// Hôpitaux en service : (numéro, position, rayon, lits). `soignants` : où sont les infirmiers en état de
/// travailler.
pub(super) fn hopitaux(
    catalogue: &Catalogue,
    r: &ReglesSante,
    courant: &Courant,
    soignants: &[Pos],
    constructions: &Query<&Construction>,
) -> Vec<(u32, Pos, f32, u16)> {
    let mut v: Vec<(u32, Pos, f32, u16)> = Vec::new();
    let mut liste: Vec<&Construction> = constructions.iter().filter(|c| c.batie()).collect();
    liste.sort_unstable_by_key(|c| c.numero);
    for c in liste {
        if let Some(h) = catalogue.construction(c.genre).and_then(|t| t.hopital) {
            v.push((c.numero, c.pos, h.rayon, h.lits));
        }
    }
    let lits = r.lits_hopital.round().clamp(0.0, f32::from(u16::MAX)) as u16;
    if lits > 0 {
        // Un hôpital fixe opère tenu (LOCATIONS) et alimenté (G-04), avec les soignants qui s'y trouvent ;
        // celui qui se passe de garnison a aussi son personnel.
        let lieux = &courant.tenue.lieux;
        for (k, p) in lieux.de("hopitaux").filter(|x| courant.en_service(x.0)) {
            let presents = soignants.iter().filter(|q| q.distance(p) <= r.rayon_hopital).count();
            let servis = (presents as f32 * r.lits_par_soignant) as u16;
            let lits = if lieux.exigee(k) == 0 { lits } else { lits.min(servis) };
            if lits > 0 {
                v.push((k | HOPITAL_FIXE, p, r.rayon_hopital, lits));
            }
        }
    }
    v
}

/// Opérations (A-18) : les blessés graves au sol dans le rayon d'un hôpital (`hop`) qui a un lit
/// libre, ceux qui ont le moins de temps d'abord, tous créneaux confondus ; rend ceux du créneau
/// `creneau_du_tick` : patient → (hôpital, position de l'hôpital).
pub(super) fn operations(
    hop: &[(u32, Pos, f32, u16)],
    personnes: impl Iterator<Item = (u32, Pos, Blessure)>,
    creneau_du_tick: u64,
) -> BTreeMap<u32, (u32, Pos)> {
    let mut occupes: BTreeMap<u32, u16> = BTreeMap::new();
    let mut graves: Vec<(u64, u32, Pos)> = Vec::new();
    for (numero, pos, blessure) in personnes {
        match blessure {
            Blessure::Operee { hopital, .. } => *occupes.entry(hopital).or_insert(0) += 1,
            Blessure::Grave { meurt_au } => graves.push((meurt_au, numero, pos)),
            _ => {}
        }
    }
    graves.sort_unstable_by_key(|g| (g.0, g.1));
    let mut choisis = BTreeMap::new();
    for (_, numero, p) in graves {
        let libre = hop
            .iter()
            .find(|(n, q, rayon, lits)| p.distance(*q) <= *rayon && occupes.get(n).copied().unwrap_or(0) < *lits);
        if let Some(&(n, q, _, _)) = libre {
            *occupes.entry(n).or_insert(0) += 1;
            if creneau(numero) == creneau_du_tick {
                choisis.insert(numero, (n, q));
            }
        }
    }
    choisis
}

/// Un blessé, pour [`soins`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Patient {
    /// Position, au sol (ni à bord ni sans position).
    pub(super) pos: Option<Pos>,
    /// Matériel médical de son inventaire.
    pub(super) materiel: f32,
    /// Blessure.
    pub(super) blessure: Blessure,
}

impl Patient {
    /// Ce qu'un infirmier lui donnerait (matériel, ticks de sursis) : blessé léger pas encore
    /// soigné et sans matériel, ce qui manque à un pansement ; blessé grave, de quoi le
    /// stabiliser (`h` : la période en heures). Rien sans position au sol.
    fn besoin(&self, r: &ReglesSante, h: f32) -> Option<(f32, u64)> {
        self.pos?;
        match self.blessure {
            Blessure::Legere { gueri_au: 0 } if self.materiel < r.materiel_legere => {
                Some((r.materiel_legere - self.materiel, 0))
            }
            Blessure::Grave { .. } => Some((
                r.materiel_stabilisation_par_heure * h,
                ((1.0 - r.stabilisation) * PERIODE as f32).round() as u64,
            )),
            _ => None,
        }
    }
}

/// Un infirmier apte au sol, pour [`soins`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct Infirmier {
    /// Numéro.
    numero: u32,
    /// Entité.
    entite: Entity,
    /// Position.
    pos: Pos,
    /// Matériel médical de sa trousse.
    materiel: f32,
}

/// Soins des infirmiers (A-18), une fois par seconde (`h` : la période en heures) : chaque
/// blessé au sol, par rang, est pris par l'infirmier le plus proche à moins de `rayon_soins`
/// qui a de quoi (à égalité, le plus petit numéro). Blessé léger : l'infirmier lui donne de sa
/// trousse ce qui manque à un pansement. Blessé grave : il le stabilise, pour un peu de
/// matériel ; le délai avant sa mort ne court plus qu'à la vitesse `stabilisation`. Rend (rang,
/// matériel en plus, ticks de sursis) ; la trousse des infirmiers diminue dans `infirmiers`.
fn soins(r: &ReglesSante, patients: &[Patient], infirmiers: &mut [Infirmier], h: f32) -> Vec<(usize, f32, u64)> {
    let mut faits = Vec::new();
    for (k, p) in patients.iter().enumerate() {
        let (Some(q), Some((besoin, gagne))) = (p.pos, p.besoin(r, h)) else { continue };
        let choisi = infirmiers
            .iter_mut()
            .filter(|i| q.distance(i.pos) <= r.rayon_soins && i.materiel >= besoin)
            .min_by(|a, b| q.distance(a.pos).total_cmp(&q.distance(b.pos)).then(a.numero.cmp(&b.numero)));
        let Some(i) = choisi else { continue };
        i.materiel -= besoin;
        // Pansement : le matériel passe dans son inventaire ; stabilisation : le matériel est usé.
        faits.push((k, if gagne == 0 { besoin } else { 0.0 }, gagne));
    }
    faits
}

/// Soins des infirmiers aux blessés du créneau ([`soins`]), avant les suites des blessures : sur
/// les santés lues (`lues`), et sur celles des infirmiers d'un autre créneau.
pub(super) fn soigner(r: &ReglesSante, registre: &Registre, personnes: &mut Query<Personne>, lues: &mut [Lue]) {
    let patients: Vec<Patient> = lues.iter().map(Lue::patient).collect();
    // Les infirmiers ne sont cherchés que s'il y a quelqu'un à soigner.
    if !patients.iter().any(|p| p.besoin(r, H).is_some()) {
        return;
    }
    let mut infirmiers: Vec<Infirmier> = registre
        .infirmiers
        .values()
        .filter_map(|&e| personnes.get(e).ok())
        .filter(|(.., s)| s.peut_travailler())
        .filter_map(|(e, u, m, a_bord, .., s)| {
            let pos = m.filter(|_| a_bord.is_none()).map(|m| m.pos)?;
            Some(Infirmier { numero: u.numero, entite: e, pos, materiel: s.provisions.materiel })
        })
        .collect();
    let avant: Vec<f32> = infirmiers.iter().map(|i| i.materiel).collect();
    let faits = soins(r, &patients, &mut infirmiers, H);
    for (i, materiel) in infirmiers.iter().zip(avant) {
        if i.materiel == materiel {
            continue;
        }
        match lues.binary_search_by_key(&i.numero, |l| l.unite.numero) {
            Ok(k) => {
                lues[k].sante.provisions.materiel = i.materiel;
                lues[k].soignee = true;
            }
            Err(_) => {
                if let Ok((.., mut s)) = personnes.get_mut(i.entite) {
                    s.provisions.materiel = i.materiel;
                }
            }
        }
    }
    for (k, materiel, sursis) in faits {
        lues[k].soignee = true;
        let s = &mut lues[k].sante;
        s.provisions.materiel = (s.provisions.materiel + materiel).max(0.0);
        if let Blessure::Grave { meurt_au } = s.blessure {
            s.blessure = Blessure::Grave { meurt_au: meurt_au + sursis };
        }
    }
}

#[cfg(test)]
mod tests {
    use beta1_common::catalogue::IdRessource;
    use beta1_common::geo::TileId;

    use super::*;

    #[test]
    fn l_infirmier_soigne_et_stabilise_a_portee() {
        let mut r = ReglesSante::uniformes(IdRessource(0), 1.0);
        (r.rayon_soins, r.stabilisation, r.materiel_stabilisation_par_heure) = (30.0, 0.25, 0.25);
        r.materiel_legere = 0.2;
        let o = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        let p = |pos: Option<Pos>, materiel: f32, blessure: Blessure| Patient { pos, materiel, blessure };
        let h = 1.0 / 3600.0;
        let patients = [
            // Un indemne.
            p(Some(o), 3.0, Blessure::Aucune),
            // Un blessé léger sans matériel à 10 m, un autre à 50 m (trop loin).
            p(Some(o.offset([10.0, 0.0])), 0.0, Blessure::Legere { gueri_au: 0 }),
            p(Some(o.offset([50.0, 0.0])), 0.0, Blessure::Legere { gueri_au: 0 }),
            // Un blessé grave à 20 m ; un autre à bord (sans position au sol).
            p(Some(o.offset([0.0, 20.0])), 0.0, Blessure::Grave { meurt_au: 1000 }),
            p(None, 0.0, Blessure::Grave { meurt_au: 1000 }),
        ];
        // L'infirmier, sa trousse pleine ; un autre à 25 m, plus loin de chacun.
        let infirmier = |numero: u32, pos: Pos, materiel: f32| Infirmier {
            numero,
            entite: Entity::from_raw_u32(numero).unwrap(),
            pos,
            materiel,
        };
        let mut infirmiers = [infirmier(1, o, 3.0), infirmier(2, o.offset([-25.0, 0.0]), 3.0)];
        let faits = soins(&r, &patients, &mut infirmiers, h);
        // Pansement : 0,2 de la trousse au blessé léger proche.
        assert!(faits.iter().any(|&(k, m, s)| k == 1 && (m - 0.2).abs() < 1e-6 && s == 0));
        assert!(!faits.iter().any(|&(k, ..)| k == 0 || k == 2 || k == 4));
        // Stabilisation : le délai ne court plus qu'au quart, 15 ticks de sursis par seconde.
        assert!(faits.iter().any(|&(k, m, s)| k == 3 && m == 0.0 && s == 15));
        // La trousse du plus proche paie les deux.
        assert!((infirmiers[0].materiel - (3.0 - 0.2 - 0.25 * h)).abs() < 1e-6, "{:?}", infirmiers[0]);
        assert_eq!(infirmiers[1].materiel, 3.0);
        // Trousses vides : rien.
        let mut vides = [infirmier(1, o, 0.0)];
        assert!(soins(&r, &patients, &mut vides, h).is_empty());
        assert!(soins(&r, &patients, &mut [], h).is_empty());
    }
}
