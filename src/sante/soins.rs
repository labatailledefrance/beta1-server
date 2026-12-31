//! Soins des blessés (A-18) : infirmiers et véhicules sanitaires qui pansent et stabilisent, hôpitaux qui opèrent.

use std::collections::BTreeMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{Motorisation, Provisions, ReglesSante};
use beta1_common::geo::Pos;

use super::{Blessure, H, HOPITAL_FIXE, Lue, PERIODE, Personne, Registre, Sante, creneau, employer, suffit};
use crate::app::{Tick, secondes};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::emplois::{Embauche, Emplois};
use crate::energie::Courant;
use crate::navires::Navire;
use crate::paquets::parcourir;
use crate::unites::{ABord, Unite};

/// Période à laquelle les hôpitaux cherchent des soignants (ticks).
const EMBAUCHE: u64 = secondes(10);

/// Où est un blessé, ou qui le soigne.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Endroit {
    /// Au sol.
    Sol(Pos),
    /// À bord de ce véhicule, de cet aéronef ou de ce navire.
    Bord(u32),
}

impl Endroit {
    /// Où est une unité posée en `pos`, ou à bord de `porteur` ; `None` : nulle part.
    pub(super) fn de(pos: Option<Pos>, porteur: Option<u32>) -> Option<Endroit> {
        porteur.map(Endroit::Bord).or(pos.map(Endroit::Sol))
    }

    /// Distance de l'un à l'autre (m) : aucune à bord du même porteur ; `None` : ils ne peuvent pas se joindre.
    fn distance(self, autre: Endroit) -> Option<f32> {
        match (self, autre) {
            (Endroit::Sol(a), Endroit::Sol(b)) => Some(a.distance(b)),
            (Endroit::Bord(a), Endroit::Bord(b)) => (a == b).then_some(0.0),
            _ => None,
        }
    }
}

/// Un hôpital en service.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Hopital {
    /// Numéro de la construction, du navire, ou indice du lieu ([`HOPITAL_FIXE`]).
    numero: u32,
    /// Lits.
    lits: u16,
    /// Il prend les blessés au sol à moins de ce rayon de ce point ; `None` : ceux à bord de ce navire.
    secteur: Option<(Pos, f32)>,
    /// L'eau y arrive au robinet.
    eau: bool,
}

impl Hopital {
    /// Il prend un blessé qui est là.
    fn prend(&self, ou: Endroit) -> bool {
        match (self.secteur, ou) {
            (Some((centre, rayon)), Endroit::Sol(p)) => p.distance(centre) <= rayon,
            (None, Endroit::Bord(n)) => n == self.numero,
            _ => false,
        }
    }
}

/// Une opération choisie : où, et avec quoi.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Operation {
    /// L'hôpital.
    hopital: u32,
    /// Où il puise ce qu'elle coûte ; `None` : un navire a de quoi opérer à son bord.
    depot: Option<Pos>,
    /// L'eau y arrive au robinet.
    eau: bool,
}

impl Operation {
    /// Où elle puise.
    pub(super) fn depot(&self) -> Option<Pos> {
        self.depot
    }

    /// Ce qu'elle coûte au blessé : provisions, puis sang.
    pub(super) fn cout(&self, r: &ReglesSante) -> (Provisions, f32) {
        if self.depot.is_none() {
            return (Provisions::default(), 0.0);
        }
        let eau = if self.eau { 0.0 } else { r.eau_chirurgie };
        let (medicaments, materiel) = (r.medicaments_chirurgie, r.materiel_chirurgie);
        (Provisions { eau, medicaments, materiel, ..Provisions::default() }, r.sang_chirurgie)
    }

    /// Prend ce qu'elle coûte à ce que le blessé a reçu, et rend l'hôpital ; `None` : il en manque, rien n'est pris.
    pub(super) fn commencer(&self, r: &ReglesSante, s: &mut Sante) -> Option<u32> {
        let (cout, sang) = self.cout(r);
        let p = &mut s.provisions;
        let mut parts = [
            (&mut p.eau, cout.eau),
            (&mut p.medicaments, cout.medicaments),
            (&mut p.materiel, cout.materiel),
            (&mut s.sang, sang),
        ];
        if !parts.iter().all(|(a, q)| suffit(**a, *q)) {
            return None;
        }
        for (a, q) in &mut parts {
            employer(a, *q);
        }
        Some(self.hopital)
    }
}

/// Ceux qui sont à bord, et les navires qui ont un hôpital.
#[derive(SystemParam)]
pub(super) struct Bord<'w, 's> {
    personnes: Query<'w, 's, (&'static Unite, &'static ABord, &'static Sante)>,
    vehicules: Query<'w, 's, (&'static Unite, &'static ABord), Without<Sante>>,
    navires: Query<'w, 's, &'static Navire>,
}

impl Bord<'_, '_> {
    /// Une de ces personnes, à bord, est blessée grave.
    pub(super) fn grave(&self, personnes: &[(u32, Entity)]) -> bool {
        let sante = |e: Entity| self.personnes.get(e).ok().map(|(.., s)| s.blessure);
        personnes.iter().any(|&(_, e)| matches!(sante(e), Some(Blessure::Grave { .. })))
    }

    /// Les blessés graves et les opérés à bord, seuls à compter pour [`operations`] : numéro, porteur, blessure. Celui
    /// qu'un véhicule porte est à bord du navire qui porte ce véhicule.
    pub(super) fn blesses(&self) -> Vec<(u32, Endroit, Blessure)> {
        let blesses = parcourir(&self.personnes, |x| a_l_hopital(x.2.blessure).then_some(x));
        if blesses.is_empty() {
            return Vec::new();
        }
        let portes: BTreeMap<u32, u32> = self.vehicules.iter().map(|(u, b)| (u.numero, b.vehicule)).collect();
        let ou = |b: &ABord| Endroit::Bord(portes.get(&b.vehicule).copied().unwrap_or(b.vehicule));
        blesses.into_iter().map(|(u, b, s)| (u.numero, ou(b), s.blessure)).collect()
    }

    /// Hôpitaux de bord, par numéro : ils ont de quoi opérer.
    pub(super) fn hopitaux(&self, catalogue: &Catalogue) -> Vec<Hopital> {
        let lits = |n: &Navire| catalogue.navire(n.genre).map_or(0, |t| t.lits);
        let a_lits = self.navires.iter().filter(|n| lits(n) > 0);
        let mut v: Vec<Hopital> =
            a_lits.map(|n| Hopital { numero: n.numero, lits: lits(n), secteur: None, eau: true }).collect();
        v.sort_unstable_by_key(|h| h.numero);
        v
    }
}

/// Les hôpitaux en service engagent les colons des environs qui sont du métier ; les autres n'y soigneraient personne.
pub(super) fn embaucher(tick: Res<Tick>, courant: Courant, mut embauches: MessageWriter<Embauche>) {
    if !tick.0.is_multiple_of(EMBAUCHE) {
        return;
    }
    let ouverts = courant.tenue.lieux.de("hopitaux").filter(|x| courant.en_service(x.0));
    embauches.write_batch(ouverts.map(|(lieu, _)| Embauche { lieu, novices: false }));
}

/// Hôpitaux en service à terre. `soignants` : où sont les infirmiers en état de travailler.
pub(super) fn hopitaux(
    catalogue: &Catalogue,
    r: &ReglesSante,
    (courant, emplois): (&Courant, &Emplois),
    soignants: &[Pos],
    constructions: &Query<&Construction>,
) -> Vec<Hopital> {
    let mut v: Vec<Hopital> = Vec::new();
    let mut liste: Vec<&Construction> = constructions.iter().filter(|c| c.batie()).collect();
    liste.sort_unstable_by_key(|c| c.numero);
    for c in liste {
        if let Some(h) = catalogue.construction(c.genre).and_then(|t| t.hopital) {
            v.push(Hopital { numero: c.numero, lits: h.lits, secteur: Some((c.pos, h.rayon)), eau: false });
        }
    }
    let lits = r.lits_hopital.round().clamp(0.0, f32::from(u16::MAX)) as u16;
    if lits > 0 {
        // Un hôpital fixe opère tenu (LOCATIONS) et alimenté (G-04), avec les soignants qui s'y trouvent,
        // infirmiers ou colons du métier ;
        // celui qui se passe de garnison a aussi son personnel.
        let lieux = &courant.tenue.lieux;
        for (k, p) in lieux.de("hopitaux").filter(|x| courant.en_service(x.0)) {
            let infirmiers = soignants.iter().filter(|q| q.distance(p) <= r.rayon_hopital).count();
            let presents = infirmiers + emplois.0.get(&k).map_or(0, |e| e.qualifies as usize);
            let servis = (presents as f32 * r.lits_par_soignant) as u16;
            let lits = if lieux.exigee(k) == 0 { lits } else { lits.min(servis) };
            if lits > 0 {
                let (numero, secteur) = (k | HOPITAL_FIXE, Some((p, r.rayon_hopital)));
                v.push(Hopital { numero, lits, secteur, eau: courant.eau_de_l_hopital(k) });
            }
        }
    }
    v
}

/// Un blessé qui compte pour [`operations`] : à opérer, ou opéré, dans son lit.
pub(super) fn a_l_hopital(b: Blessure) -> bool {
    matches!(b, Blessure::Grave { .. } | Blessure::Operee { .. })
}

/// Opérations (A-18) : les blessés graves que prend un hôpital qui a un lit libre, ceux qui ont le moins de temps
/// d'abord, tous créneaux confondus ; rend celles des patients du créneau `creneau_du_tick`, par leur numéro.
pub(super) fn operations(
    hopitaux: &[Hopital],
    personnes: impl Iterator<Item = (u32, Endroit, Blessure)>,
    creneau_du_tick: u64,
) -> BTreeMap<u32, Operation> {
    let mut occupes: BTreeMap<u32, u16> = BTreeMap::new();
    let mut graves: Vec<(u64, u32, Endroit)> = Vec::new();
    for (numero, ou, blessure) in personnes {
        match blessure {
            Blessure::Operee { hopital, .. } => *occupes.entry(hopital).or_insert(0) += 1,
            Blessure::Grave { meurt_au } => graves.push((meurt_au, numero, ou)),
            _ => {}
        }
    }
    graves.sort_unstable_by_key(|g| (g.0, g.1));
    let mut choisies = BTreeMap::new();
    for (_, numero, ou) in graves {
        let libre = |h: &&Hopital| h.prend(ou) && occupes.get(&h.numero).copied().unwrap_or(0) < h.lits;
        if let Some(h) = hopitaux.iter().find(libre) {
            *occupes.entry(h.numero).or_insert(0) += 1;
            if creneau(numero) == creneau_du_tick {
                let operation = Operation { hopital: h.numero, depot: h.secteur.map(|x| x.0), eau: h.eau };
                choisies.insert(numero, operation);
            }
        }
    }
    choisies
}

/// Un blessé, pour [`soins`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Patient {
    /// Où il est ; `None` : nulle part, personne ne le soigne.
    pub(super) ou: Option<Endroit>,
    /// Matériel médical de son inventaire.
    pub(super) materiel: f32,
    /// Blessure.
    pub(super) blessure: Blessure,
}

impl Patient {
    /// Ce qu'un infirmier lui donnerait (matériel, ticks de sursis) : blessé léger pas encore
    /// soigné et sans matériel, ce qui manque à un pansement ; blessé grave, de quoi le
    /// stabiliser (`h` : la période en heures). Rien s'il n'est nulle part.
    fn besoin(&self, r: &ReglesSante, h: f32) -> Option<(f32, u64)> {
        self.ou?;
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

/// Qui soigne à bord d'un véhicule sanitaire, avec le matériel du bord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Equipe {
    /// Son équipage.
    Equipage,
    /// Il n'en a pas (une ambulance trouvée) : un infirmier parmi ses passagers.
    Infirmier,
}

impl Equipe {
    /// Celle de `v`, si c'est un véhicule sanitaire.
    pub(super) fn de(v: &Motorisation) -> Option<Equipe> {
        v.soins.then_some(if v.conducteur { Equipe::Infirmier } else { Equipe::Equipage })
    }
}

/// Un infirmier apte, pour [`soins`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct Infirmier {
    /// Numéro.
    numero: u32,
    /// Entité.
    entite: Entity,
    /// Où il est.
    ou: Endroit,
    /// Matériel médical de sa trousse.
    materiel: f32,
}

/// Soins des infirmiers (A-18), une fois par seconde (`h` : la période en heures) : chaque
/// blessé, par rang, est pris par l'infirmier le plus proche à moins de `rayon_soins`, ou à bord du même porteur,
/// qui a de quoi (à égalité, le plus petit numéro). À bord d'un véhicule sanitaire (`sanitaires`, par numéro), il y a de
/// quoi, et c'est son équipage qui soigne, s'il en a un ([`Equipe`]). Blessé léger : l'infirmier lui donne de sa
/// trousse ce qui manque à un pansement. Blessé grave : il le stabilise, pour un peu de
/// matériel ; le délai avant sa mort ne court plus qu'à la vitesse `stabilisation`. Rend (rang,
/// matériel en plus, ticks de sursis) ; la trousse des infirmiers diminue dans `infirmiers`.
fn soins(
    r: &ReglesSante,
    patients: &[Patient],
    infirmiers: &mut [Infirmier],
    sanitaires: &BTreeMap<u32, Equipe>,
    h: f32,
) -> Vec<(usize, f32, u64)> {
    let mut faits = Vec::new();
    for (k, p) in patients.iter().enumerate() {
        let (Some(ou), Some((besoin, gagne))) = (p.ou, p.besoin(r, h)) else { continue };
        let equipe = if let Endroit::Bord(n) = ou { sanitaires.get(&n) } else { None };
        if equipe != Some(&Equipe::Equipage) {
            // Dans une ambulance, sa trousse ne sert pas.
            let pris = if equipe.is_some() { 0.0 } else { besoin };
            let choisi = infirmiers
                .iter_mut()
                .filter(|i| i.materiel >= pris)
                .filter_map(|i| Some((ou.distance(i.ou).filter(|d| *d <= r.rayon_soins)?, i)))
                .min_by(|(a, i), (b, j)| a.total_cmp(b).then(i.numero.cmp(&j.numero)));
            let Some((_, i)) = choisi else { continue };
            i.materiel -= pris;
        }
        // Pansement : le matériel passe dans son inventaire ; stabilisation : le matériel est usé.
        faits.push((k, if gagne == 0 { besoin } else { 0.0 }, gagne));
    }
    faits
}

/// Soins aux blessés du créneau ([`soins`]), avant les suites des blessures : sur
/// les santés lues (`lues`), et sur celles des infirmiers d'un autre créneau.
pub(super) fn soigner(
    r: &ReglesSante,
    registre: &Registre,
    sanitaires: &BTreeMap<u32, Equipe>,
    personnes: &mut Query<Personne>,
    lues: &mut [Lue],
) {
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
            let ou = Endroit::de(m.map(|m| m.pos), a_bord.map(|b| b.vehicule))?;
            Some(Infirmier { numero: u.numero, entite: e, ou, materiel: s.provisions.materiel })
        })
        .collect();
    let avant: Vec<f32> = infirmiers.iter().map(|i| i.materiel).collect();
    let faits = soins(r, &patients, &mut infirmiers, sanitaires, H);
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
    fn chacun_son_hopital_et_le_plus_presse_d_abord() {
        let o = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        let (terre, navire) = (
            Hopital { numero: 7, lits: 1, secteur: Some((o, 30.0)), eau: false },
            Hopital { numero: 9, lits: 1, secteur: None, eau: true },
        );
        let grave = |meurt_au| Blessure::Grave { meurt_au };
        let ici = Endroit::Sol(o.offset([10.0, 0.0]));
        // Des numéros qui se suivent : tous du même créneau.
        let blesses = [
            (1, ici, grave(500)),
            (2, ici, grave(400)),
            (3, Endroit::Sol(o.offset([50.0, 0.0])), grave(100)),
            (4, Endroit::Bord(9), grave(900)),
            (5, Endroit::Bord(8), grave(100)),
        ];
        let faites = operations(&[terre, navire], blesses.into_iter(), creneau(1));
        let ou: Vec<(u32, u32)> = faites.iter().map(|(&k, x)| (k, x.hopital)).collect();
        assert_eq!(ou, [(2, 7), (4, 9)]);
        // Un lit pris : le suivant attend.
        let occupe = [(6, Endroit::Bord(9), Blessure::Operee { hopital: 9, fin: 50 })];
        let faites = operations(&[navire], blesses.into_iter().chain(occupe), creneau(1));
        assert!(faites.is_empty());
    }

    #[test]
    fn une_operation_prend_tout_ou_rien() {
        let mut r = ReglesSante::uniformes(IdRessource(0), 1.0);
        (r.sang_chirurgie, r.eau_chirurgie) = (2.0, 20.0);
        let o = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        let sans_eau = Operation { hopital: 7, depot: Some(o), eau: false };
        let soins = Provisions { rations: 1.0, eau: 2.0, medicaments: 1.0, materiel: 1.5, ..Provisions::default() };
        let mut s = Sante { provisions: soins, sang: 2.0, ..Sante::neuve(None) };
        let avant = s;
        assert_eq!(sans_eau.commencer(&r, &mut s), None);
        assert_eq!(s, avant, "rien n'est pris");
        // Au robinet, l'eau ne coûte rien.
        assert_eq!(Operation { eau: true, ..sans_eau }.commencer(&r, &mut s), Some(7));
        assert_eq!((s.provisions.eau, s.provisions.materiel, s.sang), (2.0, 0.5, 0.0));
        // À bord d'un navire, tout est fourni.
        assert_eq!(Operation { depot: None, ..sans_eau }.commencer(&r, &mut s), Some(7));
    }

    #[test]
    fn l_infirmier_soigne_et_stabilise_a_portee() {
        let mut r = ReglesSante::uniformes(IdRessource(0), 1.0);
        (r.rayon_soins, r.stabilisation, r.materiel_stabilisation_par_heure) = (30.0, 0.25, 0.25);
        r.materiel_legere = 0.2;
        let o = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        let p = |pos: Option<Pos>, materiel: f32, blessure: Blessure| Patient {
            ou: Endroit::de(pos, None),
            materiel,
            blessure,
        };
        let h = 1.0 / 3600.0;
        let patients = [
            // Un indemne.
            p(Some(o), 3.0, Blessure::Aucune),
            // Un blessé léger sans matériel à 10 m, un autre à 50 m (trop loin).
            p(Some(o.offset([10.0, 0.0])), 0.0, Blessure::Legere { gueri_au: 0 }),
            p(Some(o.offset([50.0, 0.0])), 0.0, Blessure::Legere { gueri_au: 0 }),
            // Un blessé grave à 20 m ; un autre nulle part.
            p(Some(o.offset([0.0, 20.0])), 0.0, Blessure::Grave { meurt_au: 1000 }),
            p(None, 0.0, Blessure::Grave { meurt_au: 1000 }),
        ];
        // L'infirmier, sa trousse pleine ; un autre à 25 m, plus loin de chacun.
        let infirmier = |numero: u32, pos: Pos, materiel: f32| Infirmier {
            numero,
            entite: Entity::from_raw_u32(numero).unwrap(),
            ou: Endroit::Sol(pos),
            materiel,
        };
        let aucun = BTreeMap::new();
        let mut infirmiers = [infirmier(1, o, 3.0), infirmier(2, o.offset([-25.0, 0.0]), 3.0)];
        let faits = soins(&r, &patients, &mut infirmiers, &aucun, h);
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
        assert!(soins(&r, &patients, &mut vides, &aucun, h).is_empty());
        assert!(soins(&r, &patients, &mut [], &aucun, h).is_empty());
    }

    #[test]
    fn a_bord_l_infirmier_du_meme_vehicule_ou_l_equipage_sanitaire() {
        let mut r = ReglesSante::uniformes(IdRessource(0), 1.0);
        (r.rayon_soins, r.stabilisation, r.materiel_stabilisation_par_heure) = (30.0, 0.25, 0.25);
        r.materiel_legere = 0.2;
        let o = Pos { tile: TileId { ix: 104, iy: 6848 }, local: [0.0, 0.0] };
        let blesse = |ou, blessure| Patient { ou: Some(ou), materiel: 0.0, blessure };
        let grave = Blessure::Grave { meurt_au: 1000 };
        // Dans le camion 5, qui roule avec un infirmier ; dans le camion 6, qui n'en a pas ; au sol, à côté du premier ;
        // dans le véhicule sanitaire 7, sans infirmier ; dans l'ambulance 8, avec un infirmier sans rien sur lui ; dans
        // l'ambulance 9, qui n'en a pas.
        let patients = [
            blesse(Endroit::Bord(5), grave),
            blesse(Endroit::Bord(6), grave),
            blesse(Endroit::Sol(o), grave),
            blesse(Endroit::Bord(7), grave),
            blesse(Endroit::Bord(7), Blessure::Legere { gueri_au: 0 }),
            blesse(Endroit::Bord(8), grave),
            blesse(Endroit::Bord(9), grave),
        ];
        let infirmier = |numero: u32, vehicule, materiel| {
            let entite = Entity::from_raw_u32(numero).unwrap();
            Infirmier { numero, entite, ou: Endroit::Bord(vehicule), materiel }
        };
        let mut infirmiers = [infirmier(1, 5, 3.0), infirmier(2, 8, 0.0)];
        let sanitaires = BTreeMap::from([(7, Equipe::Equipage), (8, Equipe::Infirmier), (9, Equipe::Infirmier)]);
        let faits = soins(&r, &patients, &mut infirmiers, &sanitaires, 1.0);
        assert_eq!(faits, [(0, 0.0, 15), (3, 0.0, 15), (4, 0.2, 0), (5, 0.0, 15)]);
        // Sa trousse n'a payé que le sien.
        assert_eq!([infirmiers[0].materiel, infirmiers[1].materiel], [2.75, 0.0]);
    }
}
