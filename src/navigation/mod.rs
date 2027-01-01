//! Navigation maritime (G-01) : la carte marine, la recherche de route et le routeur des navires.
//!
//! Un navire qu'on envoie quelque part n'y va plus tout droit : si la ligne droite est libre sur
//! la [`carte`], il la prend ; sinon une [`route`] contourne les terres, les îles, les
//! hauts-fonds et l'estran, d'après son tirant d'eau et sa longueur. [`crate::navires`] la suit.
//!
//! Le calcul part en tâche de fond et rend son résultat à un tick fixé, comme les itinéraires à
//! terre ([`crate::unites`], A-12) : [`DELAI_ROUTE`] ticks après la demande, que la simulation
//! attend s'il le faut. D'ici là, le navire stoppe. Au plus [`CALCULS_MAX`] à la fois ; les autres
//! navires attendent leur tour, la plus ancienne demande d'abord ([`crate::calculs`]).

pub mod carte;
pub mod escales;
pub mod postes;
pub mod route;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::EtapeNavette;

use crate::app::{Phase, Tick};
use crate::calculs::{Attente, Calcul, Ouvriers};
use crate::catalogue::Catalogue;
use crate::etat::{Inscrire, Rang, Section, lire};
use crate::navires::soutes::Soutes;
use crate::navires::traversee::{Traversee, Traversees};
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
/// Distance au plus où un navire commence à virer vers le point suivant de sa route (m).
const VIRAGE_MAX: f32 = 600.0;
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

/// Route en cours de calcul.
struct EnCours {
    but: Pos,
    pret_au: u64,
    calcul: Calcul<Demande, Vec<Pos>>,
}

/// Navires dont la route attend son calcul.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
struct EnAttente(Attente);

crate::etat::format::sauver_newtype!(EnAttente);

/// Routes en cours de calcul, par numéro de navire, et leurs ouvriers.
#[derive(Resource)]
pub struct Routeur {
    en_cours: Mutex<BTreeMap<u32, EnCours>>,
    /// Calculs en cours au tick d'un instantané repris, relancés pour être repris au même tick.
    relances: Mutex<BTreeMap<u32, (Pos, u64)>>,
    ouvriers: Ouvriers<Demande, Vec<Pos>>,
}

impl Default for Routeur {
    fn default() -> Self {
        let calculer = |d: &Demande| route::chercher(&d.carte, d.gabarit, d.de, d.a);
        Routeur {
            en_cours: Mutex::default(),
            relances: Mutex::default(),
            ouvriers: Ouvriers::new("routes-mer", OUVRIERS, calculer),
        }
    }
}

impl Routeur {
    /// Calculs en cours, ou à relancer : (navire, but, tick de reprise), par numéro.
    pub fn en_cours(&self) -> Vec<(u32, Pos, u64)> {
        let mut tous = self.relances.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let e = self.en_cours.lock().unwrap_or_else(PoisonError::into_inner);
        tous.extend(e.iter().map(|(n, c)| (*n, (c.but, c.pret_au))));
        tous.into_iter().map(|(n, (but, pret_au))| (n, but, pret_au)).collect()
    }

    /// Calculs à relancer au premier tick (reprise d'un instantané) : le navire, stoppé en
    /// attendant, n'a pas bougé ; la route sera la même.
    pub fn relancer(&self, liste: &[(u32, Pos, u64)]) {
        let mut r = self.relances.lock().unwrap_or_else(PoisonError::into_inner);
        r.extend(liste.iter().map(|&(n, but, pret_au)| (n, (but, pret_au))));
    }

    fn lancer(&self, d: Demande, pret_au: u64) -> EnCours {
        EnCours { but: d.a, pret_au, calcul: self.ouvriers.lancer(d) }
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
        )
        .inscrire_ressource::<EnAttente>("navigation.routes_en_attente");
        let publication = app.world().get_resource::<Donnees>().and_then(|d| d.0.clone());
        let fleuves = app.world().get_resource::<Catalogue>().map(|c| c.fleuves().to_vec()).unwrap_or_default();
        let carte = publication.map(|p| {
            let debut = std::time::Instant::now();
            let c = CarteMarine::ouvrir(&p, &fleuves, LECTEURS);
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
            .init_resource::<EnAttente>()
            .add_systems(Startup, annoncer)
            .add_systems(FixedUpdate, (router, franchir).chain().in_set(Phase::Decision).after(Traversees));
    }
}

/// Où un navire veut aller par une route ; `None` : nulle part, ou tout droit.
fn destination(o: &OrdreNavire, nage: &Nage, poste: Option<&Poste>) -> Option<Pos> {
    match *o {
        OrdreNavire::Tenir | OrdreNavire::Debarquer | OrdreNavire::MettreATerre { .. } | OrdreNavire::Feu(_) => None,
        OrdreNavire::Rejoindre { but } => Some(but),
        OrdreNavire::Patrouiller { circuit, depart } => {
            let avance = if nage.circuit == Some((circuit, depart)) { nage.avance } else { depart };
            let p = circuit.point(avance);
            (nage.pos.distance(p) > PRES_DU_CIRCUIT).then_some(p)
        }
        OrdreNavire::Navette(x) => match x.etape {
            EtapeNavette::VersNavire | EtapeNavette::AuNavire => poste.map(|p| p.bord),
            EtapeNavette::VersPlage => poste.map(|p| p.greve),
            EtapeNavette::ATerre => None,
        },
    }
}

/// Un navire à flot et sa route.
type Navigant = (
    &'static Navire,
    &'static Nage,
    &'static OrdreNavire,
    (&'static Traversee, &'static Soutes),
    &'static mut RouteMer,
);

/// Donne sa route à chaque navire qui va quelque part : tout droit si la voie est libre, sinon
/// calculée en tâche de fond ; reprend celles dont c'est le tick. Un navire qui va traverser la haute mer va
/// d'abord à sa porte ; celui qui n'a pas de quoi la traverser attend là où il est.
fn router(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    carte: Res<Carte>,
    routeur: Res<Routeur>,
    mut attente: ResMut<EnAttente>,
    mut navires: Query<Navigant>,
) {
    let postes = postes(&catalogue, navires.iter().map(|(n, x, o, ..)| (n, x, o)));
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let mut en_cours = routeur.en_cours.lock().unwrap_or_else(PoisonError::into_inner);
    let mut relances = std::mem::take(&mut *routeur.relances.lock().unwrap_or_else(PoisonError::into_inner));
    let mut restent = BTreeMap::new();
    let mut a_lancer = Vec::new();
    for (n, nage, ordre, (traversee, soutes), trajet) in &mut liste {
        let Some(gabarit) = catalogue.navire(n.genre).map(Gabarit::de) else { continue };
        let voulu = || destination(ordre, nage, postes.get(&n.numero)).filter(|_| !soutes.attend);
        let Some(but) = traversee.porte.or_else(voulu) else {
            if trajet.pour.is_some() {
                trajet.0 = Trajet { version: trajet.version.wrapping_add(1), ..Trajet::default() };
            }
            continue;
        };
        let demande = |a: Pos| Demande { carte: carte.0.clone(), gabarit, de: nage.pos, a };
        let calcul = en_cours.remove(&n.numero).or_else(|| {
            let (but, pret_au) = relances.remove(&n.numero)?;
            Some(routeur.lancer(demande(but), pret_au))
        });
        // Un nouveau but remplace le calcul en cours, abandonné.
        if let Some(c) = calcul.filter(|c| meme_but(ordre, c.but, but)) {
            if tick.0 < c.pret_au {
                restent.insert(n.numero, c);
                continue;
            }
            let points = crate::telemetrie::mesurer("route_maritime", || c.calcul.resultat());
            let vitesse = catalogue.navire(n.genre).map_or(0.0, |t| t.vitesse);
            let pas = points.map(|p| p.into_iter().map(|pos| Pas { pos, vitesse, revetu: false }).collect::<Vec<_>>());
            if pas.is_none() {
                info!(numero = n.numero, "navire : pas de route vers son but");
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
            trajet.0 = Trajet { version, ..Trajet::nouveau(but, Some(vec![Pas { pos: but, vitesse, revetu: false }])) };
            continue;
        }
        // L'ancienne route ne mène plus au but : il stoppe en attendant la nouvelle.
        if trajet.pour.is_some() {
            trajet.0 = Trajet { version: trajet.version.wrapping_add(1), ..Trajet::default() };
        }
        a_lancer.push((n.numero, demande(but)));
    }
    let mut occupees = restent.len();
    let servies = attente.0.servir(tick.0, a_lancer, |_| {
        occupees += 1;
        occupees <= CALCULS_MAX
    });
    restent.extend(servies.into_iter().map(|(n, d)| (n, routeur.lancer(d, tick.0 + DELAI_ROUTE))));
    *en_cours = restent;
}

/// Lâche les points de leur route que les navires ont atteints. Une route n'est marquée changée que si elle perd un
/// point : le réseau la renvoie dès qu'elle change.
fn franchir(catalogue: Res<Catalogue>, mut navires: Query<(&Navire, &Nage, &mut RouteMer)>) {
    for (n, nage, mut route) in &mut navires {
        let Some(t) = catalogue.navire(n.genre) else { continue };
        while atteint(nage.pos, (t.vitesse / t.virage, t.longueur / 2.0), &route) {
            route.franchir();
        }
    }
}

/// Un navire en `pos` a atteint le premier point de sa route : il vire vers le suivant assez tôt pour s'inscrire dans son
/// cercle de giration, de rayon `giration` ; toujours, à une `demie` longueur. Le dernier point ne se lâche pas : c'est
/// l'arrivée.
fn atteint(pos: Pos, (giration, demie): (f32, f32), route: &Trajet) -> bool {
    let (Some(a), Some(b)) = (route.pas.front(), route.pas.get(1)) else { return false };
    let (v, w) = (Vec2::from(pos.vector_to(a.pos)), Vec2::from(a.pos.vector_to(b.pos)));
    let distance = v.length();
    distance <= demie || distance <= (giration * (v.angle_to(w).abs() / 2.0).tan()).clamp(demie, VIRAGE_MAX)
}

/// Le but `a` vaut pour `b` : le même point, ou, pour une navette dont le navire dérive, un
/// point voisin.
fn meme_but(o: &OrdreNavire, a: Pos, b: Pos) -> bool {
    a == b || matches!(o, OrdreNavire::Navette(_)) && a.distance(b) < BUT_STABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_calcul_a_relancer_est_encore_en_cours() {
        let (routeur, but) = (Routeur::default(), Pos::new(146, 6837, 10.0, 20.0));
        routeur.relancer(&[(7, but, 900), (3, but, 850)]);
        assert_eq!(routeur.en_cours(), [(3, but, 850), (7, but, 900)]);
    }

    #[test]
    fn un_navire_vire_avant_le_point_selon_l_angle() {
        let ici = Pos::new(146, 6837, 0.0, 0.0);
        let route = |points: &[[f32; 2]]| {
            let pas = points.iter().map(|&p| Pas { pos: ici.offset(p), vitesse: 10.0, revetu: false }).collect();
            Trajet::nouveau(ici.offset(points[points.len() - 1]), Some(pas))
        };
        let passe = |points: &[[f32; 2]]| atteint(ici, (300.0, 50.0), &route(points));
        // Tout droit : à une demi-longueur du point. À angle droit : à un rayon de giration.
        assert!(!passe(&[[60.0, 0.0], [2000.0, 0.0]]) && passe(&[[40.0, 0.0], [2000.0, 0.0]]));
        assert!(!passe(&[[310.0, 0.0], [310.0, 2000.0]]) && passe(&[[290.0, 0.0], [290.0, -2000.0]]));
        // En demi-tour, jamais de plus loin que la limite ; sur le point même, il passe au suivant.
        assert!(!passe(&[[VIRAGE_MAX + 10.0, 0.0], [0.0, 1.0]]) && passe(&[[0.0, 0.0], [2000.0, 0.0]]));
        // L'arrivée ne se lâche pas.
        assert!(!passe(&[[10.0, 0.0]]));
    }
}
