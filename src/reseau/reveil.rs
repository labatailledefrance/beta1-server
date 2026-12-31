//! Quand les threads des joueurs travaillent (H-05) : un par joueur, jusqu'à mille, à côté d'une simulation qui n'attend
//! pas.
//!
//! - [`Reveil`] : entre deux états, le thread dort sur sa connexion au lieu de demander sans cesse s'il y en a un
//!   nouveau. Un message du joueur le réveille toujours aussitôt.
//! - [`Creneaux`] : un état réveille tout le monde à la fois ; quelques-uns seulement calculent en même temps, les autres
//!   attendent sans occuper de cœur. Sinon mille calculs passeraient ensemble devant le tick suivant.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use beta1_common::protocol::TICKS_PER_SECOND;

use super::etat::PERIODE_ETAT;

/// Attente la plus courte d'un message du joueur : un état ou une réponse ne va pas tarder.
const COURTE: Duration = Duration::from_millis(5);
/// Attente la plus longue d'un état en retard.
const LONGUE: Duration = Duration::from_millis(40);
/// Part de la période des états passée à dormir, en pour cent ; le reste absorbe un tick plus court que le précédent.
const SOMMEIL: u32 = 85; // analyse: autorise duree-en-ticks : une part, en pour cent
/// Temps entre deux états quand le temps du jeu suit ; il en passe moins dans un essai accéléré, jamais plus à dormir.
const NOMINALE: Duration = Duration::from_millis(1000 * PERIODE_ETAT / TICKS_PER_SECOND as u64);
/// Une réponse que le joueur attend (l'accusé de son ordre) part dans ce délai, ou n'est plus attendue.
const REPONSE: Duration = Duration::from_millis(250);

/// Le rythme des états, vu du thread d'un joueur.
#[derive(Debug)]
pub struct Reveil {
    /// Quand les derniers états ont été pris.
    dernier: Option<Instant>,
    /// Temps entre deux états.
    periode: Duration,
    /// Quand le joueur a demandé quelque chose.
    demande: Option<Instant>,
}

impl Default for Reveil {
    fn default() -> Self {
        Reveil { dernier: None, periode: NOMINALE, demande: None }
    }
}

impl Reveil {
    /// Combien de temps attendre un message du joueur avant de regarder si un état est là. Plus il tarde, moins on y regarde :
    /// un tick en retard tirerait sinon mille threads de leur sommeil toutes les [`COURTE`], et ils retarderaient le suivant.
    pub fn attente(&self, t: Instant) -> Duration {
        if self.demande.is_some_and(|d| t.duration_since(d) < REPONSE) {
            return COURTE;
        }
        let Some(ecoule) = self.dernier.map(|d| t.duration_since(d)) else { return COURTE };
        let sommeil = self.periode * SOMMEIL / 100;
        let retard = ecoule.saturating_sub(self.periode);
        sommeil.saturating_sub(ecoule).max((retard / 2).clamp(COURTE, LONGUE))
    }

    /// `n` états étaient là.
    pub fn etats(&mut self, n: usize, t: Instant) {
        if n == 0 {
            return;
        }
        if let Some(d) = self.dernier {
            self.periode = (t.duration_since(d) / u32::try_from(n).unwrap_or(u32::MAX)).min(NOMINALE);
        }
        self.dernier = Some(t);
    }

    /// Le joueur attend une réponse.
    pub fn demande(&mut self, t: Instant) {
        self.demande = Some(t);
    }
}

/// Places de calcul, comme un sémaphore : la moitié des cœurs, le reste est à la simulation.
#[derive(Debug)]
pub struct Creneaux {
    libres: Mutex<usize>,
    rendu: Condvar,
}

impl Default for Creneaux {
    fn default() -> Self {
        let coeurs = std::thread::available_parallelism().map_or(1, usize::from);
        Creneaux::new((coeurs / 2).max(1))
    }
}

/// Un créneau pris, rendu quand il est lâché.
#[derive(Debug)]
pub struct Creneau<'a>(&'a Creneaux);

impl Creneaux {
    /// `n` places.
    pub fn new(n: usize) -> Creneaux {
        Creneaux { libres: Mutex::new(n), rendu: Condvar::new() }
    }

    /// Attend une place.
    pub fn prendre(&self) -> Creneau<'_> {
        let libres = self.libres.lock().unwrap_or_else(PoisonError::into_inner);
        let mut libres = self.rendu.wait_while(libres, |n| *n == 0).unwrap_or_else(PoisonError::into_inner);
        *libres -= 1;
        Creneau(self)
    }
}

impl Drop for Creneau<'_> {
    fn drop(&mut self) {
        *self.0.libres.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.0.rendu.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn dort_entre_deux_etats() {
        let t = Instant::now();
        let mut r = Reveil::default();
        assert_eq!(r.attente(t), COURTE, "pas encore d'état : on ne sait pas quand il vient");
        r.etats(1, t);
        assert_eq!(r.attente(t), 85 * MS);
        assert_eq!(r.attente(t + 60 * MS), 25 * MS, "un message du joueur a réveillé le thread : le reste");
        assert_eq!(r.attente(t + 84 * MS), COURTE);
        let retards = [100, 110, 130, 160, 900].map(|n| r.attente(t + n * MS));
        assert_eq!(retards, [5, 5, 15, 30, 40].map(|n| n * MS), "l'état tarde : on y regarde de moins en moins");
        // Le temps du jeu ralentit : l'état a mis 200 ms ; on ne dort pas plus longtemps pour autant.
        r.etats(1, t + 200 * MS);
        assert_eq!(r.attente(t + 200 * MS), 85 * MS);
        // Un essai accéléré : quatre états sont là.
        r.etats(4, t + 280 * MS);
        assert_eq!(r.attente(t + 280 * MS), 17 * MS);
        r.etats(0, t + 290 * MS);
        assert_eq!(r.attente(t + 290 * MS), 7 * MS, "rien n'était là : rien ne change");
    }

    #[test]
    fn une_reponse_attendue_part_vite() {
        let t = Instant::now();
        let mut r = Reveil::default();
        r.etats(1, t);
        r.demande(t);
        assert_eq!(r.attente(t + 10 * MS), COURTE);
        r.etats(1, t + 200 * MS);
        r.etats(1, t + 300 * MS);
        assert_eq!(r.attente(t + 300 * MS), 85 * MS, "répondu, ou perdu");
    }

    #[test]
    fn deux_calculs_a_la_fois() {
        let (creneaux, dedans, plus) = (Creneaux::new(2), AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..16 {
                s.spawn(|| {
                    for _ in 0..20 {
                        let _creneau = creneaux.prendre();
                        plus.fetch_max(dedans.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                        std::thread::yield_now();
                        dedans.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
        assert!(plus.into_inner() <= 2);
        assert_eq!(*creneaux.libres.lock().unwrap(), 2, "tous rendus");
    }
}
