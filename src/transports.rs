//! Transports du monde entier, pour l'affichage Logistique (D-03) : ceux qui attendent un ordre, et les flux des
//! autres, d'où et vers où ([`TransportsVus`]).
//!
//! Comme [`crate::actions`], rien de tout cela n'entre dans la simulation : le plugin **lit** les ordres, une fois
//! toutes les [`PERIODE`] ticks, et les compte. Un même relevé sert à tous les joueurs qui le regardent
//! ([`crate::reseau::SuiviTransports`]) : comme une page mise en cache, il coûte pareil pour un ou pour mille.
//!
//! Un transport **attend un ordre** quand il est en état de marche, qu'il n'est pas lui-même transporté, et qu'il n'a
//! rien à faire. Celui dont l'ordre attend quelque chose (un dépôt vide, une piste, du carburant à destination) n'en
//! attend pas un autre.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::IMMOBILISE;
use beta1_common::codec::{Codec, Writer};
use beta1_common::geo::Pos;
use beta1_common::protocol::{
    Bout, Destination, EtatFret, FluxVu, Garde, Libre, MAX_FLUX, MAX_LIBRES, MAX_PARCS, Moyen, ParcVu, Porte,
    TransportsVus,
};

use crate::aeronefs::entretien::Potentiel;
use crate::aeronefs::heliportage::Heliportage;
use crate::aeronefs::navette::NavetteLargage;
use crate::aeronefs::{Aeronef, Cellule, Emport, MissionFret, OrdreVol, Vol};
use crate::app::{Phase, Tick, a_son_tour};
use crate::catalogue::{Catalogue, TypeAeronef};
use crate::colonisation::convois::ColonsABord;
use crate::fret::Voyage;
use crate::horaire;
use crate::logistique::{Cargaison, Depot, Depots};
use crate::navires::fret::LiaisonFret;
use crate::navires::{Embarquee, Nage, Navire, OrdreNavire};
use crate::rails::Reseau;
use crate::trains::{OrdreTrain, VueTrain};
use crate::unites::{ABord, Mobile, Ordre, SansConducteur, Unite};
use crate::vehicules::{Avaries, Carburant};

/// Période du relevé (ticks) : 2 s.
pub const PERIODE: u64 = crate::app::secondes(2);

/// Le dernier relevé, et sa version : le tick où il a changé.
#[derive(Resource, Debug, Clone, Default)]
pub struct Transports(pub Arc<(u64, TransportsVus)>);

/// Plugin des transports.
pub struct TransportsPlugin;

impl Plugin for TransportsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Transports>()
            .add_systems(FixedUpdate, relever.in_set(Phase::Sortie).in_set(Releves).run_if(a_leur_tour));
    }
}

/// C'est le tick du relevé.
fn a_leur_tour(tick: Res<Tick>) -> bool {
    a_son_tour(tick.0, PERIODE, horaire::TRANSPORTS)
}

/// Relevé des transports (phase Sortie) : qui l'envoie se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Releves;

/// Ce que fait un transport en état de marche.
#[derive(Debug, Clone, PartialEq)]
enum Occupation {
    /// Rien : il attend un ordre, là.
    Attend(Pos),
    /// Il porte quelque chose d'un endroit à un autre.
    Porte(Trajet),
    /// Autre chose.
    Autre,
}

/// Un trajet, dont le départ et l'arrivée sont encore des numéros de dépôt.
#[derive(Debug, Clone, PartialEq)]
struct Trajet {
    porte: Porte,
    de: Option<Bout>,
    vers: Option<Bout>,
    permanent: bool,
}

/// Le dépôt `n`, avant de savoir ce qu'il est ([`Comptes::nommer`]).
fn depot(n: u32) -> Bout {
    Bout::Stocks { garde: Garde::Depot(n), pos: None }
}

/// Le navire `n`, dont on vide les cales.
fn cales(n: u32) -> Bout {
    Bout::Stocks { garde: Garde::Cale(n), pos: None }
}

/// Où va ce qu'un véhicule ou un avion a chargé.
fn destination(d: Destination) -> Option<Bout> {
    match d {
        Destination::Depot(n) => Some(depot(n)),
        Destination::Point(p) => Some(Bout::Point(p)),
        Destination::Unite(n) => Some(Bout::Unite(n)),
        Destination::ABord => None,
    }
}

/// Le trajet de qui va décharger tout ce qu'il a.
fn vidage(vers: Destination) -> Trajet {
    Trajet { porte: Porte::Ressources(Vec::new()), de: None, vers: destination(vers), permanent: false }
}

/// Un véhicule, d'après son ordre.
fn d_un_vehicule(pos: Pos, ordre: &Ordre) -> Occupation {
    match *ordre {
        Ordre::Tenir => Occupation::Attend(pos),
        Ordre::Charger { depot: d, ressource, vers, navette, .. } => Occupation::Porte(Trajet {
            porte: Porte::Ressources(vec![ressource.0]),
            de: Some(depot(d)),
            vers: destination(vers),
            permanent: navette,
        }),
        Ordre::Decharger { vers, .. } => Occupation::Porte(vidage(vers)),
        Ordre::Approvisionner { zone, depot: d, .. } => Occupation::Porte(Trajet {
            porte: Porte::Besoins,
            de: d.map(depot),
            vers: Some(Bout::Chantiers(zone)),
            permanent: true,
        }),
        Ordre::Ravitailler { groupe, depot: d, .. } => Occupation::Porte(Trajet {
            porte: Porte::Besoins,
            de: Some(depot(d)),
            vers: Some(Bout::Formation(groupe)),
            permanent: true,
        }),
        _ => Occupation::Autre,
    }
}

/// Un aéronef, d'après son ordre et sa mission.
fn d_un_aeronef(
    pos: Pos,
    ordre: &OrdreVol,
    (mission, navette, heliportage): (&MissionFret, &NavetteLargage, &Heliportage),
) -> Occupation {
    if let Some(r) = &navette.0 {
        return Occupation::Porte(Trajet {
            porte: Porte::Ressources(r.ressources.iter().map(|r| r.0).collect()),
            de: Some(depot(r.depot)),
            vers: Some(Bout::Point(r.de)),
            permanent: true,
        });
    }
    if let Some(r) = heliportage.0 {
        let (navire, zone) = (Some(cales(r.navire)), Some(Bout::Point(r.zone)));
        let (de, vers) = if r.retour { (zone, navire) } else { (navire, zone) };
        return Occupation::Porte(Trajet { porte: Porte::Debarquement, de, vers, permanent: true });
    }
    match mission.0 {
        Some(m) => Occupation::Porte(m.prise.map_or_else(
            || vidage(m.vers),
            |p| Trajet {
                porte: Porte::Ressources(vec![p.ressource.0]),
                de: Some(depot(p.depot)),
                vers: destination(m.vers),
                permanent: false,
            },
        )),
        None if *ordre == OrdreVol::Tenir => Occupation::Attend(pos),
        None => Occupation::Autre,
    }
}

/// Une liaison de fret entre deux ports ou deux gares ; `None` : il n'en a pas, ou n'y arrivera jamais, faute d'un
/// mouillage assez profond.
fn liaison(voyage: Option<&Voyage>) -> Option<Occupation> {
    let l = &voyage.filter(|v| v.etat != EtatFret::PeuProfond)?.liaison;
    Some(Occupation::Porte(Trajet {
        porte: Porte::Ressources(l.ressources.clone()),
        de: l.de.map(Bout::Port),
        vers: l.vers.map(Bout::Port),
        permanent: l.navette,
    }))
}

/// Un navire, d'après son ordre ; `pos` : où il est, sauf en haute mer.
fn d_un_navire(pos: Option<Pos>, ordre: &OrdreNavire, fret: &LiaisonFret, colons: Option<&ColonsABord>) -> Occupation {
    if let Some(o) = liaison(fret.0.as_ref()) {
        return o;
    }
    if let Some(c) = colons.and_then(|c| c.convoi) {
        let vers = c.installer.map(Bout::Point);
        let de = c.chercher.map(Bout::Point);
        return Occupation::Porte(Trajet { porte: Porte::Colons, de, vers, permanent: c.navette });
    }
    match (ordre, pos) {
        (OrdreNavire::Navette(n), _) => {
            let (navire, greve) = (Some(cales(n.navire)), Some(Bout::Point(n.plage)));
            let (de, vers) = if n.retour { (greve, navire) } else { (navire, greve) };
            Occupation::Porte(Trajet { porte: Porte::Debarquement, de, vers, permanent: true })
        }
        (OrdreNavire::Tenir, Some(p)) => Occupation::Attend(p),
        _ => Occupation::Autre,
    }
}

/// Les comptes d'un relevé.
#[derive(Debug, Default)]
struct Comptes {
    parcs: BTreeMap<(Moyen, u16), (u32, Vec<Libre>)>,
    trajets: Vec<(Moyen, Trajet)>,
}

impl Comptes {
    /// Compte un transport de ce type.
    fn noter(&mut self, moyen: Moyen, (genre, numero): (u16, u32), o: Occupation) {
        let parc = self.parcs.entry((moyen, genre)).or_default();
        parc.0 += 1;
        match o {
            Occupation::Attend(pos) => parc.1.push(Libre { numero, pos }),
            Occupation::Porte(t) => self.trajets.push((moyen, t)),
            Occupation::Autre => {}
        }
    }

    /// Dit ce que sont les dépôts des trajets, et où. Les ouverts d'abord : les fermés sont des dizaines de milliers.
    fn nommer(&mut self, depots: &Depots) {
        let bouts = |t: &Trajet| [t.de, t.vers].into_iter().flatten();
        let cherche = |b| if let Bout::Stocks { garde: Garde::Depot(n), .. } = b { Some(n) } else { None };
        let mut cherches: BTreeSet<u32> = self.trajets.iter().flat_map(|(_, t)| bouts(t)).filter_map(cherche).collect();
        let mut trouves: BTreeMap<u32, Bout> = BTreeMap::new();
        for d in depots.ouverts().chain(depots.tous()) {
            if cherches.is_empty() {
                break;
            }
            if cherches.remove(&d.numero) {
                trouves.insert(d.numero, stocks(d));
            }
        }
        let nomme = |b: Bout| cherche(b).and_then(|n| trouves.get(&n).copied()).unwrap_or(b);
        for (_, t) in &mut self.trajets {
            (t.de, t.vers) = (t.de.map(nomme), t.vers.map(nomme));
        }
    }

    /// Le relevé : les parcs par type, les flux du plus gros au plus petit.
    fn vus(self) -> TransportsVus {
        let parcs = self.parcs.into_iter().take(MAX_PARCS).map(|((moyen, genre), (total, mut libres))| {
            let attente = libres.len() as u32;
            libres.sort_unstable_by_key(|l| l.numero);
            libres.truncate(MAX_LIBRES);
            ParcVu { moyen, genre, total, attente, libres }
        });
        // Deux trajets sont le même flux quand ils s'écrivent pareil.
        let mut flux: BTreeMap<Vec<u8>, FluxVu> = BTreeMap::new();
        for (moyen, Trajet { porte, de, vers, permanent }) in self.trajets {
            let f = FluxVu { moyen, porte, de, vers, permanent, transports: 1 };
            let mut w = Writer::default();
            f.ecrire(&mut w);
            flux.entry(w.buf).and_modify(|x| x.transports += 1).or_insert(f);
        }
        let mut flux: Vec<FluxVu> = flux.into_values().collect();
        flux.sort_by_key(|f| std::cmp::Reverse(f.transports));
        let autres = flux.len().saturating_sub(MAX_FLUX) as u32;
        flux.truncate(MAX_FLUX);
        TransportsVus { parcs: parcs.collect(), flux, autres }
    }
}

/// Ce qui garde les stocks de ce dépôt, et où : une soute bouge avec son navire.
fn stocks(d: &Depot) -> Bout {
    let garde = match (d.navire, d.mairie, d.traites.and_then(|t| t.capacite)) {
        (Some(navire), ..) => return cales(navire),
        (_, true, _) => Garde::Mairie(d.numero),
        (.., Some(_)) => Garde::Fosse(d.numero),
        _ => Garde::Depot(d.numero),
    };
    Bout::Stocks { garde, pos: Some(d.pos) }
}

/// Un véhicule qui porte du fret.
type Vehicule = (&'static Unite, &'static Mobile, &'static Ordre, Option<&'static Carburant>);
/// Un aéronef qui en porte.
type Porteur = (
    &'static Aeronef,
    &'static Vol,
    &'static OrdreVol,
    (&'static MissionFret, &'static NavetteLargage, &'static Heliportage),
    (&'static Potentiel, &'static Cellule, &'static Emport),
);
/// Un navire à flot, ou en haute mer.
type Cargo =
    (&'static Navire, Option<&'static Nage>, &'static OrdreNavire, &'static LiaisonFret, Option<&'static ColonsABord>);

/// Relève les transports ([`Transports`]).
fn relever(
    (tick, catalogue, reseau): (Res<Tick>, Res<Catalogue>, Res<Reseau>),
    vehicules: Query<Vehicule, (With<Cargaison>, Without<ABord>)>,
    (avaries, sans_conducteur): (Res<Avaries>, Res<SansConducteur>),
    aeronefs: Query<Porteur>,
    (navires, trains): (Query<Cargo, Without<Embarquee>>, Query<VueTrain>),
    depots: Depots,
    mut vue: ResMut<Transports>,
) {
    let mut comptes = Comptes::default();
    for (u, m, ordre, carburant) in &vehicules {
        let arrete = avaries.immobilise(u.numero) || sans_conducteur.0.contains(&u.numero);
        if !arrete && !carburant.is_some_and(Carburant::immobile) {
            comptes.noter(Moyen::Vehicule, (u.genre.0, u.numero), d_un_vehicule(m.pos, ordre));
        }
    }
    for (a, vol, ordre, missions, (potentiel, cellule, emport)) in &aeronefs {
        let porte = |t: &&TypeAeronef| (t.fret.is_some() || t.heliportage.is_some()) && emport.transporte(t);
        let Some(t) = catalogue.aeronef(a.genre).filter(porte) else { continue };
        let entretenu = t.entretien.as_ref().is_some_and(|e| potentiel.en_entretien(e).is_some());
        if !entretenu && !cellule.0.avarie() && !cellule.0.en_reparation() {
            comptes.noter(Moyen::Aeronef, (a.genre.0, a.numero), d_un_aeronef(vol.pos, ordre, missions));
        }
    }
    for (n, nage, ordre, fret, colons) in &navires {
        let porte = catalogue.navire(n.genre).is_some_and(|t| t.charge > 0.0 || t.colons > 0 || t.embarcation);
        if porte {
            let o = d_un_navire(nage.map(|x| x.pos), ordre, fret, colons);
            comptes.noter(Moyen::Navire, (n.genre.0, n.numero), o);
        }
    }
    for (n, roulage, ordre, wagons, avarie) in &trains {
        let Some(t) = catalogue.train(n.genre).filter(|t| t.charge > 0.0 && avarie.0 < IMMOBILISE) else { continue };
        let o = liaison(wagons.voyage.as_ref()).or_else(|| {
            let arrete = *ordre == OrdreTrain::Tenir;
            let ou = arrete.then(|| roulage.attaches(&reseau, t)).and_then(|v| v.first().map(|a| a.pos))?;
            Some(Occupation::Attend(ou))
        });
        comptes.noter(Moyen::Train, (n.genre.0, n.numero), o.unwrap_or(Occupation::Autre));
    }
    comptes.nommer(&depots);
    let vus = comptes.vus();
    if vus != vue.0.1 {
        vue.0 = Arc::new((tick.0.max(1), vus));
    }
}
