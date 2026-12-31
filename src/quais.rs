//! Quais : dans un port ou une gare tenus, des unités montent à bord d'un navire ou d'un train, et en descendent
//! (A-18, D-03). Un engin de débarquement échoué qui vient en chercher a le sien, au bord de l'eau (G-06).
//!
//! Ce qui porte du monde et s'arrête là l'annonce chaque seconde ([`Arret`]) ; s'il est à portée d'un lieu tenu, il
//! y a son **quai** ([`Quais`]), ou les chalands du port s'il est trop grand pour ses bassins à cette heure
//! ([`Escales::part`]). Une unité à qui on ordonne d'embarquer va au lieu ; dans son emprise, elle demande à
//! monter ([`DemandeEmbarquement`]), et il en passe tant par minute, à pied ou véhicules, tant que le bord a de la
//! place. Un véhicule monte avec ceux qu'il porte. L'ordre Débarquer fait l'inverse, jusqu'au dernier
//! ([`TousATerre`]).
//!
//! En outre-mer, les **blessés de guerre** à bord sont rapatriés ([`Rapatrie`]) : ils quittent la partie.
//!
//! Les unités ne lisent que [`Quais`], et les quais ne connaissent ni les navires ni les trains : chacun annonce les
//! siens, et finit lui-même son ordre.

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::{FRAC_PI_2, TAU};

use bevy::prelude::*;

use beta1_common::catalogue::{Acces, IdNavire, IdUnite};
use beta1_common::geo::Pos;
use beta1_common::tile::sections::GRID;

use crate::aeronefs::{DemandeEmbarquement, Embarque, SoutesAeronefs};
use crate::app::{Phase, Tick, a_son_tour, secondes};
use crate::catalogue::Catalogue;
use crate::descente::{Descente, Occupees};
use crate::etat::Inscrire;
use crate::horaire;
use crate::logistique::Service;
use crate::navigation::escales::Escales;
use crate::passagers::{Passager, charges};
use crate::sante::{Blessure, Sante};
use crate::tiles::greve::Greve;
use crate::tiles::terrain::a_pied;
use crate::tiles::{ActiverTile, TileActive, TilesActives};
use crate::unites::depannage::Attelages;
use crate::unites::{ABord, Mobile, Unite};

/// Période des quais (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Écart des points où l'on cherche la terre ferme autour du centre d'un port (m).
const PAS: f32 = 10.0;
/// Rayon où l'on attend de monter à bord, sur une grève (m) : la place de tout ce que porte un engin.
const RAYON_GREVE: f32 = 50.0;

/// Un navire ou un train à l'arrêt, où l'on peut monter : annoncé toutes les secondes (ensemble [`Annonces`]).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Arret {
    /// Son numéro.
    pub contenant: u32,
    /// Où il est.
    pub pos: Pos,
    /// À quoi il est arrêté.
    pub ou: Arrimage,
    /// Son type, si c'est un navire : tous les bassins ne le reçoivent pas.
    pub navire: Option<IdNavire>,
    /// Ses places : à pied, véhicules.
    pub places: (u16, u16),
    /// Il a l'ordre de mettre à terre tous ceux qu'il porte.
    pub debarque: bool,
}

/// À quoi est arrêté ce qui porte du monde.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Arrimage {
    /// Au port tenu le plus proche, à portée.
    AuPort,
    /// À ce lieu.
    AuLieu(u32),
    /// À une grève : le bord de l'eau, et ceux qui montent à bord par minute.
    ALaGreve {
        /// La terre découverte la plus proche de sa rampe.
        bord: Pos,
        /// Unités par minute.
        passages: f32,
    },
}

/// Un contenant qui en avait l'ordre n'a plus personne à mettre à terre, ou n'a pas de quai (ensemble
/// [`Passages`]).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TousATerre {
    /// Son numéro.
    pub contenant: u32,
}

/// Une unité vient d'être mise à terre par un navire ou un train (phase Logistique) : le commandement lui donne la
/// consigne de sa formation.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MiseATerre {
    /// Numéro de l'unité.
    pub unite: u32,
}

/// Un blessé de guerre est rapatrié (phase Logistique) : le plugin des unités le retire de la partie.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rapatrie {
    /// Numéro de l'unité.
    pub unite: u32,
}

/// Le quai d'un navire ou d'un train.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quai {
    /// Le port ou la gare (indice du lieu, [`crate::lieux::Lieux`]) ; `None` : une grève.
    pub lieu: Option<u32>,
    /// Son centre.
    pub centre: Pos,
    /// Rayon de son emprise (m) : dedans, une unité peut monter à bord.
    pub rayon: f32,
    /// Unités qui montent ou descendent par minute, à cette heure.
    pub passages: f32,
    /// En outre-mer : les blessés de guerre y restent.
    pub outre_mer: bool,
    /// La terre ferme la plus proche du centre ; `None` : la tile n'est pas encore en service, ou n'est que d'eau.
    pub terre: Option<Pos>,
    /// Où est le contenant.
    pub pos: Pos,
    /// Ses places : à pied, véhicules.
    pub places: (u16, u16),
    /// Il met à terre ceux qu'il porte.
    pub debarque: bool,
    /// C'est un navire contre le quai, pas au mouillage devant le port : de la terre, on y monte à pied, les zombies aussi
    /// (G-02).
    pub accoste: bool,
}

/// Quai de chaque contenant arrêté à un lieu tenu, et derniers rapatriements.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Quais {
    /// Quai de chaque navire et de chaque train, par son numéro.
    pub a_quai: BTreeMap<u32, Quai>,
    /// Dernier rapatriement depuis chacun : quand, et où.
    rapatriements: BTreeMap<u32, (u64, Pos)>,
}

impl Quais {
    /// Navires et trains qui ont rapatrié des blessés de guerre depuis moins de `duree` ticks, et où.
    pub fn rapatriements(&self, tick: u64, duree: u64) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let recents = self.rapatriements.iter().filter(move |(_, (depuis, _))| tick < depuis + duree);
        recents.map(|(&n, &(_, p))| (n, p))
    }
}

/// Mise à terre depuis les navires et les trains (phase Logistique) : qui lit ce qu'ils ont débarqué se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Debarquements;

/// Les contenants à l'arrêt s'annoncent ([`Arret`]), avant que les quais soient revus.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Annonces;

/// Les quais font monter et descendre : qui finit l'ordre d'un contenant ([`TousATerre`]) se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Passages;

/// Plugin des quais.
pub struct QuaisPlugin;

impl Plugin for QuaisPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Quais>("quais");
        app.init_resource::<Quais>()
            .add_message::<Arret>()
            .add_message::<TousATerre>()
            .add_message::<MiseATerre>()
            .add_message::<Rapatrie>()
            .configure_sets(
                FixedUpdate,
                (
                    Debarquements.in_set(Phase::Logistique).before(SoutesAeronefs).before(Service),
                    (Annonces, Passages).chain().in_set(Debarquements),
                ),
            )
            .add_systems(FixedUpdate, (accoster, embarquer, mettre_a_terre, rapatrier).chain().in_set(Passages));
    }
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

/// Donne leur quai à ceux qui s'arrêtent à un lieu tenu, le port le plus proche d'abord ; ils le gardent tant qu'ils
/// y restent et qu'il est tenu.
fn accoster(
    (tick, catalogue, escales): (Res<Tick>, Res<Catalogue>, Escales),
    (actives, tiles): (Res<TilesActives>, Query<&'static TileActive>),
    mut arrets: MessageReader<Arret>,
    mut quais: ResMut<Quais>,
    (mut activer, mut finis): (MessageWriter<ActiverTile>, MessageWriter<TousATerre>),
) {
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS) {
        return;
    }
    let lieux = &escales.tenue.lieux;
    let greve = Greve { actives: &actives, tiles: &tiles };
    // Lus une fois pour tous ceux qui s'arrêtent : ils sont à trier parmi tous les lieux du pays, et peu sont tenus.
    let tenus = escales.ports().filter(|&(k, _)| escales.tenue.tenu(k));
    let ports: Vec<(u32, Pos, f32)> = tenus.filter_map(|(k, p)| Some((k, p, escales.escale(k)?.1.portee))).collect();
    let mut a_quai = BTreeMap::new();
    let mut attendues = BTreeSet::new();
    for a in arrets.read() {
        let (pos, places, debarque) = (a.pos, a.places, a.debarque);
        if let Arrimage::ALaGreve { bord, passages } = a.ou {
            let (centre, terre) = (bord, Some(bord));
            let greve = Quai {
                lieu: None,
                centre,
                rayon: RAYON_GREVE,
                passages,
                outre_mer: false,
                terre,
                pos,
                places,
                debarque,
                accoste: false,
            };
            a_quai.insert(a.contenant, greve);
            continue;
        }
        let ici = if let Arrimage::AuLieu(k) = a.ou { Some(k) } else { None };
        let ouvert = |k: u32| (ici == Some(k) || escales.y_est(k, a.pos)) && escales.tenue.tenu(k);
        let garde = quais.a_quai.get(&a.contenant).copied().filter(|q| q.lieu.is_some_and(ouvert));
        let nouveau = || {
            let (lieu, centre) = match ici {
                Some(k) => (k, lieux.position(k).filter(|_| ouvert(k))?),
                None => {
                    let proches = ports.iter().map(|&(k, p, portee)| (a.pos.distance(p), k, p, portee));
                    let a_portee = proches.filter(|(d, _, _, portee)| d <= portee);
                    let port = a_portee.min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)))?;
                    (port.1, port.2)
                }
            };
            let rayon = lieux.genre(&catalogue, lieu)?.rayon;
            let outre_mer = lieux.exigee(lieu) == 0;
            Some(Quai {
                lieu: Some(lieu),
                centre,
                rayon,
                passages: 0.0,
                outre_mer,
                terre: None,
                pos,
                places,
                debarque,
                accoste: false,
            })
        };
        let Some(q) = garde.or_else(nouveau) else {
            if a.debarque {
                finis.write(TousATerre { contenant: a.contenant });
            }
            continue;
        };
        let terre = q.terre.or_else(|| terre_ferme(&greve, q.centre, q.rayon));
        // Un port d'outre-mer n'a pas de garnison : personne d'autre n'en réveille la tile.
        if terre.is_none() || a.debarque {
            attendues.insert(terre.map_or(q.centre.tile, |p| p.tile));
        }
        // La marée monte et descend sous un navire à quai.
        let navire = a.navire.and_then(|g| catalogue.navire(g));
        let part = q.lieu.zip(navire).map_or(1.0, |(k, t)| escales.part(k, t));
        let accoste = q.lieu.zip(navire).and_then(|(k, t)| escales.acces(k, t)) == Some(Acces::AQuai);
        let escale = q.lieu.and_then(|k| lieux.genre(&catalogue, k)).and_then(|t| t.escale);
        let passages = escale.map_or(0.0, |e| e.passages) * part;
        // Ses places aussi : il prend ou débarque des colons à quai.
        a_quai.insert(a.contenant, Quai { terre, passages, pos, places, debarque, accoste, ..q });
    }
    activer.write_batch(attendues.into_iter().map(ActiverTile));
    if quais.a_quai != a_quai {
        quais.a_quai = a_quai;
    }
}

/// Fait monter à bord les unités arrivées au lieu, par contenant puis par unité croissants, à son débit et dans la
/// limite des places. Un véhicule attelé attend d'être dételé.
fn embarquer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (quais, attelages): (Res<Quais>, Res<Attelages>),
    mut lues: MessageReader<DemandeEmbarquement>,
    au_sol: Query<&Unite, With<Mobile>>,
    a_bord: Query<(&Unite, &ABord)>,
    mut embarques: MessageWriter<Embarque>,
) {
    let demandes: BTreeSet<(u32, u32)> =
        lues.read().filter(|d| quais.a_quai.contains_key(&d.vehicule)).map(|d| (d.vehicule, d.unite)).collect();
    if demandes.is_empty() || !a_son_tour(tick.0, PERIODE, horaire::QUAIS) {
        return;
    }
    let candidates: BTreeSet<u32> = demandes.iter().map(|d| d.1).collect();
    let genres: BTreeMap<u32, IdUnite> =
        au_sol.iter().filter(|u| candidates.contains(&u.numero)).map(|u| (u.numero, u.genre)).collect();
    let mut charges = charges(&catalogue, a_bord.iter());
    let mut restent: BTreeMap<u32, usize> = BTreeMap::new();
    for (contenant, unite) in demandes {
        let (Some(q), Some(&genre)) = (quais.a_quai.get(&contenant), genres.get(&unite)) else { continue };
        let reste = restent.entry(contenant).or_insert_with(|| passages(q.passages, tick.0));
        let attele = attelages.0.iter().any(|(tracteur, r)| *tracteur == unite || r.numero == unite);
        if *reste == 0 || attele {
            continue;
        }
        let (pieds, vehicules) = match catalogue.est_vehicule(genre) {
            true => (charges.get(&unite).map_or(0, |c| c.0), 1),
            false => (1, 0),
        };
        let bord = charges.entry(contenant).or_default();
        if bord.0 + pieds > usize::from(q.places.0) || bord.1 + vehicules > usize::from(q.places.1) {
            continue;
        }
        (bord.0, bord.1) = (bord.0 + pieds, bord.1 + vehicules);
        *reste -= 1;
        embarques.write(Embarque { unite, vehicule: contenant });
    }
}

/// Met à terre, au débit du lieu, ceux que portent les contenants qui en ont l'ordre : par formation, puis par rang,
/// sur la terre ferme libre la plus proche de son centre ; ceux qu'on opère restent. Tous à terre, l'ordre est fait.
#[allow(clippy::type_complexity)]
fn mettre_a_terre(
    (tick, catalogue, quais): (Res<Tick>, Res<Catalogue>, Res<Quais>),
    a_bord: Query<(&Unite, &ABord, Option<&Sante>)>,
    mut descente: Descente,
    mut finis: MessageWriter<TousATerre>,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS) || !quais.a_quai.values().any(|q| q.debarque) {
        return;
    }
    let mut occupees = Occupees::default();
    for (&contenant, q) in quais.a_quai.iter().filter(|(_, q)| q.debarque) {
        let siens = a_bord.iter().filter(|(_, b, s)| {
            // Un opéré garde son lit ; un blessé de guerre, en outre-mer, est rapatrié.
            let reste = |s: &Sante| matches!(s.blessure, Blessure::Operee { .. }) || q.outre_mer && s.blesse_guerre;
            b.vehicule == contenant && !s.is_some_and(reste)
        });
        let mut siens: Vec<Passager> = siens.map(|(u, _, s)| Passager::de(&catalogue, u, s)).collect();
        if siens.is_empty() {
            info!("{contenant} : fin du débarquement à quai");
            finis.write(TousATerre { contenant });
            continue;
        }
        let Some(terre) = q.terre else { continue };
        siens.sort_unstable();
        let partants: Vec<(u32, bool)> =
            siens.iter().take(passages(q.passages, tick.0)).map(|p| (p.numero, p.vehicule)).collect();
        descente.descendre((terre, FRAC_PI_2), &partants, &mut occupees);
    }
}

/// Rapatrie les blessés de guerre à bord de ceux qui sont à quai en outre-mer, au débit du port.
fn rapatrier(
    tick: Res<Tick>,
    mut quais: ResMut<Quais>,
    a_bord: Query<(&Unite, &ABord, &Sante)>,
    mut partis: MessageWriter<Rapatrie>,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS) || !quais.a_quai.values().any(|q| q.outre_mer) {
        return;
    }
    let mut blesses: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let outre_mer: BTreeSet<u32> = quais.a_quai.iter().filter(|(_, q)| q.outre_mer).map(|(&n, _)| n).collect();
    // Le contenant d'abord : la plupart de ceux qui sont à bord n'y sont pas à quai, et on ne lit pas leur santé.
    for (u, b, _) in a_bord.iter().filter(|(_, b, s)| outre_mer.contains(&b.vehicule) && s.blesse_guerre) {
        blesses.entry(b.vehicule).or_default().insert(u.numero);
    }
    for (contenant, siens) in blesses {
        let Some(&q) = quais.a_quai.get(&contenant).filter(|q| q.outre_mer) else { continue };
        let partants: Vec<u32> = siens.into_iter().take(passages(q.passages, tick.0)).collect();
        if !partants.is_empty() {
            info!("{contenant} : {} blessés de guerre rapatriés", partants.len());
            quais.rapatriements.insert(contenant, (tick.0, q.pos));
            partis.write_batch(partants.into_iter().map(|unite| Rapatrie { unite }));
        }
    }
}

crate::etat::format::sauver_struct!(Quai {
    lieu,
    centre,
    rayon,
    passages,
    outre_mer,
    terre,
    pos,
    places,
    debarque,
    accoste
});
crate::etat::format::sauver_struct!(Quais { a_quai, rapatriements });

#[cfg(test)]
mod tests {
    use super::*;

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
