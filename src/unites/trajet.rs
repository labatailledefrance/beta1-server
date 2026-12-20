//! Trajets des unités : itinéraires calculés en tâche de fond, rendus à un
//! tick fixé (A-12, P-24).
//!
//! Quand l'ordre d'une unité demande un but que son [`Trajet`] ne mène pas,
//! les tiles du but sont demandées s'il n'est pas dans une tile active (le
//! calcul attend qu'elle soit en service), puis la planification prend un
//! instantané (terrains des tiles actives, réseau routier) et confie le calcul à un pool fixe d'[`OUVRIERS`]. Le résultat est
//! repris au tick `lancement + DELAI_CHEMIN`, que la simulation attend si le
//! calcul n'a pas fini : comme un job dont on lit le résultat à une heure fixée
//! d'avance, le monde ne dépend ni de la charge de la machine ni du nombre de
//! threads.
//!
//! Au plus [`MAX_LANCEMENTS`] calculs lancés par tick, par numéro d'unité
//! croissant ; les autres unités réessaient au tick suivant. Un joueur qui
//! ordonne sans arrêt à 256 unités ne fait ni exploser le nombre de threads
//! ni attendre la simulation plus que de raison (H-05).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::{Mobile, Ordre, Unite};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::routes::grille::Grille;
use crate::routes::itineraire::{self, Demande, Itineraire, Pas};
use crate::routes::{Reseau, ReseauModifie, Routes};
use crate::tiles::{ActiverTile, TileActive, TilesActives};

/// Délai entre le lancement d'un calcul d'itinéraire et sa reprise (ticks) : 1,5 s.
pub const DELAI_CHEMIN: u64 = crate::app::fraction(3, 2);
/// Calculs d'itinéraire lancés au plus par tick.
pub const MAX_LANCEMENTS: usize = 64;
/// Threads du pool de calcul (le résultat n'en dépend pas) : un convoi lance autant de calculs
/// que de véhicules, qui doivent finir dans le délai.
pub const OUVRIERS: usize = 8;

/// Attente des calculs au-delà de laquelle le tick le dit au journal.
const ATTENTE_LONGUE: std::time::Duration = std::time::Duration::from_millis(100);

/// Itinéraire suivi par une unité.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Trajet {
    /// But pour lequel il a été calculé ; `None` : aucun.
    pub pour: Option<Pos>,
    /// Pas restants, le prochain en tête.
    pub pas: VecDeque<Pas>,
    /// Dernier point du trajet : là où l'unité se tient une fois arrivée.
    pub arrivee: Option<Pos>,
    /// Aucun chemin vers ce but : l'unité attend un autre ordre.
    pub echec: bool,
    /// Longueur du trajet du premier pas au dernier (m) : la colonne compare
    /// les longueurs restantes ([`Trajet::restant`]).
    pub reste: f32,
    /// Tick avant lequel l'unité ne cherche pas de nouveau détour ([`super::evitement`]).
    pub detour_apres: u64,
    /// Version : change à chaque nouvel itinéraire ou détour ; le réseau renvoie alors
    /// l'itinéraire aux clients qui suivent l'unité. Hors du hash d'état.
    pub version: u32,
    /// Arcs du réseau routier empruntés : si l'un est coupé, l'unité refait son trajet (B-05).
    pub arcs: Vec<u32>,
}

impl Trajet {
    /// Trajet calculé pour `pour` : l'itinéraire, ou un échec.
    pub fn calcule(pour: Pos, it: Option<Itineraire>) -> Trajet {
        let (pas, arcs) = it.map_or((None, Vec::new()), |i| (Some(i.pas), i.arcs));
        Trajet { arcs, ..Trajet::nouveau(pour, pas) }
    }

    /// Trajet calculé pour `pour` : ses pas, ou un échec.
    pub fn nouveau(pour: Pos, pas: Option<Vec<Pas>>) -> Trajet {
        let arrivee = pas.as_ref().and_then(|p| p.last()).map(|p| p.pos);
        let echec = pas.is_none();
        let mut t = Trajet { pour: Some(pour), pas: pas.unwrap_or_default().into(), arrivee, echec, ..default() };
        t.mesurer();
        t
    }

    /// Recalcule [`Trajet::reste`] après un changement des pas.
    pub fn mesurer(&mut self) {
        self.reste = self.pas.iter().zip(self.pas.iter().skip(1)).map(|(a, b)| a.pos.distance(b.pos)).sum();
    }

    /// Retire le premier pas, franchi.
    pub fn franchir(&mut self) {
        if let Some(p) = self.pas.pop_front() {
            let d = self.pas.front().map_or(0.0, |q| p.pos.distance(q.pos));
            self.reste = (self.reste - d).max(0.0);
        }
    }

    /// Longueur restante depuis `pos` (m) : jusqu'au premier pas, puis le long des pas ;
    /// sans pas, jusqu'au point d'arrivée.
    pub fn restant(&self, pos: Pos) -> f32 {
        match (self.pas.front(), self.arrivee) {
            (Some(p), _) => pos.distance(p.pos) + self.reste,
            (None, Some(a)) => pos.distance(a),
            (None, None) => 0.0,
        }
    }
}

/// Calcul en cours pour une unité.
struct EnCours {
    but: Pos,
    pret_au: u64,
    tache: Tache,
    /// Réseau en service au lancement : s'il l'est encore à la reprise, rien n'a été coupé
    /// depuis, l'itinéraire n'a pas à être revérifié.
    reseau: Option<Arc<Reseau>>,
}

/// Calcul confié au pool, ou déjà fait (pool hors service : calculé sur place, même résultat).
enum Tache {
    Pool(Receiver<Option<Itineraire>>),
    Fait(Option<Itineraire>),
}

impl Tache {
    fn resultat(self) -> Option<Itineraire> {
        match self {
            // Un ouvrier qui a paniqué ne rend pas de chemin.
            Tache::Pool(r) => r.recv().ok().flatten(),
            Tache::Fait(r) => r,
        }
    }
}

type Travail = (Arc<Demande>, Sender<Option<Itineraire>>);

/// Calculs en cours, par numéro d'unité, et pool d'ouvriers.
#[derive(Resource)]
pub struct Planifications {
    en_cours: Mutex<BTreeMap<u32, EnCours>>,
    /// Calculs en cours au tick d'un instantané repris : (but, tick de reprise), relancés
    /// au premier tick pour être repris au même tick qu'avant l'arrêt.
    relances: Mutex<BTreeMap<u32, (Pos, u64)>>,
    /// File du pool ; fermée quand la ressource disparaît, les ouvriers s'arrêtent.
    travaux: Option<Sender<Travail>>,
}

impl Default for Planifications {
    fn default() -> Self {
        let (envoi, file) = unbounded::<Travail>();
        let mut lances = 0;
        for k in 0..OUVRIERS {
            let file = file.clone();
            let ouvrier = std::thread::Builder::new().name(format!("itineraires-{k}")).spawn(move || {
                for (demande, reponse) in file.iter() {
                    let r = std::panic::catch_unwind(|| itineraire::calculer(&demande)).ok().flatten();
                    let _ = reponse.send(r);
                }
            });
            match ouvrier {
                Ok(_) => lances += 1,
                Err(e) => error!("itinéraires : ouvrier {k} impossible : {e}"),
            }
        }
        Planifications {
            en_cours: Mutex::default(),
            relances: Mutex::default(),
            travaux: (lances > 0).then_some(envoi),
        }
    }
}

impl Planifications {
    /// Nombre de calculs en cours.
    pub fn len(&self) -> usize {
        self.en_cours.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
    /// Aucun calcul en cours.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Calculs en cours : (unité, but, tick de reprise), par numéro.
    pub fn en_cours(&self) -> Vec<(u32, Pos, u64)> {
        let e = self.en_cours.lock().unwrap_or_else(PoisonError::into_inner);
        e.iter().map(|(n, c)| (*n, c.but, c.pret_au)).collect()
    }
    /// Calculs à relancer au premier tick (reprise d'un instantané).
    pub fn relancer(&self, liste: &[(u32, Pos, u64)]) {
        let mut r = self.relances.lock().unwrap_or_else(PoisonError::into_inner);
        r.extend(liste.iter().map(|&(n, but, pret_au)| (n, (but, pret_au))));
    }
    /// Oublie le calcul en cours d'une unité disparue.
    pub fn oublier(&self, numero: u32) {
        self.en_cours.lock().unwrap_or_else(PoisonError::into_inner).remove(&numero);
    }
    fn lancer(&self, demande: Demande) -> Tache {
        let demande = Arc::new(demande);
        if let Some(t) = &self.travaux {
            let (reponse, recu) = bounded(1);
            if t.send((demande.clone(), reponse)).is_ok() {
                return Tache::Pool(recu);
            }
        }
        Tache::Fait(itineraire::calculer(&demande))
    }
}

/// Reprend les calculs arrivés à leur tick, puis lance ceux que les ordres demandent.
#[allow(clippy::too_many_arguments)]
pub fn planifier(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    routes: Res<Routes>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    planifications: Res<Planifications>,
    mut unites: Query<(&Unite, &Mobile, &Ordre, &mut Trajet, Option<&crate::sante::Sante>)>,
    mut activer: MessageWriter<ActiverTile>,
) {
    let mut en_cours = planifications.en_cours.lock().unwrap_or_else(PoisonError::into_inner);
    let grille_active = || {
        Grille::new(
            actives.0.iter().filter_map(|(id, &e)| tiles.get(e).ok().map(|t| (*id, t.terrain.clone()))).collect(),
        )
    };
    // Reprise d'un instantané : les calculs qui étaient en cours, relancés pour leur tick.
    let relances = std::mem::take(&mut *planifications.relances.lock().unwrap_or_else(PoisonError::into_inner));
    if !relances.is_empty() {
        let grille = grille_active();
        for (u, m, ..) in &unites {
            let Some(&(but, pret_au)) = relances.get(&u.numero) else { continue };
            let Some(d) = demande(&catalogue, &routes, &grille, u.genre, m.pos, but) else { continue };
            let reseau = routes.0.clone();
            en_cours.insert(u.numero, EnCours { but, pret_au, tache: planifications.lancer(d), reseau });
        }
    }
    // Unités à lancer : (numéro, type, départ, but), triées par numéro.
    let mut a_lancer = Vec::new();
    let mut a_activer = std::collections::BTreeSet::new();
    let debut = std::time::Instant::now();
    let (mut attente, mut attendus) = (std::time::Duration::ZERO, 0);
    for (u, m, ordre, mut trajet, sante) in &mut unites {
        let voulu = crate::sante::but_voulu(ordre, sante);
        // Reprise : à son tick, jamais avant ni après.
        if en_cours.get(&u.numero).is_some_and(|c| c.pret_au <= tick.0)
            && let Some(c) = en_cours.remove(&u.numero)
        {
            let avant = debut.elapsed();
            let it = c.tache.resultat();
            attente += debut.elapsed() - avant;
            attendus += 1;
            // Calculé avant une coupure qui le rend faux : il est refait tout de suite (B-05). Sur
            // le réseau encore en service, il n'emprunte aucun arc coupé (la recherche les évite).
            let coupe = !meme_reseau(&c.reseau, &routes)
                && it.as_ref().is_some_and(|i| passe_par_une_coupure(&routes, &catalogue, u.genre, &i.arcs));
            if voulu == Some(c.but) && !coupe {
                let version = trajet.version.wrapping_add(1);
                *trajet = Trajet { version, ..Trajet::calcule(c.but, it) };
            }
        }
        let Some(but) = voulu else {
            // Tenir : plus de trajet ; un calcul en cours finit seul, ignoré.
            en_cours.remove(&u.numero);
            if trajet.pour.is_some() {
                let version = trajet.version.wrapping_add(1);
                *trajet = Trajet { version, ..default() };
            }
            continue;
        };
        if trajet.pour == Some(but) || en_cours.get(&u.numero).is_some_and(|c| c.but == but) {
            continue;
        }
        // But hors des tiles actives : elles sont demandées (le but et ses voisines), et le
        // calcul attend qu'il soit en service (l'itinéraire finit sur une case de sa tile).
        if !actives.0.contains_key(&but.tile) {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    a_activer.insert(beta1_common::geo::TileId { ix: but.tile.ix + dx, iy: but.tile.iy + dy });
                }
            }
            continue;
        }
        a_lancer.push((u.numero, u.genre, m.pos, but));
    }
    if attente > ATTENTE_LONGUE {
        warn!("itinéraires : le tick {} a attendu {} ms ({attendus} calculs repris)", tick.0, attente.as_millis());
    }
    a_activer.retain(|t| !actives.0.contains_key(t));
    activer.write_batch(a_activer.into_iter().map(ActiverTile));
    if a_lancer.is_empty() {
        return;
    }
    a_lancer.sort_unstable_by_key(|x| x.0);
    let grille = grille_active();
    for (numero, genre, depart, but) in a_lancer.into_iter().take(MAX_LANCEMENTS) {
        let Some(d) = demande(&catalogue, &routes, &grille, genre, depart, but) else { continue };
        let tache = planifications.lancer(d);
        let reseau = routes.0.clone();
        en_cours.insert(numero, EnCours { but, pret_au: tick.0 + DELAI_CHEMIN, tache, reseau });
    }
}

/// `lance` est-il le réseau en service ? (Le réseau du lancement est gardé : son adresse
/// ne peut pas être reprise par un autre.)
fn meme_reseau(lance: &Option<Arc<Reseau>>, routes: &Routes) -> bool {
    match (lance, &routes.0) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// Un des `arcs` est-il coupé pour la classe d'itinéraire du type `genre` (B-05) ?
fn passe_par_une_coupure(
    routes: &Routes,
    catalogue: &Catalogue,
    genre: beta1_common::catalogue::IdUnite,
    arcs: &[u32],
) -> bool {
    let (Some(r), Some(t)) = (routes.0.as_ref(), catalogue.unite(genre)) else { return false };
    arcs.iter().any(|&a| r.poids(t.itineraire, a) >= crate::routes::classes::INFINI)
}

/// Distance d'une tile dont des cases ferment, sous laquelle une unité refait son trajet (m).
pub const RAYON_REPLANIFIER: f32 = 2000.0;

/// Quand des cases se ferment (construction bâtie), les unités proches refont leur trajet.
pub fn replanifier(mut lus: MessageReader<crate::tiles::Bloquer>, mut unites: Query<(&Mobile, &mut Trajet)>) {
    let tiles: std::collections::BTreeSet<beta1_common::geo::TileId> = lus.read().map(|b| b.tile).collect();
    if tiles.is_empty() {
        return;
    }
    for (m, mut trajet) in &mut unites {
        let proche = tiles.iter().any(|&t| m.pos.distance(Pos { tile: t, local: [0.0; 2] }) < RAYON_REPLANIFIER);
        if proche && trajet.pour.is_some() {
            trajet.pour = None;
        }
    }
}

/// Le réseau routier a été coupé (B-05) : les unités dont le trajet emprunte une arête que la
/// bascule vient de couper pour leur classe le refont ; elles attendent sur place le nouveau,
/// comme après une construction bâtie. Les arêtes déjà coupées avant ne sont pas relues : aucun
/// trajet n'y passe (la recherche les évite, et cette vérification suit chaque bascule).
pub fn replanifier_coupures(
    mut lus: MessageReader<ReseauModifie>,
    catalogue: Res<Catalogue>,
    mut unites: Query<(&Unite, &mut Trajet)>,
) {
    let mut coupees: BTreeMap<u32, u64> = BTreeMap::new();
    for m in lus.read() {
        for &(e, classes) in &m.coupees {
            *coupees.entry(e).or_default() |= classes;
        }
    }
    if coupees.is_empty() {
        return;
    }
    let coupees: Vec<(u32, u64)> = coupees.into_iter().collect();
    let lots = bevy::ecs::batching::BatchingStrategy::new().min_batch_size(LOT_COUPURES);
    unites.par_iter_mut().batching_strategy(lots).for_each(|(u, mut trajet)| {
        if trajet.pour.is_none() || trajet.arcs.is_empty() {
            return;
        }
        let Some(k) = catalogue.unite(u.genre).map(|t| t.itineraire.0) else { return };
        let bit = 1u64.checked_shl(u32::from(k)).unwrap_or(0);
        if emprunte(&trajet.arcs, &coupees, bit) {
            trajet.pour = None;
        }
    });
}

/// Unités vérifiées au moins par lot de [`replanifier_coupures`].
const LOT_COUPURES: usize = 64;

/// Un des `arcs` (`2e`, `2e + 1`) est-il sur une arête de `coupees` (croissantes) coupée pour
/// la classe `bit` ?
fn emprunte(arcs: &[u32], coupees: &[(u32, u64)], bit: u64) -> bool {
    arcs.iter().any(|&a| coupees.binary_search_by_key(&(a >> 1), |c| c.0).is_ok_and(|i| coupees[i].1 & bit != 0))
}

/// Demande d'itinéraire d'une unité de type `genre`, de `depart` à `but`.
fn demande(
    catalogue: &Catalogue,
    routes: &Routes,
    grille: &Grille,
    genre: beta1_common::catalogue::IdUnite,
    depart: Pos,
    but: Pos,
) -> Option<Demande> {
    let t = catalogue.unite(genre)?;
    Some(Demande {
        grille: grille.clone(),
        reseau: routes.0.clone(),
        classe: t.itineraire,
        vitesse: t.vitesse_marche,
        // Véhicule : sa vitesse maximale sur la route ; à pied, on marche aussi sur la route.
        vitesse_route: if t.vehicule.is_some() { t.vitesse_course } else { t.vitesse_marche },
        depart,
        but,
    })
}

crate::sauvegarde::format::sauver_struct!(Trajet { pour, pas, arrivee, echec, reste, detour_apres, version, arcs });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_trajet_emprunte_une_arete_coupee_pour_sa_classe() {
        // Arêtes 3 (classes 0 et 2) et 10 (classe 1) coupées.
        let coupees = [(3, 0b101), (10, 0b010)];
        // Arcs 6 et 7 : l'arête 3, dans un sens ou dans l'autre.
        assert!(emprunte(&[1, 7, 40], &coupees, 0b001));
        assert!(emprunte(&[6], &coupees, 0b100));
        assert!(!emprunte(&[6, 7], &coupees, 0b010), "l'arête 3 reste ouverte à la classe 1");
        assert!(emprunte(&[21], &coupees, 0b010));
        assert!(!emprunte(&[0, 1, 2, 3, 4, 5, 8, 9, 22], &coupees, 0b111));
        assert!(!emprunte(&[], &coupees, 0b111));
    }
}
