//! Boucles en parallèle, par paquets de poids égal.
//!
//! Le monde se parcourt tile par tile, mais les tiles ne se valent pas : des milliers de zombies dans l'une, personne dans
//! trois cents autres. Une tâche par tile, c'est des centaines de threads réveillés à chaque tick pour presque rien. Ici,
//! les éléments qui se suivent font un paquet dès qu'ils pèsent assez, et chaque thread en prend quelques-uns : comme un
//! répartiteur de charge qui pèse les requêtes au lieu de les compter.

use bevy::tasks::ComputeTaskPool;

/// Paquets par thread : assez pour que le plus lent ne fasse pas attendre les autres.
const PAR_FIL: usize = 4;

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
    fn chacun_une_fois_quel_que_soit_le_poids() {
        for poids in [0, 1, 1000] {
            let mut liste: Vec<u32> = (0..500).collect();
            en_parallele(&mut liste, 10, |_| poids, |x| *x += 1);
            assert_eq!(liste, (1..=500).collect::<Vec<u32>>());
        }
        en_parallele(&mut [0u8; 0], 0, |_| 1, |_| unreachable!());
    }
}
