//! Trajets des unités : itinéraires calculés en tâche de fond, rendus à un
//! tick fixé (A-12, P-24).
//!
//! Quand l'ordre d'une unité demande un but que son [`Trajet`] ne mène pas,
//! le terrain autour du but est lu s'il n'est pas dans une tile active, sans l'activer
//! ([`crate::tiles::lecture`]) ; le calcul attend cette lecture, puis la planification prend un
//! instantané (terrains des tiles actives et lues, réseau routier) et confie le calcul à des
//! [`OUVRIERS`] ([`crate::calculs`]). Le résultat est repris au tick `lancement + DELAI_CHEMIN`,
//! que la simulation attend si le calcul n'a pas fini : comme un job dont on lit le résultat à
//! une heure fixée d'avance, le monde ne dépend ni de la charge de la machine ni du nombre de
//! threads.
//!
//! Au plus [`MAX_LANCEMENTS`] calculs lancés par tick, et [`COUT_EN_COURS`] de coût estimé en
//! cours : ce que les ouvriers finissent avant l'échéance, pour que le tick n'attende pas (H-05).
//! Les autres unités attendent leur tour ([`EnAttente`]), la plus ancienne demande d'abord ; un
//! ordre remplacé abandonne son calcul et rend sa place (H-02). Les terrains lus sont bornés
//! aussi : un but dont le terrain n'a pas de place attend de même ([`EnLecture`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use bevy::prelude::*;

use beta1_common::catalogue::IdItineraire;
use beta1_common::geo::{Pos, TileId};

use super::{Attelages, Mobile, Ordre, Unite};
use crate::app::Tick;
use crate::calculs::{Attente, Calcul, Ouvriers};
use crate::catalogue::Catalogue;
use crate::constructions::{Construction, ponts};
use crate::routes::grille::{Grille, case_globale, rang};
use crate::routes::itineraire::{self, Demande, Itineraire, Pas};
use crate::routes::{Reseau, ReseauModifie, Routes};
use crate::tiles::terrain::CASE;
use crate::tiles::{Bloquer, Debloquer, Fermeture, LireTile, TerrainsLus, TileActive, TilesActives, autour};

/// Délai entre le lancement d'un calcul d'itinéraire et sa reprise (ticks) : 1,5 s.
pub const DELAI_CHEMIN: u64 = crate::app::fraction(3, 2);
/// Calculs d'itinéraire lancés au plus par tick.
pub const MAX_LANCEMENTS: usize = 64;
/// Threads du pool de calcul (le résultat n'en dépend pas) : un convoi lance autant de calculs
/// que de véhicules, qui doivent finir dans le délai.
pub const OUVRIERS: usize = 8;
/// Coût estimé des calculs en cours au plus ([`itineraire::cout`], ms) : la moitié de ce que les
/// ouvriers font dans le délai ; l'autre moitié couvre une machine plus lente ou chargée.
pub const COUT_EN_COURS: u32 =
    OUVRIERS as u32 * (DELAI_CHEMIN as u32 * 1000 / beta1_common::protocol::TICKS_PER_SECOND) / 2;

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
    /// Distance à droite de l'axe où roule le véhicule (m ; négative : à gauche), le temps d'une rencontre
    /// ([`super::croisement`]).
    pub ecart: f32,
    /// L'écart qu'il cherche à prendre (m).
    pub serre: f32,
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
    /// Coût estimé ([`itineraire::cout`]).
    cout: u32,
    calcul: Calcul<Demande, Itineraire>,
    /// Réseau en service au lancement : s'il l'est encore à la reprise, rien n'a été coupé
    /// depuis, l'itinéraire n'a pas à être revérifié.
    reseau: Option<Arc<Reseau>>,
    /// Ce qui a changé sur le terrain depuis le lancement : il ne l'a pas vu.
    changements: Changements,
}

/// Unités dont l'itinéraire attend son lancement.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct EnAttente(pub Attente);

/// Unités dont le but attend une place parmi les terrains lus.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct EnLecture(pub Attente);

/// Calculs en cours, par numéro d'unité, et leurs ouvriers.
#[derive(Resource)]
pub struct Planifications {
    en_cours: Mutex<BTreeMap<u32, EnCours>>,
    /// Calculs en cours au tick d'un instantané repris : (but, tick de reprise), relancés
    /// au premier tick pour être repris au même tick qu'avant l'arrêt.
    relances: Mutex<BTreeMap<u32, (Pos, u64)>>,
    ouvriers: Ouvriers<Demande, Itineraire>,
}

impl Default for Planifications {
    fn default() -> Self {
        Planifications {
            en_cours: Mutex::default(),
            relances: Mutex::default(),
            ouvriers: Ouvriers::new("itineraires", OUVRIERS, itineraire::calculer),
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
    /// Calculs en cours, ou à relancer : (unité, but, tick de reprise), par numéro.
    pub fn en_cours(&self) -> Vec<(u32, Pos, u64)> {
        let mut tous = self.relances.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let e = self.en_cours.lock().unwrap_or_else(PoisonError::into_inner);
        tous.extend(e.iter().map(|(n, c)| (*n, (c.but, c.pret_au))));
        tous.into_iter().map(|(n, (but, pret_au))| (n, but, pret_au)).collect()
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
    /// Lance le calcul de `d`, repris au tick `pret_au`.
    fn lancer(&self, d: Demande, pret_au: u64) -> EnCours {
        let (but, cout, reseau) = (d.but, itineraire::cout(&d.grille, d.depart, d.but), d.reseau.clone());
        EnCours { but, pret_au, cout, calcul: self.ouvriers.lancer(d), reseau, changements: Changements::default() }
    }
}

/// Reprend les calculs arrivés à leur tick, puis lance ceux que les ordres demandent.
#[allow(clippy::too_many_arguments)]
pub fn planifier(
    tick: Res<Tick>,
    (catalogue, attelages): (Res<Catalogue>, Res<Attelages>),
    routes: Res<Routes>,
    (actives, lus): (Res<TilesActives>, Res<TerrainsLus>),
    (tiles, constructions): (Query<&TileActive>, Query<&Construction>),
    planifications: Res<Planifications>,
    (mut attente, mut en_lecture): (ResMut<EnAttente>, ResMut<EnLecture>),
    mut unites: Query<(&Unite, &Mobile, &Ordre, &mut Trajet, Option<&crate::sante::Sante>)>,
    mut lire: MessageWriter<LireTile>,
) {
    let mut en_cours = planifications.en_cours.lock().unwrap_or_else(PoisonError::into_inner);
    // Le monde d'un lancement : la grille des terrains actifs et lus, les ponts du génie.
    let monde = || {
        let grille = Grille::active(&actives, |e| tiles.get(e).ok().map(|t| t.terrain.clone()))
            .avec(lus.terrains(tick.0).map(|(t, terrain)| (t, terrain.clone())));
        (grille, Arc::new(ponts::passages(&catalogue, constructions.iter())))
    };
    // Reprise d'un instantané : les calculs qui étaient en cours, relancés pour leur tick.
    let relances = std::mem::take(&mut *planifications.relances.lock().unwrap_or_else(PoisonError::into_inner));
    if !relances.is_empty() {
        let monde = monde();
        for (u, m, ..) in &unites {
            let Some(&(but, pret_au)) = relances.get(&u.numero) else { continue };
            let classe = attelages.itineraire(&catalogue, u);
            let Some(d) = demande(&catalogue, &routes, &monde, (u.genre, classe), m.pos, but) else { continue };
            en_cours.insert(u.numero, planifications.lancer(d, pret_au));
        }
    }
    // Unités à lancer : (numéro, ((type, classe d'itinéraire), départ, but)).
    let mut a_lancer = Vec::new();
    // Terrains lus à garder pour elles, et celles dont le but n'est pas encore lu.
    let mut a_lire = BTreeSet::new();
    let mut non_lus = Vec::new();
    let debut = std::time::Instant::now();
    let (mut attendu, mut attendus) = (std::time::Duration::ZERO, 0);
    for (u, m, ordre, mut trajet, sante) in &mut unites {
        // Remorquée, elle ne roule pas : elle refera son trajet une fois dételée.
        let voulu = super::but_voulu(ordre, sante).filter(|_| !attelages.est_remorquee(u.numero));
        // Presque toutes ont déjà leur trajet, ou n'en veulent pas.
        if trajet.pour == voulu && !en_cours.contains_key(&u.numero) {
            continue;
        }
        let classe = attelages.itineraire(&catalogue, u);
        // Reprise : à son tick, jamais avant ni après.
        if en_cours.get(&u.numero).is_some_and(|c| c.pret_au <= tick.0)
            && let Some(c) = en_cours.remove(&u.numero)
        {
            let avant = debut.elapsed();
            let it = crate::telemetrie::mesurer("itineraire", || c.calcul.resultat());
            attendu += debut.elapsed() - avant;
            attendus += 1;
            // Calculé avant une coupure qui le rend faux : il est refait tout de suite (B-05). Sur
            // le réseau encore en service, il n'emprunte aucun arc coupé (la recherche les évite).
            let coupe = !meme_reseau(&c.reseau, &routes)
                && it.as_ref().is_some_and(|i| passe_par_une_coupure(&routes, classe, &i.arcs));
            // De même s'il passe par un mur bâti ou un pont disparu entre-temps.
            let gene = it.as_ref().is_some_and(|i| c.changements.genent(m.pos, i.pas.iter()));
            if voulu == Some(c.but) && !coupe && !gene {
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
        // Un ordre a remplacé celui du calcul en cours : abandonné, il rend sa place.
        if en_cours.get(&u.numero).is_some_and(|c| c.but != but) {
            en_cours.remove(&u.numero);
        }
        if trajet.pour == Some(but) || en_cours.contains_key(&u.numero) {
            continue;
        }
        // But hors des tiles actives : son terrain et celui des voisines sont lus, sans les activer,
        // et le calcul attend (l'itinéraire finit sur une case de sa tile).
        if !actives.0.contains_key(&but.tile) {
            if autour(but.tile).any(|t| !actives.0.contains_key(&t) && lus.terrain(t, tick.0).is_none()) {
                non_lus.push((u.numero, but.tile));
                continue;
            }
            a_lire.extend(autour(but.tile));
        }
        a_lancer.push((u.numero, ((u.genre, classe), m.pos, but)));
    }
    if attendu > ATTENTE_LONGUE {
        warn!("itinéraires : le tick {} a attendu {} ms ({attendus} calculs repris)", tick.0, attendu.as_millis());
    }
    let connue = |t: &TileId| actives.0.contains_key(t) || lus.connu(*t);
    let mut places = lus.places();
    en_lecture.0.servir(tick.0, non_lus, |&but| {
        let nouvelles = autour(but).filter(|t| !connue(t) && !a_lire.contains(t)).count();
        let place = nouvelles <= places;
        if place {
            places -= nouvelles;
            a_lire.extend(autour(but));
        }
        place
    });
    lire.write_batch(a_lire.into_iter().filter(|t| !actives.0.contains_key(t)).map(LireTile));
    if a_lancer.is_empty() {
        attente.0 = Attente::default();
        return;
    }
    let monde = monde();
    let mut cout: u32 = en_cours.values().map(|c| c.cout).sum();
    let mut lances = 0;
    let servies = attente.0.servir(tick.0, a_lancer, |&(_, depart, but)| {
        lances += 1;
        lances <= MAX_LANCEMENTS && {
            cout += itineraire::cout(&monde.0, depart, but);
            cout <= COUT_EN_COURS
        }
    });
    for (numero, (types, depart, but)) in servies {
        let Some(d) = demande(&catalogue, &routes, &monde, types, depart, but) else { continue };
        en_cours.insert(numero, planifications.lancer(d, tick.0 + DELAI_CHEMIN));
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

/// Un des `arcs` est-il coupé pour la classe d'itinéraire `classe` (B-05) ?
fn passe_par_une_coupure(routes: &Routes, classe: Option<IdItineraire>, arcs: &[u32]) -> bool {
    let (Some(r), Some(classe)) = (routes.0.as_ref(), classe) else { return false };
    arcs.iter().any(|&a| r.poids(classe, a) >= crate::routes::classes::INFINI)
}

/// Distance d'une tile où des cases s'ouvrent, sous laquelle une unité refait son trajet (m).
pub const RAYON_REPLANIFIER: f32 = 2000.0;

/// Cases qui se ferment, par tile.
type Fermees = BTreeMap<TileId, BTreeSet<u32>>;

/// Ce qui, sur le terrain, peut rendre faux un trajet déjà calculé.
#[derive(Debug, Clone, Default)]
struct Changements {
    /// Cases fermées (construction bâtie, gravats, arbres, murs relevés).
    murs: Fermees,
    /// Tiles où une construction a disparu : c'était peut-être un pont.
    disparues: BTreeSet<TileId>,
}

impl Changements {
    fn is_empty(&self) -> bool {
        self.murs.is_empty() && self.disparues.is_empty()
    }

    /// Ajoute les changements d'un tick.
    fn ajouter(&mut self, autres: &Changements) {
        for (t, cases) in &autres.murs {
            self.murs.entry(*t).or_default().extend(cases);
        }
        self.disparues.extend(&autres.disparues);
    }

    /// Le chemin qui part de `depuis` par ces `pas` est-il à refaire ?
    fn genent<'a>(&self, depuis: Pos, mut pas: impl Iterator<Item = &'a Pas> + Clone) -> bool {
        let traverse = !self.murs.is_empty() && traverse(depuis, pas.clone(), &self.murs);
        traverse || (!self.disparues.is_empty() && pas.any(|p| self.disparues.contains(&p.pos.tile)))
    }
}

/// Refait les trajets quand des cases changent. Fermées (construction bâtie, gravats, arbres, murs relevés) : ceux qui
/// y passent, d'où que vienne l'unité ; elle traverserait le mur. Ouvertes (construction disparue, gravats dégagés, pont
/// du génie) : ceux des unités proches, à qui le passage peut servir. Et, d'où qu'elles soient, celles dont le trajet passe
/// par une tile où une construction a disparu : c'était peut-être leur pont. Un calcul en cours ne sait rien de tout cela :
/// il est jugé à sa reprise ([`planifier`]).
pub fn replanifier(
    mut fermees: MessageReader<Bloquer>,
    mut rouvertes: MessageReader<Debloquer>,
    planifications: Res<Planifications>,
    mut unites: Query<(&Mobile, &mut Trajet)>,
) {
    let mut c = Changements { disparues: rouvertes.read().map(|d| d.tile).collect(), ..default() };
    let mut ouvertes = c.disparues.clone();
    for b in fermees.read() {
        if b.par == Fermeture::Pont {
            ouvertes.insert(b.tile);
        } else {
            c.murs.entry(b.tile).or_default().extend(&b.cases);
        }
    }
    if !c.is_empty() {
        let mut en_cours = planifications.en_cours.lock().unwrap_or_else(PoisonError::into_inner);
        en_cours.values_mut().for_each(|e| e.changements.ajouter(&c));
    }
    if ouvertes.is_empty() && c.is_empty() {
        return;
    }
    for (m, mut trajet) in &mut unites {
        if trajet.pour.is_none() {
            continue;
        }
        let proche = |t: &TileId| m.pos.distance(Pos { tile: *t, local: [0.0; 2] }) < RAYON_REPLANIFIER;
        if ouvertes.iter().any(proche) || c.genent(m.pos, trajet.pas.iter()) {
            trajet.pour = None;
        }
    }
}

/// Le chemin qui part de `depuis` par ces `pas` traverse une des cases `murs`.
fn traverse<'a>(depuis: Pos, pas: impl Iterator<Item = &'a Pas> + Clone, murs: &Fermees) -> bool {
    let entre = |x: i32, a: i32, b: i32| (a.min(b)..=a.max(b)).contains(&x);
    let points = pas.map(|p| p.pos);
    std::iter::once(depuis).chain(points.clone()).zip(points).any(|(a, b)| {
        // Presque tous les segments d'un long trajet sont loin des murs.
        if !murs.keys().any(|t| entre(t.ix, a.tile.ix, b.tile.ix) && entre(t.iy, a.tile.iy, b.tile.iy)) {
            return false;
        }
        let v = a.vector_to(b);
        let n = (a.distance(b) / (CASE / 2.0)).ceil().max(1.0) as usize;
        (0..=n).any(|s| {
            let f = s as f32 / n as f32;
            let (t, k) = rang(case_globale(a.offset([v[0] * f, v[1] * f])));
            murs.get(&t).is_some_and(|m| m.contains(&(k as u32)))
        })
    })
}

/// Le réseau routier a été coupé (B-05) : les unités dont le trajet emprunte une arête que la
/// bascule vient de couper pour leur classe le refont ; elles attendent sur place le nouveau,
/// comme après une construction bâtie. Les arêtes déjà coupées avant ne sont pas relues : aucun
/// trajet n'y passe (la recherche les évite, et cette vérification suit chaque bascule).
pub fn replanifier_coupures(
    mut lus: MessageReader<ReseauModifie>,
    (catalogue, attelages): (Res<Catalogue>, Res<Attelages>),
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
        let Some(IdItineraire(k)) = attelages.itineraire(&catalogue, u) else { return };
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

/// Demande d'itinéraire d'une unité de type `genre`, de `depart` à `but`, par la classe d'itinéraire
/// `classe` : la sienne, ou celle de ce qu'elle remorque ; dans le monde du lancement (grille, ponts du
/// génie).
fn demande(
    catalogue: &Catalogue,
    routes: &Routes,
    (grille, ponts): &(Grille, Arc<Vec<[Pos; 2]>>),
    (genre, classe): (beta1_common::catalogue::IdUnite, Option<IdItineraire>),
    depart: Pos,
    but: Pos,
) -> Option<Demande> {
    let t = catalogue.unite(genre)?;
    Some(Demande {
        grille: grille.clone(),
        reseau: routes.0.clone(),
        ponts: ponts.clone(),
        classe: classe?,
        vitesse: t.vitesse_marche,
        // Véhicule : sa vitesse maximale sur la route ; à pied, on marche aussi sur la route.
        vitesse_route: if t.vehicule.is_some() { t.vitesse_course } else { t.vitesse_marche },
        depart,
        but,
    })
}

crate::etat::format::sauver_newtype!(EnAttente, EnLecture);
crate::etat::format::sauver_struct!(Trajet {
    pour,
    pas,
    arrivee,
    echec,
    reste,
    detour_apres,
    ecart,
    serre,
    version,
    arcs
});

#[cfg(test)]
mod tests {
    use bevy::ecs::message::Messages;
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::tiles::Rouverture;
    use crate::tiles::terrain::Obstacle;

    /// Une unité en `de` (m, depuis le centre de la tile (0, 0)), qui va par ces points, garde-t-elle son trajet après un
    /// `change`ment du terrain ?
    fn garde(de: [f32; 2], par: &[[f32; 2]], change: impl Fn(&mut World)) -> bool {
        let p = |v: [f32; 2]| Pos { tile: TileId { ix: 0, iy: 0 }, local: [0.0; 2] }.offset(v);
        let pas: Vec<Pas> = par.iter().map(|v| Pas { pos: p(*v), vitesse: 1.0, revetu: false }).collect();
        let but = pas[pas.len() - 1].pos;
        let mut w = World::new();
        w.init_resource::<Messages<Bloquer>>();
        w.init_resource::<Messages<Debloquer>>();
        w.init_resource::<Planifications>();
        let mobile = Mobile { pos: p(de), cap: 0.0, vitesse: [0.0; 2] };
        let e = w.spawn((mobile, Trajet::nouveau(but, Some(pas)))).id();
        change(&mut w);
        w.run_system_once(replanifier).unwrap();
        w.get::<Trajet>(e).unwrap().pour.is_some()
    }

    #[test]
    fn un_mur_fait_refaire_les_trajets_qui_le_traversent() {
        // Un mur de 20 m, nord-sud, à 5 km à l'est : x de 5 000 à 5 002 m.
        let tile = TileId { ix: 5, iy: 0 };
        let cases: Vec<u32> = (240..250).map(|j| j * 500 + 250).collect();
        let obstacle = Obstacle { vue: true, hauteur: 250, cout: 10, allure: 0, porte: false };
        let fermer = |par| {
            let cases = cases.clone();
            move |w: &mut World| {
                w.write_message(Bloquer { tile, cases: cases.clone(), par });
            }
        };
        let mur = || fermer(Fermeture::Construction(obstacle));
        assert!(!garde([0.0, 0.0], &[[4_000.0, -10.0], [6_000.0, -10.0]], mur()), "de loin aussi");
        assert!(garde([0.0, 0.0], &[[4_000.0, 10.0], [6_000.0, 10.0]], mur()), "à côté du mur");
        assert!(garde([5_010.0, -10.0], &[[6_000.0, -10.0]], mur()), "déjà passée");
        assert!(garde([5_010.0, 5.0], &[[5_010.0, 100.0]], fermer(Fermeture::Murs)), "tout près, sans y passer");
        // Un pont ouvre un passage : seules les unités proches y gagnent.
        assert!(!garde([4_000.0, 0.0], &[[4_000.0, 100.0]], fermer(Fermeture::Pont)));
        assert!(garde([0.0, 0.0], &[[100.0, 0.0]], fermer(Fermeture::Pont)));
    }

    #[test]
    fn une_construction_disparue_fait_refaire_les_trajets_de_sa_tile() {
        let tile = TileId { ix: 5, iy: 0 };
        let ouvrir = |w: &mut World| {
            w.write_message(Debloquer { tile, cases: vec![3], de: Rouverture::Constructions });
        };
        assert!(!garde([0.0, 0.0], &[[4_900.0, 0.0], [9_000.0, 0.0]], ouvrir), "c'était peut-être son pont");
        assert!(!garde([4_000.0, 0.0], &[[4_000.0, 100.0]], ouvrir), "elle est proche");
        assert!(garde([0.0, 0.0], &[[100.0, 0.0]], ouvrir));
    }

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
