//! Quais : dans un port tenu, des unités montent à bord d'un navire, et en descendent (A-18, D-03).
//!
//! Un navire arrêté à portée d'un port tenu y a son **quai** ([`Quais`]), revu une fois par seconde. Une unité à
//! qui on ordonne d'embarquer va au port ; dans son emprise, elle demande à monter ([`DemandeEmbarquement`]),
//! et le port en fait passer tant par minute, à pied ou véhicules, tant que le bord a de la place. Un véhicule
//! monte avec ceux qu'il porte. L'ordre Débarquer fait l'inverse ([`OrdreNavire::MettreATerre`]).
//!
//! En outre-mer, les **blessés de guerre** à bord sont rapatriés ([`Rapatrie`]) : ils quittent la partie.
//!
//! Les unités ne lisent que [`Quais`] : elles ignorent les navires, comme les navires ignorent leurs trajets.

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::{FRAC_PI_2, TAU};

use bevy::prelude::*;

use beta1_common::catalogue::IdUnite;
use beta1_common::geo::Pos;
use beta1_common::tile::sections::GRID;

use super::{Greve, MiseATerre, Nage, Navire, OrdreNavire, PERIODE};
use crate::aeronefs::{Debarque, DemandeEmbarquement, Embarque};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::navettes::Passager;
use crate::navigation::escales::Escales;
use crate::sante::{Blessure, Sante};
use crate::tiles::terrain::a_pied;
use crate::tiles::{ActiverTile, TileActive, TilesActives};
use crate::unites::depannage::Attelages;
use crate::unites::{ABord, Mobile, Unite};

/// Écart des points où l'on cherche la terre ferme autour du centre d'un port (m).
const PAS: f32 = 10.0;

/// Le quai d'un navire.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quai {
    /// Le port (indice du lieu, [`crate::lieux::Lieux`]).
    pub port: u32,
    /// Son centre.
    pub centre: Pos,
    /// Rayon de son emprise (m) : dedans, une unité peut monter à bord.
    pub rayon: f32,
    /// Unités qui montent ou descendent par minute.
    pub passages: f32,
    /// En outre-mer : les blessés de guerre y restent.
    pub outre_mer: bool,
    /// La terre ferme la plus proche du centre ; `None` : la tile n'est pas encore en service, ou n'est que d'eau.
    pub terre: Option<Pos>,
}

/// Quai de chaque navire arrêté à un port tenu, et derniers rapatriements.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Quais {
    /// Quai de chaque navire, par son numéro.
    pub navires: BTreeMap<u32, Quai>,
    /// Dernier rapatriement depuis chaque navire : quand, et où.
    rapatriements: BTreeMap<u32, (u64, Pos)>,
}

impl Quais {
    /// Navires qui ont rapatrié des blessés de guerre depuis moins de `duree` ticks, et où.
    pub fn rapatriements(&self, tick: u64, duree: u64) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let recents = self.rapatriements.iter().filter(move |(_, (depuis, _))| tick < depuis + duree);
        recents.map(|(&n, &(_, p))| (n, p))
    }
}

/// Un blessé de guerre est rapatrié (phase Logistique) : le plugin des unités le retire de la partie.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rapatrie {
    /// Numéro de l'unité.
    pub unite: u32,
}

/// Inscrit les quais au plugin des navires, qui en ordonne les systèmes.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_ressource::<Quais>("navires.quais").init_resource::<Quais>().add_message::<Rapatrie>();
}

/// Unités qui passent à la seconde du tick `t`, à `par_minute` : le compte tombe juste chaque minute.
fn passages(par_minute: f32, t: u64) -> usize {
    let jusque = |seconde: u64| (f64::from(par_minute) * seconde as f64 / 60.0).floor() as u64;
    let seconde = t / PERIODE;
    (jusque(seconde + 1) - jusque(seconde)) as usize
}

/// Le premier point de terre ferme autour de `centre`, par anneaux, à moins de `rayon`.
fn terre_ferme(greve: &Greve, centre: Pos, rayon: f32) -> Option<Pos> {
    let anneau = |k: usize| {
        let n = (6 * k).max(1);
        (0..n).map(move |i| {
            let (r, a) = (k as f32 * PAS, TAU * i as f32 / n as f32);
            centre.offset([r * a.cos(), r * a.sin()]).normalized()
        })
    };
    let praticable = |p: &Pos| greve.case_de(*p).is_some_and(|(t, k)| a_pied(t.passage(k % GRID, k / GRID)));
    (0..=(rayon / PAS) as usize).flat_map(anneau).find(praticable)
}

/// Donne leur quai aux navires arrêtés à un port tenu, le plus proche d'abord ; ils le gardent tant qu'ils y
/// restent et qu'il est tenu.
pub(super) fn accoster(
    (tick, catalogue, escales): (Res<Tick>, Res<Catalogue>, Escales),
    (actives, tiles): (Res<TilesActives>, Query<&'static TileActive>),
    navires: Query<(&Navire, &Nage, &OrdreNavire)>,
    mut quais: ResMut<Quais>,
    mut activer: MessageWriter<ActiverTile>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let greve = Greve { actives: &actives, tiles: &tiles };
    let ouvert = |k: u32, p: Pos| escales.y_est(k, p) && escales.tenue.tenu(k);
    let mut a_quai = BTreeMap::new();
    let mut attendues = BTreeSet::new();
    for (n, nage, ordre) in &navires {
        let porte = catalogue.navire(n.genre).is_some_and(|t| t.passagers > 0 || t.vehicules > 0);
        let arrete = nage.vitesse == 0.0 && matches!(ordre, OrdreNavire::Tenir | OrdreNavire::MettreATerre { .. });
        if !(porte && arrete) {
            continue;
        }
        let garde = quais.navires.get(&n.numero).copied().filter(|q| ouvert(q.port, nage.pos));
        let nouveau = || {
            let ouverts = escales.ports().filter(|&(k, _)| ouvert(k, nage.pos));
            let (port, centre) =
                ouverts.min_by(|a, b| nage.pos.distance(a.1).total_cmp(&nage.pos.distance(b.1)).then(a.0.cmp(&b.0)))?;
            let (rayon, passages) =
                escales.tenue.lieux.genre(&catalogue, port).and_then(|t| Some((t.rayon, t.escale?.passages)))?;
            let outre_mer = escales.tenue.lieux.exigee(port) == 0;
            Some(Quai { port, centre, rayon, passages, outre_mer, terre: None })
        };
        let Some(mut q) = garde.or_else(nouveau) else { continue };
        if q.terre.is_none() {
            q.terre = terre_ferme(&greve, q.centre, q.rayon);
        }
        // Un port d'outre-mer n'a pas de garnison : personne d'autre n'en réveille la tile.
        let tile = q.terre.map_or(q.centre.tile, |p| p.tile);
        if q.terre.is_none() || matches!(ordre, OrdreNavire::MettreATerre { .. }) {
            attendues.insert(tile);
        }
        a_quai.insert(n.numero, q);
    }
    activer.write_batch(attendues.into_iter().map(ActiverTile));
    if quais.navires != a_quai {
        quais.navires = a_quai;
    }
}

/// Ce que porte chacun, par son numéro : (à pied, véhicules) ; ceux que porte un véhicule embarqué comptent aussi
/// pour son navire.
fn charges<'a>(catalogue: &Catalogue, a_bord: impl Iterator<Item = (&'a Unite, &'a ABord)>) -> Charges {
    let mut charges = Charges::new();
    let mut embarques = Vec::new();
    for (u, b) in a_bord {
        let c = charges.entry(b.vehicule).or_default();
        if catalogue.est_vehicule(u.genre) {
            c.1 += 1;
            embarques.push((u.numero, b.vehicule));
        } else {
            c.0 += 1;
        }
    }
    for (vehicule, navire) in embarques {
        let dedans = charges.get(&vehicule).map_or(0, |c| c.0);
        charges.entry(navire).or_default().0 += dedans;
    }
    charges
}

/// Voir [`charges`].
type Charges = BTreeMap<u32, (usize, usize)>;

/// Fait monter à bord les unités arrivées au port, par navire puis par unité croissants, au débit du port et dans
/// la limite des places. Un véhicule attelé attend d'être dételé.
#[allow(clippy::too_many_arguments)]
pub(super) fn embarquer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (quais, attelages): (Res<Quais>, Res<Attelages>),
    mut lues: MessageReader<DemandeEmbarquement>,
    navires: Query<&Navire>,
    au_sol: Query<&Unite, With<Mobile>>,
    a_bord: Query<(&Unite, &ABord)>,
    mut embarques: MessageWriter<Embarque>,
) {
    let demandes: BTreeSet<(u32, u32)> =
        lues.read().filter(|d| quais.navires.contains_key(&d.vehicule)).map(|d| (d.vehicule, d.unite)).collect();
    if demandes.is_empty() || !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let candidates: BTreeSet<u32> = demandes.iter().map(|d| d.1).collect();
    let genres: BTreeMap<u32, IdUnite> =
        au_sol.iter().filter(|u| candidates.contains(&u.numero)).map(|u| (u.numero, u.genre)).collect();
    let types: BTreeMap<u32, _> = navires.iter().filter_map(|n| Some((n.numero, catalogue.navire(n.genre)?))).collect();
    let mut charges = charges(&catalogue, a_bord.iter());
    let mut restent: BTreeMap<u32, usize> = BTreeMap::new();
    for (navire, unite) in demandes {
        let (Some(q), Some(t), Some(&genre)) = (quais.navires.get(&navire), types.get(&navire), genres.get(&unite))
        else {
            continue;
        };
        let reste = restent.entry(navire).or_insert_with(|| passages(q.passages, tick.0));
        let attele = attelages.0.iter().any(|(tracteur, r)| *tracteur == unite || r.numero == unite);
        if *reste == 0 || attele {
            continue;
        }
        let (pieds, vehicules) = match catalogue.est_vehicule(genre) {
            true => (charges.get(&unite).map_or(0, |c| c.0), 1),
            false => (1, 0),
        };
        let bord = charges.entry(navire).or_default();
        if bord.0 + pieds > usize::from(t.passagers) || bord.1 + vehicules > usize::from(t.vehicules) {
            continue;
        }
        (bord.0, bord.1) = (bord.0 + pieds, bord.1 + vehicules);
        *reste -= 1;
        embarques.write(Embarque { unite, vehicule: navire });
    }
}

/// Met à terre dans le port, à son débit, ceux que portent les navires qui en ont l'ordre : par formation, puis par
/// rang, sur la terre ferme libre la plus proche de son centre ; ceux qu'on opère restent. Tous à terre, ou le quai perdu, le navire tient.
#[allow(clippy::type_complexity)]
pub(super) fn mettre_a_terre(
    (tick, catalogue, quais): (Res<Tick>, Res<Catalogue>, Res<Quais>),
    (actives, tiles): (Res<TilesActives>, Query<&'static TileActive>),
    mut navires: Query<(&Navire, &mut OrdreNavire)>,
    a_bord: Query<(&Unite, &ABord, Option<&Sante>)>,
    au_sol: Query<(&Unite, &Mobile)>,
    (mut sortie, mut a_terre): (MessageWriter<Debarque>, MessageWriter<MiseATerre>),
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut liste: Vec<_> =
        navires.iter_mut().filter(|(_, o)| matches!(**o, OrdreNavire::MettreATerre { .. })).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(n, _)| n.numero);
    let greve = Greve { actives: &actives, tiles: &tiles };
    let mut pris: Vec<(Pos, bool)> = au_sol.iter().map(|(u, m)| (m.pos, catalogue.est_vehicule(u.genre))).collect();
    for (n, ordre) in &mut liste {
        let quai = quais.navires.get(&n.numero);
        let siens = a_bord.iter().filter(|(_, b, s)| {
            // Un opéré garde son lit ; un blessé de guerre, en outre-mer, est rapatrié.
            let outre_mer = quai.is_some_and(|q| q.outre_mer);
            let reste = |s: &Sante| matches!(s.blessure, Blessure::Operee { .. }) || outre_mer && s.blesse_guerre;
            b.vehicule == n.numero && !s.is_some_and(reste)
        });
        let mut siens: Vec<Passager> = siens
            .map(|(u, ..)| Passager {
                formation: u.formation,
                rang: u.rang,
                numero: u.numero,
                vehicule: catalogue.est_vehicule(u.genre),
            })
            .collect();
        let Some(q) = quai.filter(|_| !siens.is_empty()) else {
            info!("navire {} : fin du débarquement au port", n.numero);
            **ordre = OrdreNavire::Tenir;
            continue;
        };
        let Some(terre) = q.terre else { continue };
        siens.sort_unstable();
        let partants: Vec<(u32, bool)> =
            siens.iter().take(passages(q.passages, tick.0)).map(|p| (p.numero, p.vehicule)).collect();
        for (unite, pos) in greve.places(terre, FRAC_PI_2, &partants, &pris) {
            // Le navire d'à côté ne prend pas la même place.
            pris.push((pos, partants.iter().any(|&(u, v)| u == unite && v)));
            sortie.write(Debarque { unite, pos });
            a_terre.write(MiseATerre { unite });
        }
    }
}

/// Rapatrie les blessés de guerre à bord des navires à quai en outre-mer, au débit du port.
pub(super) fn rapatrier(
    tick: Res<Tick>,
    mut quais: ResMut<Quais>,
    a_bord: Query<(&Unite, &ABord, &Sante)>,
    navires: Query<(&Navire, &Nage)>,
    mut partis: MessageWriter<Rapatrie>,
) {
    if !tick.0.is_multiple_of(PERIODE) || !quais.navires.values().any(|q| q.outre_mer) {
        return;
    }
    let mut blesses: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (u, b, _) in a_bord.iter().filter(|(_, _, s)| s.blesse_guerre) {
        blesses.entry(b.vehicule).or_default().insert(u.numero);
    }
    for (navire, siens) in blesses {
        let Some(q) = quais.navires.get(&navire).filter(|q| q.outre_mer) else { continue };
        let partants: Vec<u32> = siens.into_iter().take(passages(q.passages, tick.0)).collect();
        let Some((_, nage)) = navires.iter().find(|(n, _)| n.numero == navire) else { continue };
        if !partants.is_empty() {
            info!("navire {navire} : {} blessés de guerre rapatriés", partants.len());
            quais.rapatriements.insert(navire, (tick.0, nage.pos));
            partis.write_batch(partants.into_iter().map(|unite| Rapatrie { unite }));
        }
    }
}

crate::etat::format::sauver_struct!(Quai { port, centre, rayon, passages, outre_mer, terre });
crate::etat::format::sauver_struct!(Quais { navires, rapatriements });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::secondes;

    #[test]
    fn le_debit_tombe_juste_chaque_minute() {
        for par_minute in [6.0, 20.0, 60.0, 90.0] {
            let total: usize = (0..60).map(|s| passages(par_minute, secondes(s))).sum();
            assert_eq!(total, par_minute as usize, "{par_minute} par minute");
        }
        // Un par seconde au plus à ce débit, jamais tous d'un coup.
        assert!((0..60).all(|s| passages(20.0, secondes(s)) <= 1));
    }
}
