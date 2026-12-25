//! Soutien d'une base (CONSTRUCTIONS.md ; G-04, A-11) : groupes électrogènes, éclairages de périmètre et points de
//! traitement de l'eau.
//!
//! - Une installation qui consomme du courant prend celui de sa région ; région éteinte, celui du groupe bâti le plus
//!   proche à portée, l'un de ceux qui ont du carburant s'il y en a.
//! - Un **groupe** remplit son réservoir aux dépôts voisins, et ne brûle que si une installation compte sur lui, ou des
//!   soldats qui rechargent leurs batteries ([`Brancher`]).
//! - Un **éclairage** s'allume la nuit : il éclaire et attire les zombies ([`crate::lumieres`]).
//! - Un **point d'eau** puise dans l'eau douce à portée de sa pompe ; sans elle, il traite l'eau non potable d'un dépôt
//!   voisin. Il range l'eau potable dans son propre dépôt, et s'arrête quand ses cuves sont pleines.
//!
//! Il ne s'appelle de nulle part : il lit les constructions, demande aux dépôts, et dit ce que chacune fait
//! ([`EnService`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{Electrique, TraitementEau};
use beta1_common::geo::Pos;
use beta1_common::protocol::{C_A_SEC, C_EN_SERVICE, C_SANS_COURANT};
use beta1_common::tile::passage::eau_douce;

use crate::app::{Phase, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::constructions::installations::EnService;
use crate::constructions::{Construction, PlateformesPosees};
use crate::energie::{Brancher, Courant, DemandesDesLieux, GroupesEnMarche, MiseEnMarche, Source};
use crate::etat::Inscrire;
use crate::logistique::{
    Demande, Demandeur, Depot, DepotsPrets, Livraison, MisesAuSol, Service, StocksDeConstruction, VIDE,
};
use crate::lumieres::{Allumer, Eclaire, nuit};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::tiles::terrain::{self, CASE, Terrain};
use crate::tiles::{TileActive, TilesActives};

/// Période de la mise à jour des installations (ticks) : 10 s.
const PERIODE: u64 = secondes(10);
/// Ce que dure une période, en heures.
const HEURES: f32 = PERIODE as f32 / secondes(3600) as f32;
/// Réservoir d'un groupe, en périodes de marche : une minute.
const RESERVOIR: f32 = 6.0;

/// Un groupe électrogène bâti.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Groupe {
    pos: Pos,
    /// Jusqu'où il porte (m).
    rayon: f32,
    /// Carburant de son réservoir.
    reserve: f32,
    /// On compte sur lui.
    sollicite: bool,
    /// On s'y est branché depuis la dernière période.
    branche: bool,
}

impl Groupe {
    fn a_sec(&self) -> bool {
        self.reserve <= VIDE
    }

    /// Ce que le joueur en voit (`C_INSTALLATION`).
    fn service(&self) -> u8 {
        match (self.a_sec(), self.sollicite) {
            (true, _) => C_A_SEC,
            (_, true) => C_EN_SERVICE,
            _ => 0,
        }
    }
}

/// Un point de traitement de l'eau bâti.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct PointDEau {
    /// Sa pompe atteint de l'eau douce ; `None` : le terrain autour de lui n'est pas encore lu.
    douce: Option<bool>,
    /// Il avait du courant à la dernière période.
    alimente: bool,
    /// Place dans ses cuves.
    place: f32,
}

impl PointDEau {
    /// Il attend d'un dépôt l'eau à traiter.
    fn attend(&self) -> bool {
        self.alimente && self.douce == Some(false)
    }
}

crate::etat::format::sauver_struct!(Groupe { pos, rayon, reserve, sollicite, branche });
crate::etat::format::sauver_struct!(PointDEau { douce, alimente, place });

/// Où en sont les installations bâties, par numéro de construction.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Soutien {
    groupes: BTreeMap<u32, Groupe>,
    eaux: BTreeMap<u32, PointDEau>,
    /// Ce que chacune fait (`C_INSTALLATION`), si elle fait quelque chose.
    services: BTreeMap<u32, u8>,
}

crate::etat::format::sauver_struct!(Soutien { groupes, eaux, services });

impl Soutien {
    /// Groupes à sec sur lesquels on compte : leur numéro, et où.
    pub fn a_sec(&self) -> impl Iterator<Item = (u32, Pos)> + '_ {
        self.groupes.iter().filter(|(_, g)| g.sollicite && g.a_sec()).map(|(&n, g)| (n, g.pos))
    }
}

/// Plugin du soutien.
pub struct SoutienPlugin;

impl Plugin for SoutienPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Soutien>("soutien");
        app.init_resource::<Soutien>()
            .add_systems(
                FixedUpdate,
                demander
                    .in_set(Phase::Logistique)
                    .after(DepotsPrets)
                    .after(DemandesDesLieux)
                    .before(crate::sante::Demandes)
                    .before(Service),
            )
            .add_systems(
                FixedUpdate,
                recevoir
                    .in_set(Phase::Logistique)
                    .after(Service)
                    .after(PlateformesPosees)
                    .after(MiseEnMarche)
                    .after(crate::sante::MiseAJour)
                    .before(MisesAuSol),
            );
    }
}

/// Une installation électrique bâtie.
struct Installation {
    numero: u32,
    pos: Pos,
    /// Distance où elle puise aux dépôts (m).
    portee: f32,
    genre: Electrique,
}

/// Les installations bâties, par numéro croissant.
fn installations(catalogue: &Catalogue, constructions: &Query<&Construction>) -> Vec<Installation> {
    let electrique = |c: &Construction| {
        let t = catalogue.construction(c.genre)?;
        Some(Installation { numero: c.numero, pos: c.pos, portee: t.portee_materiaux, genre: t.electrique? })
    };
    let mut v: Vec<_> = constructions.iter().filter(|c| c.batie()).filter_map(electrique).collect();
    v.sort_unstable_by_key(|i| i.numero);
    v
}

/// Les groupes remplissent leur réservoir ; les points d'eau loin de toute eau douce demandent de quoi traiter.
fn demander(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (constructions, depots): (Query<&Construction>, Query<&Depot>),
    mut soutien: ResMut<Soutien>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    for i in installations(&catalogue, &constructions) {
        let (ressource, quantite) = match i.genre {
            Electrique::Groupe(g) => {
                let reserve = soutien.groupes.get(&i.numero).map_or(0.0, |x| x.reserve);
                (g.ressource, g.par_heure * HEURES * RESERVOIR - reserve)
            }
            Electrique::Eau(e) => {
                let cuves = depots.iter().find(|d| d.construction == Some(i.numero));
                let point = soutien.eaux.entry(i.numero).or_default();
                // Bâti à l'instant, son dépôt n'est pas encore ouvert.
                point.place = cuves.map_or(0.0, |d| (e.cuves - d.quantite(e.potable)).max(0.0));
                (e.brute, if point.attend() { point.place.min(e.par_heure * HEURES) } else { 0.0 })
            }
            Electrique::Eclairage(_) => continue,
        };
        if quantite > VIDE {
            demandes.write(Demande {
                demandeur: Demandeur::Installation(i.numero),
                pos: i.pos,
                ressource,
                secours: None,
                quantite,
                portee: i.portee,
            });
        }
    }
}

/// Groupe bâti qui alimente `p` : à portée, ceux qui ont du carburant d'abord, puis le plus proche.
fn groupe_de(groupes: &mut BTreeMap<u32, Groupe>, p: Pos) -> Option<&mut Groupe> {
    let a_portee = groupes.iter_mut().filter_map(|(n, g)| {
        let d = g.pos.distance(p);
        (d <= g.rayon).then(|| (g.a_sec(), d, *n, g))
    });
    a_portee.min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2))).map(|x| x.3)
}

/// De l'eau douce à moins de `portee` m de `p` ; `None` : pas encore vue, une partie du terrain n'est pas lue.
fn a_portee_d_eau<'a>(p: Pos, portee: f32, terrain: impl Fn(Pos) -> Option<&'a Terrain>) -> Option<bool> {
    let n = (portee / CASE).ceil() as i32;
    let mut lu = true;
    for (i, j) in (-n..=n).flat_map(|j| (-n..=n).map(move |i| (i, j))) {
        let d = [i as f32 * CASE, j as f32 * CASE];
        if d[0].hypot(d[1]) > portee {
            continue;
        }
        let q = p.offset(d).normalized();
        let Some(t) = terrain(q) else {
            lu = false;
            continue;
        };
        if terrain::case(q.local).and_then(|k| t.occupation.get(k)).is_some_and(|&o| eau_douce(o)) {
            return Some(true);
        }
    }
    lu.then_some(false)
}

/// Ce que fait un point d'eau pendant une période : l'eau qu'il rend potable, et ce que le joueur en voit. `recu` : l'eau
/// à traiter qu'un dépôt lui a livrée.
fn traiter(e: TraitementEau, avant: PointDEau, point: PointDEau, recu: f32) -> (f32, u8) {
    // Ce qui est livré est traité, même si le courant vient de manquer.
    let pompee = if point.alimente && point.douce == Some(true) { e.par_heure * HEURES } else { 0.0 };
    let faite = (recu + pompee).min(point.place);
    let service = if faite > VIDE {
        C_EN_SERVICE
    } else if point.place > VIDE && avant.attend() {
        C_A_SEC
    } else {
        0
    };
    (faite, service)
}

/// Ce que les dépôts ont donné au même tick : les groupes tournent, les projecteurs éclairent, l'eau coule.
#[allow(clippy::too_many_arguments)]
fn recevoir(
    (tick, catalogue, horloge, meteo): (Res<Tick>, Res<Catalogue>, Res<Horloge>, Res<Meteo>),
    courant: Courant,
    (actives, tiles): (Res<TilesActives>, Query<&TileActive>),
    constructions: Query<&Construction>,
    (mut livraisons, mut branches): (MessageReader<Livraison>, MessageReader<Brancher>),
    // D'où vient le courant de chacune : elles ne bougent pas, ni les régions.
    mut sources: Local<BTreeMap<u32, Source>>,
    mut soutien: ResMut<Soutien>,
    (mut stocks, mut faits, mut lumieres, mut en_marche): (
        MessageWriter<StocksDeConstruction>,
        MessageWriter<EnService>,
        MessageWriter<Allumer>,
        MessageWriter<GroupesEnMarche>,
    ),
) {
    let mut recus: BTreeMap<u32, f32> = BTreeMap::new();
    for l in livraisons.read() {
        if let Demandeur::Installation(n) = l.demandeur {
            *recus.entry(n).or_insert(0.0) += l.quantite;
        }
    }
    if soutien.groupes.is_empty() {
        branches.clear();
    }
    for b in branches.read() {
        if let Some(g) = groupe_de(&mut soutien.groupes, b.0) {
            g.branche = true;
        }
    }
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let recu = |n: u32| recus.get(&n).copied().unwrap_or(0.0);
    let toutes = installations(&catalogue, &constructions);
    let ciel = Ciel::new(tick.0, &horloge, &meteo);
    let terrain = |p: Pos| actives.0.get(&p.tile).and_then(|&e| tiles.get(e).ok()).map(|t| &*t.terrain);
    let mut suite = Soutien::default();
    for i in &toutes {
        let Electrique::Groupe(g) = i.genre else { continue };
        let avant = soutien.groupes.get(&i.numero);
        let reserve = avant.map_or(0.0, |g| g.reserve) + recu(i.numero);
        let sollicite = avant.is_some_and(|g| g.branche);
        suite.groupes.insert(i.numero, Groupe { pos: i.pos, rayon: g.rayon, reserve, sollicite, branche: false });
    }
    let mut eclaires = Vec::new();
    for i in toutes.iter().filter(|i| i.genre.consomme()) {
        let source = *sources.entry(i.numero).or_insert_with(|| courant.source(i.pos));
        let region = courant.donne(source);
        let groupe = if region { None } else { groupe_de(&mut suite.groupes, i.pos) };
        let alimente = region || groupe.as_ref().is_some_and(|g| !g.a_sec());
        // Ce qu'elle fait, et si elle a besoin de courant pour le faire.
        let (service, sert) = match i.genre {
            Electrique::Eclairage(e) => {
                let sombre = nuit(ciel.conditions(i.pos.tile));
                if sombre && alimente {
                    eclaires.push(Eclaire { pos: i.pos, rayon: e.rayon, attirance: e.attirance });
                }
                (if sombre { C_EN_SERVICE } else { 0 }, sombre)
            }
            Electrique::Eau(e) => {
                let avant = soutien.eaux.get(&i.numero).copied().unwrap_or_default();
                let douce = avant.douce.or_else(|| a_portee_d_eau(i.pos, e.portee, terrain));
                let point = PointDEau { douce, alimente, ..avant };
                let (faite, service) = traiter(e, avant, point, recu(i.numero));
                if faite > VIDE {
                    stocks.write(StocksDeConstruction { construction: i.numero, stocks: vec![(e.potable, faite)] });
                }
                suite.eaux.insert(i.numero, point);
                // Sans courant, il en a besoin dès qu'il a de la place.
                (service, service == C_EN_SERVICE || (!alimente && point.place > VIDE))
            }
            Electrique::Groupe(_) => continue,
        };
        if let Some(g) = groupe {
            g.sollicite |= sert;
        }
        suite.services.insert(i.numero, if alimente { service } else { C_SANS_COURANT });
    }
    for i in &toutes {
        if let (Electrique::Groupe(g), Some(x)) = (i.genre, suite.groupes.get_mut(&i.numero)) {
            suite.services.insert(i.numero, x.service());
            if x.sollicite {
                x.reserve = (x.reserve - g.par_heure * HEURES).max(0.0);
            }
        }
    }
    suite.services.retain(|_, s| *s != 0);
    let tournent = suite.groupes.values().filter(|g| g.service() == C_EN_SERVICE).map(|g| (g.pos, g.rayon));
    en_marche.write(GroupesEnMarche(tournent.collect()));
    let eteintes = soutien.services.keys().filter(|n| !suite.services.contains_key(*n)).map(|&n| (n, 0));
    let neuves = suite.services.iter().filter(|&(n, s)| soutien.services.get(n) != Some(s)).map(|(&n, &s)| (n, s));
    faits.write_batch(eteintes.chain(neuves).map(|(numero, etat)| EnService { numero, etat }));
    lumieres.write(Allumer(eclaires));
    sources.retain(|n, _| toutes.iter().any(|i| i.numero == *n));
    *soutien = suite;
}

#[cfg(test)]
mod tests {
    use beta1_common::catalogue::IdRessource;
    use beta1_common::geo::TileId;

    use super::*;

    const E: TraitementEau =
        TraitementEau { brute: IdRessource(0), potable: IdRessource(1), par_heure: 3600.0, portee: 50.0, cuves: 100.0 };

    #[test]
    fn un_point_d_eau_pompe_traite_ou_attend() {
        let p = |douce, alimente, place| PointDEau { douce, alimente, place };
        // Au bord d'une rivière : dix litres en dix secondes, tant qu'il a du courant et de la place.
        let rive = p(Some(true), true, 100.0);
        assert_eq!(traiter(E, rive, rive, 0.0), (10.0, C_EN_SERVICE));
        assert_eq!(traiter(E, rive, PointDEau { place: 4.0, ..rive }, 0.0), (4.0, C_EN_SERVICE));
        assert_eq!(traiter(E, rive, PointDEau { place: 0.0, ..rive }, 0.0), (0.0, 0));
        assert_eq!(traiter(E, rive, PointDEau { alimente: false, ..rive }, 0.0), (0.0, 0));
        // Loin de l'eau : ce qu'on lui livre, et rien quand rien ne vient ; pas à sec avant d'avoir demandé.
        let loin = p(Some(false), true, 100.0);
        assert_eq!(traiter(E, loin, loin, 7.0), (7.0, C_EN_SERVICE));
        assert_eq!(traiter(E, loin, loin, 0.0), (0.0, C_A_SEC));
        assert_eq!(traiter(E, p(None, false, 100.0), loin, 0.0), (0.0, 0));
    }

    #[test]
    fn le_groupe_le_plus_proche_qui_a_du_carburant() {
        let pos = |x| Pos { tile: TileId { ix: 146, iy: 6837 }, local: [x, 0.0] };
        // Trois groupes, à 10, 50 et 300 m, avec ces réserves : où est celui qu'on prend.
        let ou = |reserves: [f32; 3], x| {
            let g = |(p, reserve): (f32, f32)| Groupe {
                pos: pos(p),
                rayon: 100.0,
                reserve,
                sollicite: false,
                branche: false,
            };
            let mut groupes: BTreeMap<u32, Groupe> =
                (1..).zip([10.0, 50.0, 300.0].into_iter().zip(reserves).map(g)).collect();
            groupe_de(&mut groupes, pos(x)).map(|g| g.pos.local[0])
        };
        assert_eq!(ou([1.0, 1.0, 1.0], 0.0), Some(10.0));
        assert_eq!(ou([0.0, 1.0, 1.0], 0.0), Some(50.0));
        // Tous à sec : le plus proche, qui le dira.
        assert_eq!(ou([0.0, 0.0, 1.0], 0.0), Some(10.0));
        assert_eq!(ou([1.0, 1.0, 1.0], -200.0), None);
    }
}
