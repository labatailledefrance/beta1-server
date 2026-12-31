//! Boucles en parallèle, par paquets de poids égal.
//!
//! Le monde se parcourt tile par tile, mais les tiles ne se valent pas : des milliers de zombies dans l'une, personne dans
//! trois cents autres. Une tâche par tile, c'est des centaines de threads réveillés à chaque tick pour presque rien. Ici,
//! les éléments qui se suivent font un paquet dès qu'ils pèsent assez, et chaque thread en prend quelques-uns : comme un
//! répartiteur de charge qui pèse les requêtes au lieu de les compter.

use bevy::ecs::batching::BatchingStrategy;
use bevy::ecs::query::{QueryFilter, QueryItem, ReadOnlyQueryData};
use bevy::prelude::Query;
use bevy::tasks::ComputeTaskPool;
use bevy::utils::Parallel;

/// Paquets par thread : assez pour que le plus lent ne fasse pas attendre les autres.
const PAR_FIL: usize = 4;
/// Éléments d'une liste relevés d'affilée ([`relever`]).
const D_AFFILEE: usize = 32;
/// Entités relues au moins par tâche ([`parcourir`]) : en lire une coûte peu, réveiller un thread davantage.
const LOT: usize = 1_000;

/// Ce que `voir` rend des éléments de `liste`, dans leur ordre, sur les threads de la simulation ; à moins de `seuil`
/// éléments, sur place.
pub fn relever<'a, T: Sync, R: Send>(liste: &'a [T], seuil: usize, voir: impl Fn(&'a T) -> Option<R> + Sync) -> Vec<R> {
    let mut morceaux: Vec<(&'a [T], Vec<R>)> = liste.chunks(D_AFFILEE).map(|m| (m, Vec::new())).collect();
    en_parallele(&mut morceaux, seuil, |(m, _)| m.len(), |(m, vus)| vus.extend(m.iter().filter_map(&voir)));
    morceaux.into_iter().flat_map(|x| x.1).collect()
}

/// Ce que `voir` rend des entités d'une requête, sur les threads de la simulation : toute l'armée à relire, pour les
/// quelques-uns qui comptent. L'ordre dépend des threads : à ranger avant de s'en servir.
pub fn parcourir<'q, 's, D: ReadOnlyQueryData, F: QueryFilter, R: Send>(
    requete: &'q Query<'_, 's, D, F>,
    voir: impl Fn(QueryItem<'q, 's, D>) -> Option<R> + Send + Sync,
) -> Vec<R> {
    let mut releves = Parallel::<Vec<R>>::default();
    requete
        .par_iter()
        .batching_strategy(BatchingStrategy::new().min_batch_size(LOT))
        .for_each_init(|| releves.borrow_local_mut(), |releves, x| releves.extend(voir(x)));
    let mut tous = Vec::new();
    releves.drain_into(&mut tous);
    tous
}

/// Applique `faire` à chaque élément de `liste`, sur les threads de la simulation ; `poids` : ce que coûte un élément. Si
/// tous ensemble ne pèsent pas plus de `seuil`, c'est fait sur place : réveiller un thread coûterait davantage. `faire`
/// n'écrit que l'élément qu'on lui donne : le résultat ne dépend ni des paquets ni du nombre de threads.
pub fn en_parallele<T: Send>(
    liste: &mut [T],
    seuil: usize,
    poids: impl Fn(&T) -> usize,
    faire: impl Fn(&mut T) + Sync,
) {
    let total: usize = liste.iter().map(&poids).sum();
    let Some(fils) = ComputeTaskPool::try_get().filter(|f| f.thread_num() > 1 && total > seuil) else {
        liste.iter_mut().for_each(faire);
        return;
    };
    let paquets = decouper(liste, total.div_ceil(fils.thread_num() * PAR_FIL), poids);
    let faire = &faire;
    fils.scope(|s| {
        for paquet in paquets {
            s.spawn(async move { paquet.iter_mut().for_each(faire) });
        }
    });
}

/// Coupe `liste` en paquets d'éléments qui se suivent, chacun fermé dès qu'il pèse `assez`.
fn decouper<T>(mut liste: &mut [T], assez: usize, poids: impl Fn(&T) -> usize) -> Vec<&mut [T]> {
    let mut paquets = Vec::new();
    while !liste.is_empty() {
        let mut pese = 0;
        let mut n = 0;
        while n < liste.len() && (n == 0 || pese < assez) {
            pese += poids(&liste[n]);
            n += 1;
        }
        let (paquet, reste) = std::mem::take(&mut liste).split_at_mut(n);
        paquets.push(paquet);
        liste = reste;
    }
    paquets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn des_paquets_de_poids_egal_sans_oublier_personne() {
        // Une tile de 5 000 zombies au milieu de tiles presque vides.
        let mut liste: Vec<usize> = (0..300).map(|k| if k == 150 { 5000 } else { k % 7 }).collect();
        let entiere = liste.clone();
        let paquets = decouper(&mut liste, 100, |&x| x);
        assert_eq!(paquets.iter().flat_map(|p| p.iter().copied()).collect::<Vec<_>>(), entiere);
        assert!(paquets.len() < 15, "{} paquets", paquets.len());
        for p in &paquets[..paquets.len() - 1] {
            assert!(p.iter().sum::<usize>() >= 100, "assez lourd : {p:?}");
            assert!(p[..p.len() - 1].iter().sum::<usize>() < 100, "fermé dès qu'il l'est : {p:?}");
        }
    }

    #[test]
    fn ce_qu_on_releve_garde_l_ordre_de_la_liste() {
        let liste: Vec<u32> = (0..500).collect();
        let pairs = relever(&liste, 10, |&x| x.is_multiple_of(2).then_some(x));
        assert_eq!(pairs, (0..500).step_by(2).collect::<Vec<u32>>());
        assert!(relever(&liste[..0], 0, |&x| Some(x)).is_empty());
    }

    #[test]
    fn chacun_une_fois_quel_que_soit_le_poids() {
        for poids in [0, 1, 1000] {
            let mut liste: Vec<u32> = (0..500).collect();
            en_parallele(&mut liste, 10, |_| poids, |x| *x += 1);
            assert_eq!(liste, (1..=500).collect::<Vec<u32>>());
        }
        en_parallele(&mut [0u8; 0], 0, |_| 1, |_| unreachable!());
    }
}
