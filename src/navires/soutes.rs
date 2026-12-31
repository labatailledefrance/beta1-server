//! Soutes d'un navire (G-01, D-03) : ce qu'il garde pour lui, carburant de ses moteurs, obus de son canon et
//! munitions de ses armes de bord ([`bord`]) ; ses cales sont au fret.
//!
//! Il brûle son carburant en avançant ; à sec, il s'arrête et garde son ordre. En haute mer, où rien ne se simule,
//! toute la traversée est comptée d'un coup : ce qui reste est ce qu'il aura en arrivant ; un déroutement rend ou
//! reprend la différence. Un navire qui n'a pas de quoi traverser n'y va pas : il attend un plein.
//!
//! Toutes les [`PERIODE`] ticks, comme le fret, il refait ses pleins sans ordre ([`ravitailler`]) : dans un port tenu, à l'arrêt,
//! aux dépôts du port et au débit de ses dockers ; à la mer, dans les cales d'un **ravitailleur** proche, en marche ou
//! non. Avec eux, la soute d'aviation de son pont d'envol revient à ce que le scénario y avait mis. Un engin de
//! débarquement prend son carburant au navire qui le porte, ou à côté duquel il est.

use std::collections::BTreeMap;

use bevy::ecs::query::QueryItem;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{IdRessource, NavireInitial, Propulsion, TypeNavire};
use beta1_common::geo::Pos;
use beta1_common::protocol::GenreAlerte;

use super::avaries::Coque;
use super::fret;
use super::traversee::Traversee;
use super::{Cale, Embarquee, Nage, Navire, bord, canon};
use crate::app::{Phase, ScenarioEnCours, Tick, a_son_tour};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::fret::{PERIODE, par_periode, reduire};
use crate::horaire;
use crate::logistique::stock::masse;
use crate::logistique::{
    Demande, Demandeur, Depot, Depots, DepotsPrets, Livraison, MisesAuSol, Service, StocksDeSoute, VIDE, ajouter,
    disponibles,
};
use crate::navigation::escales::Escales;
use crate::quais::Debarquements;
use crate::unites::combat::{self, Feu, Rearmement};

/// Un engin de débarquement fait son plein à un navire à moins de cette distance (m) : bord à bord.
const BORD_A_BORD: f32 = 300.0;

/// Ce qu'un navire garde pour lui.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct Soutes {
    /// Carburant (L), celui de la traversée en cours déjà ôté. En double : un tick n'en brûle que quelques
    /// millilitres, sur des centaines de tonnes.
    pub carburant: f64,
    /// Obus de son canon.
    pub obus: u16,
    /// Il n'a pas de quoi faire la traversée qu'on lui demande, ou n'est pas en état de la faire : il attend un plein, ou
    /// d'être réparé.
    pub attend: bool,
}

crate::etat::format::sauver_struct!(Soutes { carburant, obus, attend });

/// Ajoute les soutes au plugin des navires.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_composant::<Navire, Soutes>("navires.soutes");
    app.add_systems(
        FixedUpdate,
        ravitailler
            .in_set(Phase::Logistique)
            .after(Debarquements)
            .after(DepotsPrets)
            .after(fret::charger)
            .before(Service),
    )
    .add_systems(
        FixedUpdate,
        recevoir
            .in_set(Phase::Logistique)
            .after(Service)
            .after(fret::recevoir)
            .before(MisesAuSol)
            .before(combat::recevoir_munitions),
    );
}

impl Soutes {
    /// Pleines, au départ de la partie.
    pub(super) fn pleines(t: &TypeNavire) -> Soutes {
        Soutes {
            carburant: t.propulsion.map_or(0.0, |p| f64::from(p.reservoir)),
            obus: t.canon.map_or(0, |c| c.dotation),
            attend: false,
        }
    }

    /// Plus de carburant, pour un navire qui en brûle.
    pub(super) fn a_sec(&self, moteurs: Option<&Propulsion>) -> bool {
        moteurs.is_some() && self.carburant <= 0.0
    }

    /// Brûle de quoi faire `metres`, ou le rend s'ils sont négatifs.
    pub(super) fn bruler(&mut self, moteurs: Option<&Propulsion>, metres: f64) {
        if let Some(p) = moteurs {
            let reste = self.carburant - metres * f64::from(p.consommation);
            self.carburant = reste.clamp(0.0, f64::from(p.reservoir));
        }
    }

    /// A-t-il de quoi faire `metres` ?
    pub(super) fn suffisent(&self, moteurs: Option<&Propulsion>, metres: f64) -> bool {
        moteurs.is_none_or(|p| metres * f64::from(p.consommation) <= self.carburant)
    }

    /// Part du réservoir (1/255), telle que le client la voit ; `None` : il n'en brûle pas.
    pub fn jauge(&self, moteurs: Option<&Propulsion>) -> Option<u8> {
        moteurs.map(|p| (self.carburant / f64::from(p.reservoir) * 255.0).round().clamp(0.0, 255.0) as u8)
    }

    /// Le carburant est-il sous le seuil de l'alerte ?
    pub fn basses(&self, moteurs: Option<&Propulsion>) -> bool {
        moteurs.is_some_and(|p| self.carburant < f64::from(p.seuil_bas * p.reservoir))
    }
}

/// Un navire, ses soutes et ses armes de bord.
type Garni =
    (&'static Navire, Option<&'static Nage>, &'static Traversee, &'static Soutes, Option<&'static Feu>, &'static Coque);

/// Les navires à court de carburant, d'obus, ou de munitions pour une de leurs armes de bord, et ceux qui sont avariés.
#[derive(SystemParam)]
pub struct ACourt<'w, 's> {
    catalogue: Res<'w, Catalogue>,
    navires: Query<'w, 's, Garni, Without<Embarquee>>,
}

impl ACourt<'_, '_> {
    /// Ce qui manque à chacun : son numéro, l'alerte à en donner, où il est ; en haute mer, où il en reviendra.
    pub fn alertes(&self) -> impl Iterator<Item = (u32, GenreAlerte, Pos)> + '_ {
        self.navires.iter().flat_map(|(n, nage, traversee, s, feu, coque)| {
            let t = self.catalogue.navire(n.genre);
            let moteurs = t.and_then(|t| t.propulsion.as_ref());
            let entree = || self.catalogue.oceans()?.position(*traversee.route.last()?);
            let ou = nage.map(|x| x.pos).or_else(entree);
            let vides = feu.is_some_and(|f| f.armes.iter().any(|a| a.restant() == 0));
            let vrais = [
                (nage.is_some() && s.basses(moteurs), GenreAlerte::CarburantBas),
                (s.attend && !coque.avariee(), GenreAlerte::TraverseeSansCarburant),
                (coque.avariee(), GenreAlerte::NavireAvarie),
                (vides || s.obus == 0 && t.is_some_and(|t| t.canon.is_some()), GenreAlerte::MunitionsBasses),
            ];
            let faits = vrais.into_iter().filter(|x| x.0);
            faits.filter_map(move |(_, genre)| Some((n.numero, genre, ou?)))
        })
    }
}

/// Un navire, ses soutes, ses cales et ses armes de bord.
type Ravitaille = (
    &'static Navire,
    Option<&'static Nage>,
    Option<&'static Embarquee>,
    &'static mut Soutes,
    &'static mut Cale,
    Option<&'static Feu>,
);

/// Où va ce qu'un navire ne range pas lui-même : à ses armes de bord, ou à sa soute d'aviation.
#[derive(SystemParam)]
pub struct Ranges<'w> {
    armes: MessageWriter<'w, Rearmement>,
    aviation: MessageWriter<'w, StocksDeSoute>,
}

/// Ce qui manque à un navire, et où il est.
struct Manque {
    /// Rang dans la liste des navires.
    rang: usize,
    /// C'est un engin de débarquement.
    embarcation: bool,
    pos: Pos,
    /// (ressource, quantité).
    lots: Vec<(IdRessource, f32)>,
}

/// Un navire à ravitailler ou qui ravitaille, dans la liste triée par numéro.
type Ligne<'w, 's> = QueryItem<'w, 's, Ravitaille>;

/// Ce que des navires reçoivent aussitôt : leur rang dans la liste, (ressource, quantité).
type Recus = Vec<(usize, Vec<(IdRessource, f32)>)>;

/// Refait les pleins : ce que les cales d'un ravitailleur ou le réservoir d'un navire voisin donnent est rangé
/// aussitôt, ce que les dépôts d'un port doivent servir est demandé à la logistique.
pub fn ravitailler(
    (tick, catalogue, scenario, escales): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>, Escales),
    mut navires: Query<Ravitaille>,
    depots: Depots,
    mut demandes: MessageWriter<Demande>,
    mut ranges: Ranges,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::SOUTES) {
        return;
    }
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let prevus = scenario.0.as_ref().map(|s| s.navires.as_slice()).unwrap_or_default();
    let (engins, mut manques): (Vec<Manque>, Vec<Manque>) =
        manques(&catalogue, prevus, &liste, &depots).into_iter().partition(|m| m.embarcation);
    let mut recus = bord_a_bord(&catalogue, &engins, &mut liste);
    for m in &mut manques {
        let (n, nage, ..) = &liste[m.rang];
        let numero = n.numero;
        let arrete = nage.as_ref().is_some_and(|x| x.vitesse == 0.0);
        let port = arrete.then(|| escales.port_tenu(m.pos)).flatten();
        let Some(((k, pos), t)) = port.zip(catalogue.navire(n.genre)) else { continue };
        let portee = escales.tenue.lieux.genre(&catalogue, k).map_or(0.0, |t| t.rayon);
        let la = disponibles(depots.ouverts(), pos, portee);
        let la = |r: IdRessource| la.get(&r).copied().unwrap_or(0.0);
        let pris = une_part(&catalogue, &mut m.lots, la, par_periode(escales.debit(k, t)));
        let demandeur = Demandeur::Soutes(numero);
        let demande = |(ressource, quantite)| Demande { demandeur, pos, ressource, secours: None, quantite, portee };
        demandes.write_batch(pris.into_iter().map(demande));
    }
    recus.extend(a_la_mer(&catalogue, &mut manques, &mut liste));
    for (rang, lots) in recus {
        let (n, _, _, soutes, _, feu) = &mut liste[rang];
        ranger(&catalogue, n, (soutes, *feu), lots, &mut ranges);
    }
}

/// Ce qui manque à chaque navire à flot, ou à bord d'un navire à flot ; `prevus` : les navires du scénario, pour leur
/// soute d'aviation. Pas en haute mer : il n'y a personne pour l'y servir.
fn manques(catalogue: &Catalogue, prevus: &[NavireInitial], liste: &[Ligne], depots: &Depots) -> Vec<Manque> {
    let ou: BTreeMap<u32, Pos> = liste.iter().filter_map(|(n, x, ..)| Some((n.numero, x.as_ref()?.pos))).collect();
    let aviations: BTreeMap<u32, &Depot> = depots.ouverts().filter_map(|d| Some((d.navire?, d))).collect();
    let manque = |(rang, (n, _, embarquee, soutes, _, feu)): (usize, &Ligne)| {
        let t = catalogue.navire(n.genre)?;
        let pos = *ou.get(&embarquee.map_or(n.numero, |e| e.0))?;
        let mut lots = pour_lui(catalogue, n, t, soutes);
        lots.sort_unstable_by_key(|x| x.0);
        let mut aussi = bord::manque(catalogue, t, *feu);
        if let (Some(d), Some(s)) = (aviations.get(&n.numero), prevus.get(usize::from(n.rang))) {
            aussi.extend(s.aviation.iter().map(|&(r, q)| (r, q - d.quantite(r))));
        }
        for (r, q) in aussi.into_iter().filter(|(_, q)| *q > 0.0) {
            ajouter(&mut lots, r, q);
        }
        lots.retain(|(_, q)| *q > VIDE);
        (!lots.is_empty()).then_some(Manque { rang, embarcation: t.embarcation, pos, lots })
    };
    liste.iter().enumerate().filter_map(manque).collect()
}

/// Un engin de débarquement fait son plein au réservoir d'un navire à côté de lui, qui brûle le même carburant et
/// n'en manque pas.
fn bord_a_bord(catalogue: &Catalogue, engins: &[Manque], liste: &mut [Ligne]) -> Recus {
    let mut recus = Recus::new();
    for m in engins {
        for &(r, q) in &m.lots {
            let donneur = liste.iter().position(|(n, x, _, s, ..)| {
                let t = catalogue.navire(n.genre).filter(|t| !t.embarcation);
                let moteurs = t.and_then(|t| t.propulsion.as_ref());
                moteurs.is_some_and(|p| p.carburant == r)
                    && !s.basses(moteurs)
                    && x.as_ref().is_some_and(|x| x.pos.distance(m.pos) <= BORD_A_BORD)
            });
            if let Some(k) = donneur {
                liste[k].3.carburant -= f64::from(q);
                recus.push((m.rang, vec![(r, q)]));
            }
        }
    }
    recus
}

/// Chaque ravitailleur sert, de ses cales et à son débit, les navires à sa portée, par numéro croissant.
fn a_la_mer(catalogue: &Catalogue, manques: &mut [Manque], liste: &mut [Ligne]) -> Recus {
    let mut recus = Recus::new();
    for (n, nage, _, _, cale, _) in liste {
        let postes = catalogue.navire(n.genre).and_then(|t| t.ravitailleur);
        let Some((p, x)) = postes.zip(nage.as_ref()) else { continue };
        let mut reste = par_periode(p.debit);
        for m in manques.iter_mut().filter(|m| x.pos.distance(m.pos) <= p.portee) {
            let a_bord = |r: IdRessource| cale.stock.parts(r).disponible();
            let pris = une_part(catalogue, &mut m.lots, a_bord, reste);
            reste -= masse(catalogue, &pris);
            for &(r, q) in &pris {
                cale.stock.puiser(r, q);
            }
            recus.push((m.rang, pris));
        }
    }
    recus
}

/// Ce qui manque à un navire pour lui-même : carburant, obus.
fn pour_lui(catalogue: &Catalogue, n: &Navire, t: &TypeNavire, s: &Soutes) -> Vec<(IdRessource, f32)> {
    let carburant = t.propulsion.map(|p| (p.carburant, (f64::from(p.reservoir) - s.carburant) as f32));
    let obus = munition(catalogue, n).zip(t.canon).map(|(r, c)| (r, f32::from(c.dotation.saturating_sub(s.obus))));
    carburant.into_iter().chain(obus).collect()
}

/// L'obus que tire le canon d'un navire.
fn munition(catalogue: &Catalogue, n: &Navire) -> Option<IdRessource> {
    canon::arme(catalogue, n.genre).and_then(|(_, a)| Some(a.munitions.first()?.ressource))
}

/// Ce qui peut être servi de `lots`, qui en sont diminués : ce que `la` a, [`reduire`] à `au_plus` kg.
fn une_part(
    catalogue: &Catalogue,
    lots: &mut [(IdRessource, f32)],
    la: impl Fn(IdRessource) -> f32,
    au_plus: f32,
) -> Vec<(IdRessource, f32)> {
    let mut pris: Vec<(IdRessource, f32)> = lots.iter().map(|&(r, q)| (r, q.min(la(r)))).collect();
    reduire(catalogue, &mut pris, au_plus);
    for (r, q) in lots {
        *q -= pris.iter().find(|p| p.0 == *r).map_or(0.0, |p| p.1);
    }
    pris
}

/// Range ce qui est livré à un navire : dans son réservoir, avec ses obus, à ses armes de bord, en coups entiers, puis
/// dans sa soute d'aviation.
fn ranger(
    catalogue: &Catalogue,
    n: &Navire,
    (soutes, feu): (&mut Soutes, Option<&Feu>),
    lots: Vec<(IdRessource, f32)>,
    ranges: &mut Ranges,
) {
    let Some(t) = catalogue.navire(n.genre) else { return };
    let (moteurs, obus) = (t.propulsion, munition(catalogue, n));
    let armes = bord::manque(catalogue, t, feu);
    let mut reste = Vec::new();
    for (r, q) in lots {
        if let Some(p) = moteurs.filter(|p| p.carburant == r) {
            soutes.carburant = (soutes.carburant + f64::from(q)).min(f64::from(p.reservoir));
        } else if obus == Some(r) {
            soutes.obus += q as u16;
        } else {
            let coups = armes.iter().find(|x| x.0 == r).map_or(0.0, |x| x.1.min(q).floor());
            if coups > 0.0 {
                ranges.armes.write(Rearmement { numero: n.numero, ressource: r, coups });
            }
            if q - coups > VIDE {
                reste.push((r, q - coups));
            }
        }
    }
    if !reste.is_empty() {
        ranges.aviation.write(StocksDeSoute { navire: n.numero, stocks: reste });
    }
}

/// Range ce que les dépôts d'un port ont servi.
fn recevoir(
    catalogue: Res<Catalogue>,
    mut livraisons: MessageReader<Livraison>,
    mut navires: Query<(&Navire, &mut Soutes, Option<&Feu>)>,
    mut ranges: Ranges,
) {
    let mut recus: BTreeMap<u32, Vec<(IdRessource, f32)>> = BTreeMap::new();
    for l in livraisons.read() {
        if let Demandeur::Soutes(n) = l.demandeur {
            recus.entry(n).or_default().push((l.ressource, l.quantite));
        }
    }
    if recus.is_empty() {
        return;
    }
    let mut liste: Vec<_> = navires.iter_mut().filter(|(n, ..)| recus.contains_key(&n.numero)).collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    for (n, soutes, feu) in &mut liste {
        ranger(&catalogue, n, (soutes, *feu), recus.remove(&n.numero).unwrap_or_default(), &mut ranges);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIESEL: Propulsion =
        Propulsion { carburant: IdRessource(0), reservoir: 1e6, consommation: 0.05, seuil_bas: 0.25 };

    #[test]
    fn le_carburant_se_compte_au_metre() {
        let mut s = Soutes { carburant: 1e6, obus: 0, attend: false };
        // Un jour de mer à 10 m/s, tick par tick : rien ne se perd dans les arrondis.
        for _ in 0..crate::app::secondes(86_400) {
            s.bruler(Some(&DIESEL), 0.5);
        }
        assert!((s.carburant - (1e6 - 43_200.0)).abs() < 0.01, "{}", s.carburant);
        assert!(s.suffisent(Some(&DIESEL), 19_000_000.0) && !s.suffisent(Some(&DIESEL), 19_200_000.0));
        // Une traversée abrégée rend son carburant, jamais plus que le réservoir n'en tient.
        s.bruler(Some(&DIESEL), -2_000_000.0);
        assert_eq!((s.carburant, s.jauge(Some(&DIESEL)), s.basses(Some(&DIESEL))), (1e6, Some(255), false));
        s.bruler(Some(&DIESEL), 1e9);
        assert!(s.a_sec(Some(&DIESEL)) && s.basses(Some(&DIESEL)));
        // Sans moteurs à carburant, rien ne se compte.
        assert!(!s.a_sec(None) && s.suffisent(None, 1e9) && s.jauge(None).is_none());
    }

    #[test]
    fn une_part_de_tout() {
        let mods = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/mods"));
        let c = crate::catalogue::charger(mods, &["base".to_owned()]).unwrap();
        let r = |nom| c.id_ressource(nom).unwrap();
        let mut lots = vec![(r("acier"), 3000.0), (r("cuivre"), 1000.0), (r("plomb"), 10.0)];
        let la = |x| if x == r("plomb") { 0.0 } else { 1e9 };
        let pris = une_part(&c, &mut lots, la, 2000.0);
        assert_eq!(pris, [(r("acier"), 1500.0), (r("cuivre"), 500.0)]);
        assert_eq!(lots, [(r("acier"), 1500.0), (r("cuivre"), 500.0), (r("plomb"), 10.0)]);
        assert!(une_part(&c, &mut lots, la, 0.0).is_empty(), "plus de temps, plus rien");
    }
}
