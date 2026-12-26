//! La journée d'un colon (A-15) : quand il sort, et pour aller où. Des fonctions pures de son numéro et du jour : on peut
//! les refaire à toute heure, après une reprise ou pour un joueur qui arrive, et retrouver les mêmes gens aux mêmes
//! endroits.

use beta1_common::catalogue::Journee;
use beta1_common::protocol::Sortie;
use beta1_common::rng::{hash3, uniform};

/// Sels des tirages.
const SEL_EQUIPE: u64 = 0x6571_7569_7065;
const SEL_VOISIN: u64 = 0x766f_6973_696e;
const SEL_JOUR: u64 = 0x6a6f_7572;

/// Une équipe n'arrive pas, et ne repart pas, d'un bloc : on s'étale sur ce temps (s).
const BATTEMENT: f32 = 600.0;

/// Temps de marche (s) de chez soi à chaque endroit où l'on peut aller ; `None` : on n'y va pas.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Trajets {
    pub travail: Option<f32>,
    pub mairie: Option<f32>,
    pub voisin: Option<f32>,
}

/// Un départ prévu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prevu {
    pub sortie: Sortie,
    pub retour: bool,
    /// Depuis minuit, le jour où commence la sortie (s) : plus de 24 h pour un retour le lendemain, moins de zéro pour un
    /// départ la veille.
    pub depart: f32,
}

/// Le voisin que le colon `numero` va voir le jour `jour`, parmi `nombre` ; `None` : il n'y en a aucun.
pub fn voisin(graine: u64, (numero, jour): (u32, i64), nombre: usize) -> Option<usize> {
    let h = hash3(graine ^ SEL_VOISIN, u64::from(numero), jour as u64);
    (nombre > 0).then(|| (h % nombre as u64) as usize)
}

/// Les sorties du colon `numero` le jour `jour` : allers et retours, sans être à deux endroits à la fois.
pub fn programme(j: &Journee, (graine, numero, jour): (u64, u32, i64), trajets: &Trajets) -> Vec<Prevu> {
    let hasard = |k: u64| uniform(hash3(graine ^ SEL_JOUR ^ (k << 48), u64::from(numero), jour as u64));
    let heure = |h: f32| h * 3_600.0;
    let entre = |[a, b]: [f32; 2], x: f32| heure(a + (b - a) * x);
    let mut prevus: Vec<Prevu> = Vec::new();
    let mut pris: Vec<[f32; 2]> = Vec::new();
    // Il part à `depart`, marche `duree`, et repart à `retour`.
    let mut sortir = |sortie: Sortie, depart: f32, duree: f32, retour: f32| {
        let rentre = retour + duree;
        if pris.iter().all(|[a, b]| rentre <= *a || *b <= depart) {
            pris.push([depart, rentre]);
            prevus.push(Prevu { sortie, retour: false, depart });
            prevus.push(Prevu { sortie, retour: true, depart: retour });
        }
    };
    if let Some(d) = trajets.travail {
        // Toujours la même équipe.
        let equipe = (hash3(graine ^ SEL_EQUIPE, u64::from(numero), 0) % 3) as usize;
        let releve = |k: usize| heure(if k < 3 { j.releves[k] } else { 24.0 + j.releves[0] });
        let (debut, fin) = (releve(equipe), releve(equipe + 1));
        sortir(Sortie::Travail, debut - d - BATTEMENT * hasard(1), d, fin + BATTEMENT * hasard(2));
    }
    if let Some(d) = trajets.mairie.filter(|_| hasard(3) < j.part_mairie) {
        let depart = entre(j.mairie, hasard(4));
        sortir(Sortie::Mairie, depart, d, depart + d + j.attente);
    }
    if let Some(d) = trajets.voisin.filter(|_| hasard(5) < j.part_visites) {
        let depart = entre(j.visites, hasard(6));
        sortir(Sortie::Voisin, depart, d, depart + d + j.visite);
    }
    prevus
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::catalogue::IdItineraire;

    const J: Journee = Journee {
        itineraire: IdItineraire(0),
        releves: [5.0, 13.0, 21.0],
        mairie: [8.0, 19.0],
        part_mairie: 0.3,
        attente: 600.0,
        visites: [10.0, 21.5],
        part_visites: 0.5,
        visite: 3_600.0,
    };
    const PARTOUT: Trajets = Trajets { travail: Some(900.0), mairie: Some(300.0), voisin: Some(120.0) };

    #[test]
    fn trois_equipes_se_relaient() {
        let mut equipes = [0; 3];
        for n in 0..300 {
            let p = programme(&J, (7, n, 20_000), &Trajets { travail: Some(900.0), ..Trajets::default() });
            assert_eq!(p, programme(&J, (7, n, 20_000), &Trajets { travail: Some(900.0), ..Trajets::default() }));
            let [aller, retour] = p[..] else { panic!("{p:?}") };
            assert!(aller.sortie == Sortie::Travail && !aller.retour && retour.retour);
            // Il arrive dans les dix minutes d'avant la relève, repart dans les dix d'après, huit heures plus tard.
            let arrive = (aller.depart + 900.0) / 3_600.0;
            let k = J.releves.iter().position(|r| (r - 0.17..=*r).contains(&arrive)).expect("avant une relève");
            assert!((8.0..8.34).contains(&(retour.depart / 3_600.0 - arrive.ceil())), "{arrive} {retour:?}");
            equipes[k] += 1;
        }
        assert!(equipes.iter().all(|n| (60..140).contains(n)), "{equipes:?}");
    }

    #[test]
    fn jamais_a_deux_endroits_a_la_fois() {
        let (mut mairie, mut voisin) = (0, 0);
        for n in 0..1_000 {
            let p = programme(&J, (7, n, 20_000), &PARTOUT);
            let mut sorties: Vec<[f32; 2]> = p
                .chunks(2)
                .map(|x| {
                    let duree = [900.0, 300.0, 120.0][x[0].sortie as usize];
                    assert!(!x[0].retour && x[1].retour && x[1].depart >= x[0].depart + duree);
                    [x[0].depart, x[1].depart + duree]
                })
                .collect();
            sorties.sort_by(|a, b| a[0].total_cmp(&b[0]));
            assert!(sorties.windows(2).all(|s| s[0][1] <= s[1][0]), "{p:?}");
            mairie += usize::from(p.iter().any(|x| x.sortie == Sortie::Mairie));
            voisin += usize::from(p.iter().any(|x| x.sortie == Sortie::Voisin));
        }
        // Moins que leur part : le travail passe d'abord.
        assert!((120..300).contains(&mairie) && (200..500).contains(&voisin), "{mairie} {voisin}");
    }

    #[test]
    fn sans_but_on_reste_chez_soi() {
        assert!(programme(&J, (7, 1, 20_000), &Trajets::default()).is_empty());
        assert_eq!(voisin(7, (1, 20_000), 0), None);
        let choisis: Vec<usize> = (0..200).filter_map(|n| voisin(7, (n, 20_000), 5)).collect();
        assert!((0..5).all(|k| choisis.contains(&k)) && choisis.len() == 200);
        assert_ne!(choisis, (0..200).filter_map(|n| voisin(7, (n, 20_001), 5)).collect::<Vec<_>>());
    }
}
