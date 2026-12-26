//! Calculs en tâche de fond, repris à un tick fixé (A-12, P-24) : les ouvriers qui les font, et
//! la file de ceux qui attendent leur tour.
//!
//! Un itinéraire, à terre ou en mer, se calcule hors du tick : la simulation confie la demande à
//! des [`Ouvriers`] et lit la réponse à un tick fixé à son lancement, en l'attendant s'il le
//! faut. Le monde ne dépend donc ni de la charge de la machine ni du nombre de threads.
//!
//! Trois règles gardent l'attente courte et le partage juste (H-02), quel que soit le nombre
//! d'ordres :
//!
//! - un calcul devenu inutile (ordre remplacé, unité perdue) s'**abandonne** en lâchant son
//!   [`Calcul`] : l'ouvrier qui le trouve dans la file le saute ;
//! - qui lance des calculs **borne** ce qu'il a en cours à ce que les ouvriers finissent avant
//!   l'échéance ;
//! - les autres attendent dans une [`Attente`] : la demande la plus **ancienne** passe d'abord.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Weak};

use bevy::log::error;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};

/// Une demande dans la file des ouvriers, et où rendre sa réponse. La demande appartient au
/// [`Calcul`] : s'il a été lâché, elle n'existe plus.
type Travail<D, T> = (Weak<D>, Sender<Option<T>>);

/// Threads qui calculent `T` depuis des demandes `D`, dans l'ordre où elles arrivent.
pub struct Ouvriers<D, T> {
    calculer: fn(&D) -> Option<T>,
    /// File des ouvriers ; fermée quand la ressource disparaît, ils s'arrêtent. `None` : aucun
    /// ouvrier, chaque calcul se fait sur place (même résultat).
    travaux: Option<Sender<Travail<D, T>>>,
}

/// Un calcul confié à des [`Ouvriers`] ; le lâcher l'abandonne.
pub enum Calcul<D, T> {
    /// Dans la file, ou en cours.
    Confie {
        /// La demande, tenue tant que la réponse est attendue.
        demande: Arc<D>,
        /// Où lire la réponse.
        reponse: Receiver<Option<T>>,
    },
    /// Fait sur place.
    Fait(Option<T>),
}

impl<D: Send + Sync + 'static, T: Send + 'static> Ouvriers<D, T> {
    /// `nombre` threads nommés `nom-0`, `nom-1`…, qui appliquent `calculer`.
    pub fn new(nom: &str, nombre: usize, calculer: fn(&D) -> Option<T>) -> Self {
        let (travaux, file) = unbounded::<Travail<D, T>>();
        let mut lances = 0;
        for k in 0..nombre {
            let file = file.clone();
            let ouvrier = std::thread::Builder::new().name(format!("{nom}-{k}")).spawn(move || {
                for (demande, reponse) in file.iter() {
                    let Some(demande) = demande.upgrade() else { continue };
                    let r = catch_unwind(AssertUnwindSafe(|| calculer(&demande))).ok().flatten();
                    let _ = reponse.send(r);
                }
            });
            match ouvrier {
                Ok(_) => lances += 1,
                Err(e) => error!("{nom} : ouvrier {k} impossible : {e}"),
            }
        }
        Ouvriers { calculer, travaux: (lances > 0).then_some(travaux) }
    }

    /// Confie `demande` au premier ouvrier libre.
    pub fn lancer(&self, demande: D) -> Calcul<D, T> {
        let demande = Arc::new(demande);
        if let Some(t) = &self.travaux {
            let (envoi, reponse) = bounded(1);
            if t.send((Arc::downgrade(&demande), envoi)).is_ok() {
                return Calcul::Confie { demande, reponse };
            }
        }
        Calcul::Fait((self.calculer)(&demande))
    }
}

impl<D, T> Calcul<D, T> {
    /// La réponse est là : [`Calcul::resultat`] n'attendra pas. Elle dépend de la charge de la machine : pour ce qui ne
    /// fait pas partie du monde simulé seulement.
    pub fn pret(&self) -> bool {
        match self {
            Calcul::Confie { reponse, .. } => !reponse.is_empty(),
            Calcul::Fait(_) => true,
        }
    }

    /// La réponse, attendue s'il le faut ; `None` aussi si le calcul a paniqué.
    pub fn resultat(self) -> Option<T> {
        match self {
            Calcul::Confie { demande, reponse } => {
                let r = reponse.recv().ok().flatten();
                drop(demande);
                r
            }
            Calcul::Fait(r) => r,
        }
    }
}

/// Ceux qui attendent le lancement de leur calcul, et depuis quel tick : un état simulé, que
/// chaque domaine inscrit au registre ([`crate::etat`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attente(pub BTreeMap<u32, u64>);

impl Attente {
    /// Au tick `tick`, rend celles des `demandes` (numéro, demande) à lancer : la plus ancienne
    /// d'abord (à égalité, le plus petit numéro), tant que `place` l'accepte. Les autres
    /// attendent et gardent leur date, même si leur but change d'ici là ; qui ne demande plus
    /// rien sort de la file.
    pub fn servir<T>(
        &mut self,
        tick: u64,
        demandes: Vec<(u32, T)>,
        mut place: impl FnMut(&T) -> bool,
    ) -> Vec<(u32, T)> {
        let depuis = std::mem::take(&mut self.0);
        let mut file: Vec<(u64, u32, T)> =
            demandes.into_iter().map(|(n, d)| (depuis.get(&n).copied().unwrap_or(tick), n, d)).collect();
        file.sort_unstable_by_key(|x| (x.0, x.1));
        let servies = file.iter().position(|(_, _, d)| !place(d)).unwrap_or(file.len());
        self.0 = file.split_off(servies).into_iter().map(|(depuis, n, _)| (n, depuis)).collect();
        file.into_iter().map(|(_, n, d)| (n, d)).collect()
    }
}

crate::etat::format::sauver_newtype!(Attente);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Une place par demande, `n` en tout.
    fn places<T>(mut n: usize) -> impl FnMut(&T) -> bool {
        move |_| {
            let libre = n > 0;
            n = n.saturating_sub(1);
            libre
        }
    }

    #[test]
    fn la_plus_ancienne_d_abord() {
        let mut a = Attente::default();
        let demandes = |n: &[u32]| n.iter().map(|&n| (n, ())).collect::<Vec<_>>();
        let numeros = |v: Vec<(u32, ())>| v.into_iter().map(|x| x.0).collect::<Vec<_>>();
        // Même tick : le plus petit numéro.
        assert_eq!(numeros(a.servir(10, demandes(&[9, 2, 5]), places(1))), [2]);
        // 2 redemande : 5 et 9, plus anciennes, passent avant elle.
        assert_eq!(numeros(a.servir(11, demandes(&[2, 5, 9]), places(1))), [5]);
        assert_eq!(numeros(a.servir(12, demandes(&[2, 5, 9]), places(1))), [9]);
        assert_eq!(a, Attente([(2, 11), (5, 12)].into()));
        // 2 ne demande plus rien : elle sort de la file, et y reviendra à sa nouvelle date.
        assert_eq!(numeros(a.servir(13, demandes(&[5]), places(0))), [0; 0]);
        assert_eq!(a, Attente([(5, 12)].into()));
    }

    #[test]
    fn personne_n_attend_sans_fin() {
        // Toutes redemandent à chaque tick ; la dernière passe quand vient son tour.
        let mut a = Attente::default();
        let demandes = || (0..=256).map(|n| (n, ())).collect::<Vec<_>>();
        a.servir(0, demandes(), places(64));
        let servie = (1..10).find(|&t| a.servir(t, demandes(), places(64)).iter().any(|x| x.0 == 256));
        assert_eq!(servie, Some(4));
    }

    #[test]
    fn un_calcul_lache_est_saute() {
        static FAITS: AtomicU32 = AtomicU32::new(0);
        let (ouvrir, porte) = bounded::<()>(1);
        // Un seul ouvrier : le premier calcul le retient jusqu'à ce que la porte s'ouvre.
        let o: Ouvriers<Option<Receiver<()>>, u32> = Ouvriers::new("essai", 1, |porte| {
            if let Some(p) = porte {
                let _ = p.recv();
            }
            Some(FAITS.fetch_add(1, Ordering::Relaxed))
        });
        let premier = o.lancer(Some(porte));
        let laches: Vec<_> = (0..100).map(|_| o.lancer(None)).collect();
        let dernier = o.lancer(None);
        drop(laches);
        ouvrir.send(()).unwrap();
        assert_eq!(premier.resultat(), Some(0));
        assert_eq!(dernier.resultat(), Some(1), "les cent calculs lâchés n'ont pas été faits");
    }

    #[test]
    fn un_calcul_qui_panique_ne_rend_rien() {
        let o: Ouvriers<u32, u32> = Ouvriers::new("essai", 1, |&n| if n == 0 { panic!("essai") } else { Some(n) });
        assert_eq!(o.lancer(0).resultat(), None);
        assert_eq!(o.lancer(7).resultat(), Some(7), "l'ouvrier continue");
    }

    #[test]
    fn sans_ouvrier_le_calcul_se_fait_sur_place() {
        let o: Ouvriers<u32, u32> = Ouvriers::new("essai", 0, |&n| Some(n + 1));
        assert_eq!(o.lancer(1).resultat(), Some(2));
    }
}
