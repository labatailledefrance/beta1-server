//! Priorité des threads : la simulation passe devant ceux que personne n'attend à la milliseconde (A-02, H-05).
//!
//! Un thread par joueur, jusqu'à mille, réveillés ensemble à chaque état : à égalité, ils prendraient les cœurs au tick
//! suivant. Ils se mettent en retrait, comme un traitement par lots à côté d'un service en ligne, de deux façons :
//!
//! - ils cèdent leur tour (`nice`), plus ou moins selon qui les attend ([`Retrait`]) ;
//! - ils n'occupent que la moitié des **cœurs entiers**. Un cœur sert deux threads à la fois, qui se partagent ses
//!   calculs : un joueur sur le même cœur que la simulation la ralentit, même s'il lui cède toujours son tour. À 250
//!   joueurs sur 4 cœurs, le tick médian passe ainsi de 25 à 16 ms, presque celui d'une partie vide.
//!
//! La simulation, elle, va partout : le noyau lui trouve un cœur libre dans l'autre moitié.

#[cfg(target_os = "linux")]
pub use linux::en_retrait;

/// Ailleurs, la priorité est celle du processus entier : rien.
#[cfg(not(target_os = "linux"))]
pub fn en_retrait(_: Retrait) {}

/// Ce que cède un thread en retrait, du moins au plus. Ils se partagent les mêmes cœurs : au même rang, un calcul que la
/// simulation reprend à un tick fixé attendrait son tour derrière mille joueurs, et le tick avec lui, des secondes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retrait {
    /// La simulation reprendra ce qu'il calcule à un tick fixé.
    Attendu,
    /// Personne ne l'attend, mais il a un travail à finir : écrire un instantané, rendre de la mémoire.
    Fond,
    /// Il sert un joueur.
    Joueur,
}

impl Retrait {
    /// Sa priorité (`nice`). Un thread de la simulation pèse trois fois plus lourd qu'un attendu, qui pèse vingt fois plus
    /// qu'un joueur.
    #[cfg(target_os = "linux")]
    fn nice(self) -> i32 {
        match self {
            Retrait::Attendu => 5,
            Retrait::Fond => 10,
            Retrait::Joueur => 19,
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::OnceLock;

    use bevy::log::{debug, info};
    use rustix::thread::{CpuSet, sched_getaffinity, sched_setaffinity};

    use super::Retrait;

    /// Cœurs en deçà desquels rien n'est réservé : la moitié ne suffirait pas aux joueurs.
    const COEURS_MIN: usize = 4;

    /// Met en retrait le thread qui appelle, pour toute sa vie ; les threads qu'il lance en héritent.
    pub fn en_retrait(rang: Retrait) {
        static A_PART: OnceLock<Option<CpuSet>> = OnceLock::new();
        // Sous Linux, la priorité est celle d'un thread ; `None` : celui qui appelle.
        if let Err(e) = rustix::process::setpriority_process(None, rang.nice()) {
            debug!("priorité du thread inchangée : {e}");
        }
        if let Some(processeurs) = A_PART.get_or_init(reserver)
            && let Err(e) = sched_setaffinity(None, processeurs)
        {
            debug!("processeurs du thread inchangés : {e}");
        }
    }

    /// Les processeurs des threads en retrait, parmi ceux du thread qui appelle ; `None` : trop peu pour partager.
    fn reserver() -> Option<CpuSet> {
        let tous = sched_getaffinity(None).ok()?;
        let permis: Vec<usize> = (0..CpuSet::MAX_CPU).filter(|&k| tous.is_set(k)).collect();
        let retenus = a_part(&permis, coeur)?;
        info!("threads en retrait sur {} processeurs de {} : {retenus:?}", retenus.len(), permis.len());
        let mut jeu = CpuSet::new();
        retenus.into_iter().for_each(|k| jeu.set(k));
        Some(jeu)
    }

    /// Les processeurs de la seconde moitié des cœurs, entiers ; `coeur` : celui d'un processeur.
    fn a_part(permis: &[usize], coeur: impl Fn(usize) -> usize) -> Option<Vec<usize>> {
        let mut coeurs: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &k in permis {
            coeurs.entry(coeur(k)).or_default().push(k);
        }
        let n = coeurs.len();
        (n >= COEURS_MIN).then(|| coeurs.into_values().skip(n.div_ceil(2)).flatten().collect())
    }

    /// Le cœur du processeur `k` : le premier des processeurs qui le partagent, ou lui-même si le noyau ne le dit pas.
    fn coeur(k: usize) -> usize {
        let freres = fs::read_to_string(format!("/sys/devices/system/cpu/cpu{k}/topology/thread_siblings_list"));
        freres.ok().and_then(|liste| premier(&liste)).unwrap_or(k)
    }

    /// Le premier processeur d'une liste du noyau : « 5,21 », « 4-5 ».
    fn premier(liste: &str) -> Option<usize> {
        liste.trim().split([',', '-']).next()?.parse().ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn un_seul_thread_se_met_en_retrait() {
            let permis = || sched_getaffinity(None).unwrap();
            let processeurs = |p: CpuSet| (0..CpuSet::MAX_CPU).filter(|&k| p.is_set(k)).collect::<Vec<_>>();
            let ici = move || (rustix::process::getpriority_process(None).unwrap(), processeurs(permis()));
            let avant = ici();
            for rang in [Retrait::Attendu, Retrait::Fond, Retrait::Joueur] {
                let retire = std::thread::spawn(move || {
                    en_retrait(rang);
                    ici()
                });
                let (priorite, a_lui) = retire.join().unwrap();
                assert_eq!(priorite, rang.nice().max(avant.0), "{rang:?}");
                assert!(
                    !a_lui.is_empty() && a_lui.iter().all(|k| avant.1.contains(k)),
                    "{a_lui:?} parmi {:?}",
                    avant.1
                );
            }
            assert_eq!(ici(), avant, "les autres gardent les leurs");
        }

        /// Seize cœurs de deux threads, numérotés comme sur un EPYC (5 et 21 partagent un cœur) ou deux à deux.
        #[test]
        fn la_moitie_des_coeurs_jamais_un_demi() {
            let tous: Vec<usize> = (0..32).collect();
            let epyc = a_part(&tous, |k| k % 16).unwrap();
            assert_eq!(epyc.len(), 16);
            assert!(epyc.iter().all(|k| k % 16 >= 8), "{epyc:?}");
            assert_eq!(a_part(&tous, |k| k / 2 * 2).unwrap(), (16..32).collect::<Vec<_>>());
            // Une partie de la machine seulement ; cinq cœurs : trois à la simulation, deux aux joueurs.
            assert_eq!(a_part(&[12, 13, 14, 15, 28, 29, 30, 31], |k| k % 16).unwrap(), [14, 30, 15, 31]);
            assert_eq!(a_part(&[0, 1, 2, 3, 4], |k| k).unwrap(), [3, 4]);
            // Trop peu de cœurs : tout le monde partout.
            assert_eq!(a_part(&[0, 1, 2, 3], |k| k / 2), None);
        }

        #[test]
        fn le_premier_processeur_d_une_liste() {
            assert_eq!(["5,21\n", "4-5\n", "7\n", ""].map(premier), [Some(5), Some(4), Some(7), None]);
        }
    }
}
