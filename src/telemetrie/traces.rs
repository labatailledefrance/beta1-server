//! Traces des ticks lents (H-08, étape 3) : un tick qui dépasse son budget part en trace, avec ses phases et, dans
//! chacune, ce qui a pris du temps : l'attente d'une tâche de fond et, au profilage ([`crate::profilage`]), chaque
//! système. Un tick ordinaire n'en laisse pas : on ne garde que les requêtes lentes, comme le journal des requêtes
//! lentes d'une base de données.
//!
//! Le tri se fait ici, le tick fini, plutôt que dans le collecteur : rien ne part pour les ticks qu'on jetterait.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use opentelemetry::trace::{TraceContextExt, Tracer};
use opentelemetry::{Context, KeyValue, global};

use super::nom_phase;
use crate::app::{Phase, tick_duration};

/// Un passage plus court ne se note pas : il n'explique pas un tick lent.
const COURT: Duration = Duration::from_millis(1);
/// Passages notés au plus pendant un tick.
const PASSAGES: usize = 256;
/// Une trace au plus par seconde : quand le serveur ne suit plus, tous les ticks sont lents.
const ENTRE_TRACES: Duration = Duration::from_secs(1);

/// Les traces s'exportent.
static ALLUMEES: AtomicBool = AtomicBool::new(false);

/// Ce qui a pris du temps pendant le tick en cours.
#[derive(Debug, Clone, PartialEq)]
struct Passage {
    nom: Arc<str>,
    debut: Instant,
    duree: Duration,
}

struct EnCours {
    passages: Vec<Passage>,
    derniere: Option<Instant>,
}

static EN_COURS: Mutex<EnCours> = Mutex::new(EnCours { passages: Vec::new(), derniere: None });

/// Allume les traces : leur fournisseur est installé.
pub(super) fn allumer() {
    ALLUMEES.store(true, Ordering::Relaxed);
}

/// Note un passage, commencé à `debut` et qui finit maintenant ; son `nom` ne se fait que s'il est gardé.
pub fn noter(nom: impl FnOnce() -> Arc<str>, debut: Instant) {
    let duree = debut.elapsed();
    if duree < COURT || !ALLUMEES.load(Ordering::Relaxed) {
        return;
    }
    let mut e = EN_COURS.lock().unwrap_or_else(PoisonError::into_inner);
    if e.passages.len() < PASSAGES {
        e.passages.push(Passage { nom: nom(), debut, duree });
    }
}

/// Un tick fini.
pub struct TickFini {
    /// Son numéro.
    pub tick: u64,
    /// Cadence du temps (%).
    pub cadence: u8,
    /// Son début.
    pub debut: Instant,
    /// Sa fin.
    pub fin: Instant,
    /// Ses phases, dans l'ordre, avec leur durée : chacune commence à la fin de la précédente.
    pub phases: Vec<(Phase, Duration)>,
}

/// Un span à écrire : son nom, son parent (rang dans la liste ; aucun pour le tick), son début et sa fin.
#[derive(Debug, Clone, PartialEq)]
struct Noeud {
    nom: Arc<str>,
    parent: Option<usize>,
    debut: Instant,
    fin: Instant,
}

/// Le tick, ses phases et leurs passages, chacun après son parent. Un passage commencé hors de toute phase (hash
/// d'état, instantané) est rattaché au tick.
fn arbre(t: &TickFini, passages: &[Passage]) -> Vec<Noeud> {
    let mut l = vec![Noeud { nom: "tick".into(), parent: None, debut: t.debut, fin: t.fin }];
    let mut debut = t.debut;
    for &(phase, duree) in &t.phases {
        let fin = debut + duree;
        l.push(Noeud { nom: nom_phase(phase).into(), parent: Some(0), debut, fin });
        debut = fin;
    }
    let phases = 1..l.len();
    for p in passages.iter().filter(|p| p.debut >= t.debut) {
        let parent = phases.clone().find(|&k| (l[k].debut..l[k].fin).contains(&p.debut)).unwrap_or(0);
        l.push(Noeud { nom: p.nom.clone(), parent: Some(parent), debut: p.debut, fin: p.debut + p.duree });
    }
    l
}

/// Finit le tick `t` : sa trace part s'il a dépassé le budget d'un tick à la cadence normale.
pub fn finir(t: &TickFini) {
    if !ALLUMEES.load(Ordering::Relaxed) {
        return;
    }
    let passages = {
        let mut e = EN_COURS.lock().unwrap_or_else(PoisonError::into_inner);
        let passages = std::mem::take(&mut e.passages);
        let recente = e.derniere.is_some_and(|d| t.fin - d < ENTRE_TRACES);
        if t.fin - t.debut <= tick_duration() || recente {
            return;
        }
        e.derniere = Some(t.fin);
        passages
    };
    // Les spans sont datés à l'heure du système, les mesures à l'horloge monotone.
    let (ici, heure) = (Instant::now(), SystemTime::now());
    let date = |i: Instant| heure - ici.saturating_duration_since(i);
    let traceur = global::tracer("lbdf");
    let mut contextes: Vec<Context> = Vec::new();
    for n in arbre(t, &passages) {
        let mut span = traceur.span_builder(n.nom.to_string()).with_start_time(date(n.debut));
        if n.parent.is_none() {
            span = span.with_attributes([
                KeyValue::new("lbdf.tick", t.tick as i64),
                KeyValue::new("lbdf.cadence", i64::from(t.cadence)),
            ]);
        }
        let parent = n.parent.and_then(|k| contextes.get(k)).cloned().unwrap_or_default();
        let c = parent.with_span(span.start_with_context(&traceur, &parent));
        c.span().end_with_timestamp(date(n.fin));
        contextes.push(c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chaque_passage_est_dans_sa_phase() {
        let debut = Instant::now();
        let ms = Duration::from_millis;
        let t = TickFini {
            tick: 1_200,
            cadence: 100,
            debut,
            fin: debut + ms(80),
            phases: vec![(Phase::Entrees, ms(10)), (Phase::Combat, ms(50))],
        };
        let passage = |nom: &str, a, duree| Passage { nom: nom.into(), debut: debut + ms(a), duree: ms(duree) };
        let passages = [
            passage("attente itineraire", 2, 5),
            passage("unites::combat::tirer", 10, 40),
            passage("sauvegarde::photographier", 65, 12),
        ];
        let l = arbre(&t, &passages);
        let vus: Vec<_> = l.iter().map(|n| (&*n.nom, n.parent, n.debut - debut, n.fin - debut)).collect();
        assert_eq!(
            vus,
            [
                ("tick", None, ms(0), ms(80)),
                ("entrees", Some(0), ms(0), ms(10)),
                ("combat", Some(0), ms(10), ms(60)),
                ("attente itineraire", Some(1), ms(2), ms(7)),
                ("unites::combat::tirer", Some(2), ms(10), ms(50)),
                ("sauvegarde::photographier", Some(0), ms(65), ms(77)),
            ]
        );
    }
}
