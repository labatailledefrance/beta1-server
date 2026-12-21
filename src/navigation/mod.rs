//! Navigation maritime (G-01) : la carte marine, la recherche de route et le routeur des navires.
//!
//! Un navire qu'on envoie quelque part n'y va plus tout droit : si la ligne droite est libre sur
//! la [`carte`], il la prend ; sinon une [`route`] contourne les terres, les îles, les
//! hauts-fonds et l'estran, d'après son tirant d'eau et sa longueur. [`crate::navires`] la suit.
//!
//! Le calcul part en tâche de fond et rend son résultat à un tick fixé, comme les itinéraires à
//! terre ([`crate::unites`], A-12) : [`DELAI_ROUTE`] ticks après la demande, que la simulation
//! attend s'il le faut. D'ici là, le navire stoppe.

pub mod carte;
pub mod postes;
pub mod route;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::EtapeNavette;

use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::etat::{Inscrire, Rang, Section, lire};
use crate::navires::{Nage, Navire, OrdreNavire};
use crate::routes::itineraire::Pas;
use crate::tiles::Donnees;
use crate::unites::Trajet;

pub use carte::CarteMarine;
pub use postes::{Poste, postes};
pub use route::Gabarit;

/// Délai entre la demande d'une route et sa reprise (ticks) : 3 s, bien plus que la plus longue
/// (355 km le long des côtes : 0,3 s).
pub const DELAI_ROUTE: u64 = crate::app::secondes(3);
/// Threads de calcul des routes (le résultat n'en dépend pas).
const OUVRIERS: usize = 4;
/// Calculs en cours au plus : une flotte entière envoyée d'un coup part en quelques secondes,
/// sans que la simulation attende une file de calculs.
const CALCULS_MAX: usize = 8;
/// Threads de lecture des tiles côtières au démarrage.
const LECTEURS: usize = 16;
/// Un but qui bouge de moins de cela (m) garde sa route : un navire au mouillage, une grève
/// partagée par une navette de plus ou de moins.
const BUT_STABLE: f32 = 60.0;
/// À moins de cela du circuit (m), un navire en patrouille le suit sans route.
pub const PRES_DU_CIRCUIT: f32 = 1500.0;

/// Route suivie par un navire : un trajet comme celui d'une unité, dans son propre composant
/// (chaque plugin n'écrit que les siens).
#[derive(Component, Debug, Clone, Default, PartialEq, Deref, DerefMut)]
pub struct RouteMer(pub Trajet);

crate::etat::format::sauver_newtype!(RouteMer);

/// La carte marine de la partie.
#[derive(Resource, Debug, Clone, Default)]
pub struct Carte(pub Arc<CarteMarine>);

/// Une route à calculer.
struct Demande {
    carte: Arc<CarteMarine>,
    gabarit: Gabarit,
    de: Pos,
    a: Pos,
}

type Reponse = Option<Vec<Pos>>;

/// Route en cours de calcul.
struct EnCours {
    but: Pos,
    pret_au: u64,
    reponse: Receiver<Reponse>,
}

/// Routes en cours de calcul, par numéro de navire, et leurs ouvriers.
#[derive(Resource)]
pub struct Routeur {
    en_cours: Mutex<BTreeMap<u32, EnCours>>,
    /// Calculs en cours au tick d'un instantané repris, relancés pour être repris au même tick.
    relances: Mutex<BTreeMap<u32, (Pos, u64)>>,
    travaux: Sender<(Demande, Sender<Reponse>)>,
}

impl Default for Routeur {
    fn default() -> Self {
        let (travaux, file) = unbounded::<(Demande, Sender<Reponse>)>();
        for k in 0..OUVRIERS {
            let file = file.clone();
            let ouvrier = std::thread::Builder::new().name(format!("routes-mer-{k}")).spawn(move || {
                for (d, reponse) in file.iter() {
                    let r = std::panic::catch_unwind(|| route::chercher(&d.carte, d.gabarit, d.de, d.a));
                    let _ = reponse.send(r.ok().flatten());
                }
            });
            if let Err(e) = ouvrier {
                error!("routes maritimes : ouvrier {k} impossible : {e}");
            }
        }
        Routeur { en_cours: Mutex::default(), relances: Mutex::default(), travaux }
    }
}

impl Routeur {
    /// Calculs en cours : (navire, but, tick de reprise), par numéro.
    pub fn en_cours(&self) -> Vec<(u32, Pos, u64)> {
        let e = self.en_cours.lock().unwrap_or_else(PoisonError::into_inner);
        e.iter().map(|(n, c)| (*n, c.but, c.pret_au)).collect()
    }

    /// Calculs à relancer au premier tick (reprise d'un instantané) : le navire, stoppé en
    /// attendant, n'a pas bougé ; la route sera la même.
    pub fn relancer(&self, liste: &[(u32, Pos, u64)]) {
        let mut r = self.relances.lock().unwrap_or_else(PoisonError::into_inner);
        r.extend(liste.iter().map(|&(n, but, pret_au)| (n, (but, pret_au))));
    }

    fn lancer(&self, d: Demande, but: Pos, pret_au: u64) -> EnCours {
        let (envoi, reponse) = bounded(1);
        // Sans ouvrier, la file se ferme et la réponse aussi : pas de route.
        let _ = self.travaux.send((d, envoi));
        EnCours { but, pret_au, reponse }
    }
}

/// Plugin de la navigation : la carte marine, lue au démarrage, et le routeur.
pub struct NavigationPlugin;

impl Plugin for NavigationPlugin {
    fn build(&self, app: &mut App) {
        // Routes en calcul : (navire, but, tick de reprise), relancées pour le même tick.
        app.inscrire(
            "navigation.routes",
            Rang::Reste,
            |r: Res<Routeur>| Section::de(&r.en_cours()),
            |w, r| {
                w.resource::<Routeur>().relancer(&lire::<Vec<(u32, Pos, u64)>>(r)?);
                Ok(())
            },
        );
        let publication = app.world().get_resource::<Donnees>().and_then(|d| d.0.clone());
        let carte = publication.map(|p| {
            let debut = std::time::Instant::now();
            let c = CarteMarine::ouvrir(&p, LECTEURS);
            (c, debut.elapsed().as_secs_f32())
        });
        let (carte, secondes) = carte.unwrap_or_default();
        let (cotes, fermees) = carte.taille();
        let annoncer = move || {
            if cotes > 0 {
                info!("carte marine : {cotes} tiles côtières, {fermees} fermées, lue en {secondes:.1} s");
            }
        };
        app.insert_resource(Carte(Arc::new(carte)))
            .init_resource::<Routeur>()
            .add_systems(Startup, annoncer)
            .add_systems(FixedUpdate, router.in_set(Phase::Decision));
    }
}

/// Où un navire veut aller par une route ; `None` : nulle part, ou tout droit.
fn destination(o: &OrdreNavire, nage: &Nage, poste: Option<&Poste>) -> Option<Pos> {
    match *o {
        OrdreNavire::Tenir | OrdreNavire::Debarquer => None,
        OrdreNavire::Rejoindre { but } => Some(but),
        OrdreNavire::Patrouiller { circuit, depart } => {
            let avance = if nage.circuit == Some((circuit, depart)) { nage.avance } else { depart };
            let p = circuit.point(avance);
            (nage.pos.distance(p) > PRES_DU_CIRCUIT).then_some(p)
        }
        OrdreNavire::Navette(x) => match x.etape {
            EtapeNavette::VersNavire | EtapeNavette::Chargement => poste.map(|p| p.bord),
            EtapeNavette::VersPlage => poste.map(|p| p.greve),
            EtapeNavette::Dechargement => None,
        },
    }
}

/// Donne sa route à chaque navire qui va quelque part : tout droit si la voie est libre, sinon
/// calculée en tâche de fond ; reprend celles dont c'est le tick. Par numéro croissant.
fn router(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    carte: Res<Carte>,
    routeur: Res<Routeur>,
    mut navires: Query<(&Navire, &Nage, &OrdreNavire, &mut RouteMer)>,
) {
    let postes = postes(&catalogue, navires.iter().map(|(n, x, o, _)| (n, x, o)));
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let mut en_cours = routeur.en_cours.lock().unwrap_or_else(PoisonError::into_inner);
    let mut relances = std::mem::take(&mut *routeur.relances.lock().unwrap_or_else(PoisonError::into_inner));
    let mut restent = BTreeMap::new();
    for (n, nage, ordre, trajet) in &mut liste {
        let Some(gabarit) = catalogue.navire(n.genre).map(Gabarit::de) else { continue };
        let Some(but) = destination(ordre, nage, postes.get(&n.numero)) else {
            if trajet.pour.is_some() {
                trajet.0 = Trajet { version: trajet.version.wrapping_add(1), ..Trajet::default() };
            }
            continue;
        };
        let demande = |a: Pos| Demande { carte: carte.0.clone(), gabarit, de: nage.pos, a };
        let calcul = en_cours.remove(&n.numero).or_else(|| {
            let (but, pret_au) = relances.remove(&n.numero)?;
            Some(routeur.lancer(demande(but), but, pret_au))
        });
        // Un nouveau but remplace le calcul en cours.
        if let Some(c) = calcul.filter(|c| meme_but(ordre, c.but, but)) {
            if tick.0 < c.pret_au {
                restent.insert(n.numero, c);
                continue;
            }
            let points = c.reponse.recv().ok().flatten();
            let vitesse = catalogue.navire(n.genre).map_or(0.0, |t| t.vitesse);
            let pas = points.map(|p| p.into_iter().map(|pos| Pas { pos, vitesse }).collect::<Vec<_>>());
            if pas.is_none() {
                info!("navire {} : pas de route vers son but", n.numero);
            }
            let version = trajet.version.wrapping_add(1);
            trajet.0 = Trajet { version, ..Trajet::nouveau(c.but, pas) };
            continue;
        }
        if trajet.pour.is_some_and(|p| meme_but(ordre, p, but)) {
            continue;
        }
        if route::libre(&carte.0, gabarit, nage.pos, but) {
            let vitesse = catalogue.navire(n.genre).map_or(0.0, |t| t.vitesse);
            let version = trajet.version.wrapping_add(1);
            trajet.0 = Trajet { version, ..Trajet::nouveau(but, Some(vec![Pas { pos: but, vitesse }])) };
            continue;
        }
        // L'ancienne route ne mène plus au but : il stoppe en attendant la nouvelle.
        if trajet.pour.is_some() {
            trajet.0 = Trajet { version: trajet.version.wrapping_add(1), ..Trajet::default() };
        }
        if restent.len() + en_cours.len() < CALCULS_MAX {
            restent.insert(n.numero, routeur.lancer(demande(but), but, tick.0 + DELAI_ROUTE));
        }
    }
    *en_cours = restent;
}

/// Le but `a` vaut pour `b` : le même point, ou, pour une navette dont le navire dérive, un
/// point voisin.
fn meme_but(o: &OrdreNavire, a: Pos, b: Pos) -> bool {
    a == b || matches!(o, OrdreNavire::Navette(_)) && a.distance(b) < BUT_STABLE
}
