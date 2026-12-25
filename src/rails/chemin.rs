//! Itinéraire d'un train (D-03) : le joueur choisit la gare, le réseau donne les voies.
//!
//! Un train ne tourne pas : il suit les aiguillages dans leur sens, et peut **rebrousser chemin** sur une voie assez
//! longue pour lui. À l'arrêt, il part dans l'un ou l'autre sens.
//!
//! La recherche (A*, sur les voies prises dans un sens) passe aussi par les voies coupées et les régions sans
//! courant, à un prix qui les laisse en dernier recours : un chemin qui en a dit **ce qui manque**
//! ([`Obstacle`]), sans autre recherche. Le réseau du pays a quelques dizaines de milliers de voies : une recherche
//! tient dans un tick.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use beta1_common::geo::Pos;

use super::{Convoi, Halte, Passage, Reseau, VoiesCoupees};

/// Un train s'arrête à cette distance d'un aiguillage qu'il doit dégager, ou d'une coupure (m).
const MARGE: f32 = 5.0;
/// Prix d'une voie de service, contre 1 pour les autres : un train ne traverse un triage que s'il le faut.
const SERVICE: u64 = 3;
/// Prix d'un demi-tour, en décimètres de voie : 5 km.
const DEMI_TOUR: u64 = 50_000;
/// Prix d'une voie sans courant, puis d'une voie coupée : plus que tout détour.
const SANS_COURANT: u64 = 100_000_000;
const COUPEE: u64 = 100_000_000_000_000;
/// Clé de l'arrivée dans la file.
const ARRIVEE: usize = usize::MAX;

/// Ce qui empêche un train de passer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obstacle {
    /// La région n'a pas de courant.
    Courant,
    /// La voie est coupée.
    Coupure,
}

/// Un bout d'itinéraire sans demi-tour.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Etape {
    /// Il commence par repartir dans l'autre sens.
    pub demi_tour: bool,
    /// Voies à prendre après celles que le train couvre.
    pub suite: Vec<Passage>,
    /// Où sa tête s'arrête, sur la dernière (m depuis son début).
    pub arret: f32,
}

crate::etat::format::sauver_struct!(Etape { demi_tour, suite, arret });

/// Un itinéraire.
#[derive(Debug, Clone, PartialEq)]
pub struct Chemin {
    /// Ses étapes, dans l'ordre.
    pub etapes: Vec<Etape>,
    /// Le premier obstacle qu'il rencontre : on ne peut pas encore le suivre.
    pub obstacle: Option<Obstacle>,
}

/// L'état des voies à un tick.
pub struct Voies<'a> {
    /// Le réseau.
    pub reseau: &'a Reseau,
    /// Ses coupures.
    pub coupees: &'a VoiesCoupees,
    /// Les sources ([`Reseau::sources`]) qui donnent du courant.
    pub courant: Vec<bool>,
}

impl Voies<'_> {
    /// Ce qui empêche de passer de `de` à `a` m du début de `p`.
    pub fn obstacle(&self, p: Passage, de: f32, a: f32) -> Option<Obstacle> {
        let dedans = |avance: f32| {
            let d = self.reseau.le_long(p, avance);
            d > de && d < a + MARGE
        };
        if self.coupees.sur(p.voie).iter().any(|c| dedans(c.avance)) {
            return Some(Obstacle::Coupure);
        }
        let alimentee = self.courant.get(self.reseau.source(p.voie)).copied().unwrap_or(false);
        (!alimentee).then_some(Obstacle::Courant)
    }

    /// Une voie se traverse d'un bout à l'autre.
    pub fn libre(&self, p: Passage) -> bool {
        self.obstacle(p, 0.0, self.reseau.longueur(p.voie)).is_none()
    }

    /// Prix du trajet de `de` à `a` m du début de `p`, en décimètres de voie.
    fn prix(&self, p: Passage, de: f32, a: f32) -> u64 {
        let service = if self.reseau.de_service(p.voie) { SERVICE } else { 1 };
        let obstacle = match self.obstacle(p, de, a) {
            None => 0,
            Some(Obstacle::Courant) => SANS_COURANT,
            Some(Obstacle::Coupure) => COUPEE,
        };
        ((a - de).max(0.0) * 10.0) as u64 * service + obstacle
    }
}

/// D'où l'on vient à une voie prise dans un sens.
#[derive(Debug, Clone, Copy)]
enum Origine {
    /// Le train y est, ou y sera en repartant dans l'autre sens.
    Depart { demi_tour: bool },
    /// De la voie d'avant.
    Suite(Passage),
    /// D'un demi-tour sur cette même voie, où l'on est entré par celle-ci.
    DemiTour(Passage),
}

/// Rang d'un passage dans les tables de la recherche.
fn rang(p: Passage) -> usize {
    p.voie as usize * 2 + usize::from(p.vers)
}

fn passage(rang: usize) -> Passage {
    Passage { voie: (rang / 2) as u32, vers: rang % 2 == 1 }
}

/// La recherche en cours : ce que coûte d'arriver au bout de chaque voie, et par où.
struct Recherche<'a, 'b> {
    voies: &'a Voies<'b>,
    but: Pos,
    couts: Vec<u64>,
    origines: Vec<Origine>,
    file: BinaryHeap<Reverse<(u64, u64, usize)>>,
    /// Prix de l'arrivée, sa voie, et d'où on y vient.
    arrivee: Option<(u64, Passage, Origine)>,
}

impl Recherche<'_, '_> {
    /// On peut être au bout de `p` pour `prix`.
    fn atteindre(&mut self, p: Passage, prix: u64, origine: Origine) {
        let k = rang(p);
        if prix >= self.couts[k] {
            return;
        }
        (self.couts[k], self.origines[k]) = (prix, origine);
        let (bout, _) = self.voies.reseau.point(p, self.voies.reseau.longueur(p.voie));
        // Jamais plus que le reste du trajet : arrondi compris.
        let reste = (bout.distance(self.but) * 9.9) as u64;
        self.file.push(Reverse((prix + reste, prix, k)));
    }

    /// On peut être à la gare pour `prix`, par la voie `p`.
    fn arriver(&mut self, p: Passage, prix: u64, origine: Origine) {
        if self.arrivee.is_none_or(|(x, ..)| prix < x) {
            self.arrivee = Some((prix, p, origine));
            self.file.push(Reverse((prix, prix, ARRIVEE)));
        }
    }
}

/// Le chemin le moins cher d'un train de `longueur` m, à l'arrêt en `depart`, jusqu'à la halte `but`, son milieu
/// devant elle ; `None` : aucune voie n'y mène.
pub fn chercher(voies: &Voies, depart: &Convoi, longueur: f32, but: Halte) -> Option<Chemin> {
    let r = voies.reseau;
    let n = 2 * r.voies();
    let mut x = Recherche {
        voies,
        but: r.point(Passage { voie: but.voie, vers: true }, but.avance).0,
        couts: vec![u64::MAX; n],
        origines: vec![Origine::Depart { demi_tour: false }; n],
        file: BinaryHeap::new(),
        arrivee: None,
    };
    for (demi_tour, c) in [(false, r.resserrer(depart.clone(), longueur)), (true, r.retourner(depart, longueur))] {
        let Some((&p, avant)) = c.parcours.split_last() else { continue };
        let tete = c.tete - avant.iter().map(|p| r.longueur(p.voie)).sum::<f32>();
        let origine = Origine::Depart { demi_tour };
        let quai = r.le_long(p, but.avance);
        if p.voie == but.voie && quai + longueur / 2.0 >= tete {
            x.arriver(p, voies.prix(p, tete, quai), origine);
        }
        x.atteindre(p, voies.prix(p, tete, r.longueur(p.voie)), origine);
    }
    while let Some(Reverse((_, prix, k))) = x.file.pop() {
        if k == ARRIVEE {
            break;
        }
        if prix > x.couts[k] {
            continue;
        }
        let ici = passage(k);
        for p in r.suites(ici) {
            let l = r.longueur(p.voie);
            if p.voie == but.voie {
                x.arriver(p, prix + voies.prix(p, 0.0, r.le_long(p, but.avance)), Origine::Suite(ici));
            }
            x.atteindre(p, prix + voies.prix(p, 0.0, l), Origine::Suite(ici));
            let degage = longueur + MARGE;
            if l >= degage {
                x.atteindre(p.retour(), prix + voies.prix(p, 0.0, degage) + DEMI_TOUR, Origine::DemiTour(ici));
            }
        }
    }
    let (_, p, origine) = x.arrivee?;
    Some(reconstruire(&x, depart, longueur, but, (p, origine)))
}

/// Les étapes du chemin trouvé, depuis son arrivée.
fn reconstruire(
    x: &Recherche,
    depart: &Convoi,
    longueur: f32,
    but: Halte,
    (dernier, mut origine): (Passage, Origine),
) -> Chemin {
    let (voies, r) = (x.voies, x.voies.reseau);
    // Il est déjà sur la voie de la gare.
    let direct = matches!(origine, Origine::Depart { .. });
    // À rebours : chaque voie, et si l'on y a fait demi-tour.
    let mut a_rebours: Vec<(Passage, bool)> = Vec::new();
    let demi_tour = loop {
        let p = match origine {
            Origine::Depart { demi_tour } => break demi_tour,
            Origine::Suite(p) | Origine::DemiTour(p) => p,
        };
        // La voie où le train est déjà n'est pas une suite.
        origine = x.origines[rang(p)];
        if !matches!(origine, Origine::Depart { .. }) {
            a_rebours.push((p, matches!(origine, Origine::DemiTour(_))));
        }
    };
    let couvertes = if demi_tour { r.retourner(depart, longueur) } else { r.resserrer(depart.clone(), longueur) };
    let mut etape = Etape { demi_tour, ..Etape::default() };
    let mut etapes = Vec::new();
    let mut obstacle = None;
    let total = |v: &[Passage]| v.iter().map(|p| r.longueur(p.voie)).sum::<f32>();
    let (tete, courante) = match couvertes.parcours.split_last() {
        Some((&p, avant)) => (couvertes.tete - total(avant), p),
        None => (0.0, dernier),
    };
    let quai = r.le_long(dernier, but.avance);
    if !direct {
        obstacle = voies.obstacle(courante, tete, r.longueur(courante.voie));
    }
    for (p, demi_tour) in a_rebours.into_iter().rev() {
        if demi_tour {
            // Entré par l'autre bout de la voie, il s'arrête dès que sa queue a dégagé l'aiguillage.
            let entree = p.retour();
            let arret = longueur + MARGE;
            obstacle = obstacle.or(voies.obstacle(entree, 0.0, arret));
            etape.suite.push(entree);
            etapes.push(Etape { arret, ..std::mem::take(&mut etape) });
            etape.demi_tour = true;
        } else {
            obstacle = obstacle.or(voies.obstacle(p, 0.0, r.longueur(p.voie)));
            etape.suite.push(p);
        }
    }
    let debut = if direct { tete } else { 0.0 };
    obstacle = obstacle.or(voies.obstacle(dernier, debut, quai));
    if !direct {
        etape.suite.push(dernier);
    }
    etape.arret = quai.max(debut);
    // Son milieu devant la gare, si rien ne l'en empêche ; à un terminus, sa tête va au bout.
    let (l, voulu) = (r.longueur(dernier.voie), quai + longueur / 2.0);
    if voies.obstacle(dernier, etape.arret, voulu.min(l)).is_none() {
        etape.arret = voulu.min(l).max(etape.arret);
        let mut parcours = vec![dernier];
        let gagne = r.prolonger(&mut parcours, voulu - l, |p| voies.libre(p));
        if let Some(bout) = parcours.last().filter(|_| parcours.len() > 1) {
            let avant = gagne - r.longueur(bout.voie);
            etape.arret = (voulu - l - avant).min(r.longueur(bout.voie));
            etape.suite.extend(&parcours[1..]);
        }
    }
    etapes.push(etape);
    Chemin { etapes, obstacle }
}
