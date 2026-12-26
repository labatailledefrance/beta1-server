//! Itinéraires des unités que chaque client suit ([`ClientMessage::Suivre`]).
//!
//! À chaque état, la simulation publie dans l'instantané l'itinéraire de chaque
//! unité au sol : son état ([`EtatItineraire`]) et, s'il est prêt, ses pas
//! simplifiés ([`simplifier`]), recalculés seulement quand le [`Trajet`] change
//! de version (nouvel itinéraire, détour). Le thread de chaque client n'envoie
//! que ce qui a changé pour les unités qu'il suit, à partir du prochain pas,
//! dans le budget du protocole ; le client retire lui-même les pas franchis
//! ensuite. La suite d'un parcours (les points de passage d'après) vient avec, et la renvoie
//! aussi quand elle change. Comme un `watch` sur quelques clés : on reçoit l'état complet de la
//! clé quand on s'abonne, puis chaque nouvelle version.
//!
//! [`ClientMessage::Suivre`]: beta1_common::protocol::ClientMessage::Suivre

use std::collections::BTreeMap;
use std::sync::Arc;

use beta1_common::geo::Pos;
use beta1_common::protocol::{
    EtatItineraire, ItineraireVue, MAX_ECART_ITINERAIRE, MAX_POINTS_ITINERAIRE, MAX_POINTS_PARCOURS, MAX_SUIVIES,
    Parcours, PointItineraire, ServerMessage,
};

use crate::commandement::parcours::Suites;
use crate::routes::itineraire::Pas;
use crate::unites::Trajet;

/// Écart toléré entre l'itinéraire simplifié et les pas (m).
pub const TOLERANCE: f32 = 2.0;
/// Longueur au plus d'un segment envoyé (m), sous [`MAX_ECART_ITINERAIRE`].
const SEGMENT_MAX: f32 = (MAX_ECART_ITINERAIRE / 10) as f32 * 0.9;
/// En-tête d'un message : type, tick, nombre d'itinéraires.
const ENTETE: usize = 1 + 8 + 1;
/// Octets au plus d'un point : deux écarts (3 octets chacun sous [`MAX_ECART_ITINERAIRE`]) et la vitesse.
const POINT_MAX: usize = 7;
/// Octets au plus d'un itinéraire en plus de [`POINT_MAX`] par point : écart de numéro (5),
/// état (1), nombre de points (2), le premier point, absolu (deux fois 10 au lieu de 3), et la
/// suite du parcours (un octet, puis 12 par point).
const ITINERAIRE_MAX: usize = 5 + 1 + 2 + 2 * (10 - 3) + 1 + 12 * (MAX_POINTS_PARCOURS - 1);

/// Itinéraire d'une unité dans l'instantané.
#[derive(Debug, Clone, PartialEq)]
pub struct ItineraireInst {
    /// État.
    pub etat: EtatItineraire,
    /// Version du trajet (change à chaque nouvel itinéraire ou détour).
    pub version: u32,
    /// Points simplifiés de toute la version, avec l'indice du pas dont chacun vient ;
    /// vide hors de [`EtatItineraire::Pret`].
    pub points: Points,
    /// Pas déjà franchis dans cette version : les points d'indice inférieur sont derrière l'unité.
    pub franchis: u32,
}

impl ItineraireInst {
    /// Ce que le client doit voir : les points encore devant l'unité.
    fn vue(&self, numero: u32, suite: Parcours) -> ItineraireVue {
        let mut points: Vec<PointItineraire> =
            self.points.iter().filter(|(k, _)| *k >= self.franchis).map(|(_, p)| *p).collect();
        let etat = if self.etat == EtatItineraire::Pret && points.is_empty() {
            // Tous les points derrière : il ne reste que le dernier, l'arrivée.
            match self.points.last() {
                Some((_, p)) => {
                    points.push(*p);
                    EtatItineraire::Pret
                }
                None => EtatItineraire::Aucun,
            }
        } else {
            self.etat
        };
        ItineraireVue { numero, etat, points, suite }
    }
}

/// Itinéraires de l'instantané, par numéro d'unité ; une unité absente n'en a pas.
pub type Itineraires = BTreeMap<u32, ItineraireInst>;

/// Itinéraires simplifiés gardés d'un état à l'autre par la simulation.
#[derive(Debug, Default)]
pub struct Cache(BTreeMap<u32, (u32, Points, u32)>);

/// Points simplifiés d'une version, avec l'indice du pas dont chacun vient.
pub type Points = Arc<Vec<(u32, PointItineraire)>>;

impl Cache {
    /// Itinéraire de l'unité `numero` qui veut aller à `but` avec ce `trajet`.
    pub fn itineraire(&mut self, numero: u32, but: Option<Pos>, trajet: &Trajet) -> ItineraireInst {
        let vide = || Arc::new(Vec::new());
        let etat = match but {
            None => EtatItineraire::Aucun,
            Some(b) if trajet.pour != Some(b) => EtatItineraire::Calcul,
            Some(_) if trajet.echec => EtatItineraire::Echec,
            Some(_) if trajet.pas.is_empty() && trajet.arrivee.is_none() => EtatItineraire::Aucun,
            Some(_) => EtatItineraire::Pret,
        };
        if etat != EtatItineraire::Pret {
            self.0.remove(&numero);
            return ItineraireInst { etat, version: trajet.version, points: vide(), franchis: 0 };
        }
        let total = trajet.pas.len() as u32;
        let a_jour = self.0.get(&numero).is_some_and(|e| e.0 == trajet.version && total <= e.2);
        if !a_jour {
            let pas: Vec<Pas> = match (trajet.pas.is_empty(), trajet.arrivee) {
                (true, Some(a)) => vec![Pas { pos: a, vitesse: 0.0, revetu: false }],
                _ => trajet.pas.iter().copied().collect(),
            };
            let n = pas.len() as u32;
            self.0.insert(numero, (trajet.version, Arc::new(simplifier(&pas, MAX_POINTS_ITINERAIRE)), n));
        }
        let Some(entree) = self.0.get(&numero) else {
            return ItineraireInst {
                etat: EtatItineraire::Aucun,
                version: trajet.version,
                points: vide(),
                franchis: 0,
            };
        };
        // Pas franchis depuis la version : ceux qui manquent en tête.
        let franchis = entree.2 - total.min(entree.2);
        ItineraireInst { etat, version: trajet.version, points: entree.1.clone(), franchis }
    }

    /// Oublie les unités et les navires absents de `vivantes`.
    pub fn garder(&mut self, vivantes: &Itineraires) {
        self.0.retain(|n, _| vivantes.contains_key(n));
    }

    /// Oublie l'unité ou le navire `numero`, qui n'est plus dans la vue.
    pub fn oublier(&mut self, numero: u32) {
        self.0.remove(&numero);
    }
}

/// Pas simplifiés (Douglas-Peucker à [`TOLERANCE`], sans fusionner deux segments de vitesses
/// différentes), `max` au plus, au moins deux (tolérance doublée jusqu'à tenir), avec
/// l'indice du pas d'origine ; les segments trop longs pour le protocole sont coupés.
pub fn simplifier(pas: &[Pas], max: usize) -> Vec<(u32, PointItineraire)> {
    let Some(dernier) = pas.len().checked_sub(1) else { return Vec::new() };
    let mut tol = TOLERANCE;
    loop {
        let mut garde = vec![false; pas.len()];
        garde[0] = true;
        garde[dernier] = true;
        // Un pas suivi d'un segment d'une autre vitesse reste.
        for k in 0..dernier {
            if pas[k].vitesse != pas[k + 1].vitesse {
                garde[k] = true;
            }
        }
        let bornes: Vec<usize> = (0..pas.len()).filter(|&k| garde[k]).collect();
        for w in bornes.windows(2) {
            douglas_peucker(pas, w[0], w[1], tol, &mut garde);
        }
        let mut points = Vec::new();
        let mut prec: Option<Pos> = None;
        for (k, p) in pas.iter().enumerate().filter(|(k, _)| garde[*k]) {
            // Segment trop long : coupé en morceaux égaux.
            if let Some(a) = prec {
                let d = a.distance(p.pos);
                let morceaux = (d / SEGMENT_MAX).ceil() as usize;
                let v = a.vector_to(p.pos);
                for m in 1..morceaux {
                    let t = m as f32 / morceaux as f32;
                    points.push((k as u32, PointItineraire::new(a.offset([v[0] * t, v[1] * t]), p.vitesse)));
                }
            }
            points.push((k as u32, PointItineraire::new(p.pos, p.vitesse)));
            prec = Some(p.pos);
        }
        if points.len() <= max {
            return points;
        }
        if tol > 1.0e6 {
            // Trop de changements de vitesse : on garde le début et l'arrivée.
            let fin = points[points.len() - 1];
            points.truncate(max - 1);
            points.push(fin);
            return points;
        }
        tol *= 2.0;
    }
}

/// Garde les pas de `]a, b[` à plus de `tol` du segment déjà retenu (pile explicite).
fn douglas_peucker(pas: &[Pas], a: usize, b: usize, tol: f32, garde: &mut [bool]) {
    let mut pile = vec![(a, b)];
    while let Some((a, b)) = pile.pop() {
        if b <= a + 1 {
            continue;
        }
        let o = pas[a].pos;
        let ab = o.vector_to(pas[b].pos);
        let l2 = ab[0] * ab[0] + ab[1] * ab[1];
        let (mut loin, mut dmax) = (a, tol);
        for (k, p) in pas.iter().enumerate().take(b).skip(a + 1) {
            let v = o.vector_to(p.pos);
            let d = if l2 > 0.0 {
                let t = ((v[0] * ab[0] + v[1] * ab[1]) / l2).clamp(0.0, 1.0);
                ((v[0] - t * ab[0]).powi(2) + (v[1] - t * ab[1]).powi(2)).sqrt()
            } else {
                (v[0] * v[0] + v[1] * v[1]).sqrt()
            };
            if d > dmax {
                (loin, dmax) = (k, d);
            }
        }
        if loin != a {
            garde[loin] = true;
            pile.push((a, loin));
            pile.push((loin, b));
        }
    }
}

/// Ce qu'un client suit et ce qu'il a reçu.
#[derive(Debug, Default)]
pub struct SuiviItineraires {
    /// Unités suivies, croissantes.
    suivies: Vec<u32>,
    /// Unité → (état, version, suite) envoyés.
    envoyes: BTreeMap<u32, (EtatItineraire, u32, Parcours)>,
}

impl SuiviItineraires {
    /// Nouvelle liste d'unités suivies ([`MAX_SUIVIES`] au plus) : celles qui la rejoignent
    /// seront envoyées en entier.
    pub fn suivre(&mut self, unites: Vec<u32>) {
        let mut unites = unites;
        unites.truncate(MAX_SUIVIES);
        self.envoyes.retain(|n, _| unites.binary_search(n).is_ok());
        self.suivies = unites;
    }

    /// Unités suivies, croissantes.
    pub fn suivies(&self) -> &[u32] {
        &self.suivies
    }

    /// Itinéraires qui ont changé pour les unités suivies ; `None` si rien n'a changé.
    pub fn maj(&mut self, tick: u64, itineraires: &Itineraires, suites: &Suites) -> Option<ServerMessage> {
        let absent =
            ItineraireInst { etat: EtatItineraire::Aucun, version: 0, points: Arc::new(Vec::new()), franchis: 0 };
        let mut taille = ENTETE;
        let mut liste = Vec::new();
        for &n in &self.suivies {
            let it = itineraires.get(&n).unwrap_or(&absent);
            let suite = suites.0.get(&n).map(|s| Parcours::clone(s)).unwrap_or_default();
            let cle = (it.etat, it.version, suite.clone());
            if self.envoyes.get(&n) == Some(&cle) {
                continue;
            }
            let vue = it.vue(n, suite);
            let t = ITINERAIRE_MAX + vue.points.len() * POINT_MAX;
            // Le premier passe toujours (il tient seul dans un message) ; les autres attendent l'état suivant.
            if !liste.is_empty() && taille + t > super::budgets::budgets().itineraires {
                break;
            }
            taille += t;
            self.envoyes.insert(n, cle);
            liste.push(vue);
        }
        (!liste.is_empty()).then_some(ServerMessage::Itineraires { tick, itineraires: liste })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;
    use std::collections::VecDeque;

    const ICI: Pos = Pos { tile: TileId { ix: 145, iy: 6838 }, local: [0.0, 0.0] };

    fn pas(points: &[([f32; 2], f32)]) -> Vec<Pas> {
        points.iter().map(|&(d, vitesse)| Pas { pos: ICI.offset(d), vitesse, revetu: true }).collect()
    }

    #[test]
    fn simplifie_sans_melanger_les_vitesses() {
        // Ligne droite à pied tous les 2 m, puis route à 20 m/s, puis à pied.
        let mut l: Vec<([f32; 2], f32)> = (0..100).map(|k| ([k as f32 * 2.0, 0.3 * (k % 2) as f32], 1.5)).collect();
        l.extend((1..50).map(|k| ([198.0 + k as f32 * 10.0, k as f32 * 10.0], 20.0)));
        l.push(([700.0, 490.0], 1.5));
        let s = simplifier(&pas(&l), MAX_POINTS_ITINERAIRE);
        let indices: Vec<u32> = s.iter().map(|(k, _)| *k).collect();
        assert_eq!(indices, vec![0, 99, 148, 149], "{indices:?}");
        assert_eq!(s[2].1.vitesse_ms(), 20.0);
        assert_eq!(s[3].1.vitesse_ms(), 1.5);
        // Écart toléré : un coude de 5 m reste.
        let s = simplifier(&pas(&[([0.0, 0.0], 1.0), ([50.0, 5.0], 1.0), ([100.0, 0.0], 1.0)]), 9);
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn borne_et_segments_coupes() {
        // Zigzag de 6 000 pas : tolérance doublée jusqu'à tenir.
        let l: Vec<([f32; 2], f32)> = (0..6000).map(|k| ([k as f32 * 5.0, 30.0 * (k % 2) as f32], 1.0)).collect();
        let s = simplifier(&pas(&l), MAX_POINTS_ITINERAIRE);
        assert!(s.len() <= MAX_POINTS_ITINERAIRE && s.len() >= 2);
        // 250 km d'un seul segment : coupé sous 100 km.
        let s = simplifier(&pas(&[([0.0, 0.0], 25.0), ([250_000.0, 0.0], 25.0)]), MAX_POINTS_ITINERAIRE);
        assert_eq!(s.len(), 4);
        let m = ServerMessage::Itineraires {
            tick: 1,
            itineraires: vec![ItineraireVue {
                numero: 1,
                etat: EtatItineraire::Pret,
                points: s.iter().map(|(_, p)| *p).collect(),
                suite: Parcours::default(),
            }],
        };
        assert!(ServerMessage::decode(&m.encode()).is_ok());
    }

    #[test]
    fn envoi_par_version_et_points_restants() {
        let but = ICI.offset([100.0, 0.0]);
        let l: Vec<([f32; 2], f32)> = vec![([0.0, 50.0], 1.5), ([50.0, 50.0], 1.5), ([100.0, 0.0], 1.5)];
        let mut trajet = Trajet::nouveau(but, Some(pas(&l)));
        trajet.version = 3;
        let mut cache = Cache::default();
        let mut c = SuiviItineraires::default();
        let inst = |cache: &mut Cache, b: Option<Pos>, t: &Trajet| -> Itineraires {
            let mut m = Itineraires::new();
            m.insert(7, cache.itineraire(7, b, t));
            m
        };
        let seul = Suites::default();
        assert_eq!(c.maj(1, &inst(&mut cache, Some(but), &trajet), &seul), None, "rien de suivi");
        c.suivre(vec![7, 9]);
        let Some(ServerMessage::Itineraires { itineraires, .. }) =
            c.maj(2, &inst(&mut cache, Some(but), &trajet), &seul)
        else {
            panic!("itinéraires attendus")
        };
        assert_eq!(itineraires.len(), 2);
        assert_eq!((itineraires[0].etat, itineraires[0].points.len()), (EtatItineraire::Pret, 3));
        assert_eq!((itineraires[1].numero, itineraires[1].etat), (9, EtatItineraire::Aucun));
        // Un pas franchi : rien à envoyer ; un nouveau client reçoit les points restants.
        trajet.franchir();
        let i = inst(&mut cache, Some(but), &trajet);
        assert_eq!(c.maj(3, &i, &seul), None);
        let mut d = SuiviItineraires::default();
        d.suivre(vec![7]);
        let Some(ServerMessage::Itineraires { itineraires, .. }) = d.maj(3, &i, &seul) else { panic!("attendu") };
        assert_eq!(itineraires[0].points.len(), 2);
        assert_eq!(itineraires[0].suite, Parcours::default());
        // La suite d'un parcours : envoyée avec l'itinéraire, une fois.
        let suite = Parcours { points: vec![but, ICI], boucle: true };
        let suites = Suites(Arc::new([(7, Arc::new(suite.clone()))].into()));
        let Some(ServerMessage::Itineraires { itineraires, .. }) = d.maj(3, &i, &suites) else { panic!("attendu") };
        assert_eq!(itineraires[0].suite, suite);
        assert_eq!(d.maj(3, &i, &suites), None);
        // Détour : nouvelle version, renvoyée.
        trajet.pas = VecDeque::from(pas(&l[1..]));
        trajet.version = 4;
        assert!(c.maj(4, &inst(&mut cache, Some(but), &trajet), &seul).is_some());
        // Nouveau but : en calcul.
        let Some(ServerMessage::Itineraires { itineraires, .. }) =
            c.maj(5, &inst(&mut cache, Some(ICI.offset([0.0, 900.0])), &trajet), &seul)
        else {
            panic!("attendu")
        };
        assert_eq!(itineraires[0].etat, EtatItineraire::Calcul);
        // Plus suivie puis suivie de nouveau : renvoyée.
        c.suivre(vec![9]);
        c.suivre(vec![7, 9]);
        assert!(c.maj(6, &inst(&mut cache, Some(ICI.offset([0.0, 900.0])), &trajet), &seul).is_some());
    }

    #[test]
    fn budget_tenu() {
        let l: Vec<([f32; 2], f32)> = (0..2000).map(|k| ([k as f32 * 50.0, 30.0 * (k % 2) as f32], 1.0)).collect();
        let but = ICI.offset(l[1999].0);
        let trajet = Trajet::nouveau(but, Some(pas(&l)));
        let mut cache = Cache::default();
        let i: Itineraires = (0..32).map(|n| (n, cache.itineraire(n, Some(but), &trajet))).collect();
        let mut c = SuiviItineraires::default();
        c.suivre((0..32).collect());
        let mut recus = 0;
        // Tous sur le plus long parcours : au pire.
        let suite = Arc::new(Parcours { points: vec![but; MAX_POINTS_PARCOURS - 1], boucle: true });
        let suites = Suites(Arc::new((0..32).map(|n| (n, suite.clone())).collect()));
        while let Some(m) = c.maj(1, &i, &suites) {
            assert!(m.encode().len() <= super::super::budgets::budgets().itineraires);
            let ServerMessage::Itineraires { itineraires, .. } = m else { panic!("attendu") };
            recus += itineraires.len();
        }
        assert_eq!(recus, 32);
    }
}
