//! Contrôle exclusif d'un régiment (H-03) : un joueur le demande, et lui seul en commande alors les formations et les
//! unités. Il dure [`DUREE_VERROU`], se renouvelle, et tombe quand le joueur s'en va.
//!
//! Comme les paroles ([`super::paroles`]), un verrou ne va pas jusqu'à la simulation : il écarte des ordres avant qu'ils y
//! entrent. Ni le hash d'état, ni un instantané, ni l'enregistrement d'une partie n'en savent rien, et un redémarrage les
//! lève tous.
//!
//! Il tient à la connexion, pas au pseudo, que personne ne réserve (H-03).

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use beta1_common::catalogue::Echelon;
use beta1_common::protocol::{Consigne, DUREE_VERROU, MAX_VERROUS, ServerMessage, VerrouVue};

use crate::commandement::{Cible, OrdreRecu, VueOrganigramme};

/// Régiments qu'un joueur tient à la fois : au-delà, prendre un autre rend le plus ancien. De quoi mener une opération,
/// pas confisquer l'armée.
pub const PAR_JOUEUR: usize = 3;

/// Qui demande un régiment.
#[derive(Debug, Clone)]
pub(super) struct Joueur {
    /// Sa connexion.
    pub(super) connexion: u64,
    /// Son pseudo.
    pub(super) auteur: String,
    /// Sa couleur.
    pub(super) couleur: u16,
}

/// Un régiment pris.
#[derive(Debug, Clone)]
struct Pris {
    joueur: Joueur,
    fin: Instant,
}

/// Un régiment pris, tel que l'administrateur le voit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerrouPris {
    /// Numéro de sa formation.
    pub regiment: u32,
    /// Connexion de qui le tient.
    pub connexion: u64,
    /// Son pseudo.
    pub auteur: String,
    /// Ce qu'il lui reste.
    pub reste: Duration,
}

/// Les régiments pris, par numéro de formation.
#[derive(Debug, Default)]
pub struct Verrous(Mutex<Registre>);

#[derive(Debug, Default)]
struct Registre {
    pris: BTreeMap<u32, Pris>,
    /// Change avec eux : chaque joueur sait s'il a la dernière liste.
    version: u64,
}

impl Registre {
    /// Lève ceux qui sont finis.
    fn echoir(&mut self, t: Instant) {
        self.retirer(|_, p| p.fin <= t);
    }

    fn retirer(&mut self, si: impl Fn(u32, &Pris) -> bool) -> bool {
        let avant = self.pris.len();
        self.pris.retain(|n, p| !si(*n, p));
        let change = self.pris.len() < avant;
        self.version += u64::from(change);
        change
    }
}

/// La formation `n` et toutes celles au-dessus d'elle, dans l'ordre.
fn chaine(vue: &VueOrganigramme, n: u32) -> impl Iterator<Item = &beta1_common::protocol::FormationVue> {
    let formation = move |n: u32| vue.formations.binary_search_by_key(&n, |(_, f)| f.numero).ok();
    // Borné : un cycle (impossible, refusé au rattachement) ne bouclerait pas.
    std::iter::successors(formation(n), move |&k| formation(vue.formations[k].1.parent?))
        .take(vue.formations.len())
        .map(|k| &vue.formations[k].1)
}

impl Verrous {
    fn registre(&self, t: Instant) -> MutexGuard<'_, Registre> {
        let mut r = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        r.echoir(t);
        r
    }

    /// Le joueur `connexion` prend le régiment, ou renouvelle le sien ; `false` : il est à un autre, ou ce n'est pas un
    /// régiment.
    pub(super) fn prendre(&self, regiment: u32, joueur: Joueur, vue: &VueOrganigramme, t: Instant) -> bool {
        let connexion = joueur.connexion;
        let existe = chaine(vue, regiment).next().is_some_and(|f| f.echelon == Echelon::Regiment && !f.dissoute);
        let mut r = self.registre(t);
        let libre = r.pris.get(&regiment).is_none_or(|p| p.joueur.connexion == connexion);
        if !existe || !libre || (r.pris.len() >= MAX_VERROUS && !r.pris.contains_key(&regiment)) {
            return false;
        }
        r.pris.insert(regiment, Pris { joueur, fin: t + Duration::from_secs(u64::from(DUREE_VERROU)) });
        r.version += 1;
        let siens: Vec<(Instant, u32)> =
            r.pris.iter().filter(|(_, p)| p.joueur.connexion == connexion).map(|(n, p)| (p.fin, *n)).collect();
        if siens.len() > PAR_JOUEUR
            && let Some(&(_, ancien)) = siens.iter().filter(|(_, n)| *n != regiment).min()
        {
            r.pris.remove(&ancien);
        }
        true
    }

    /// Le joueur `connexion` rend le régiment, s'il est à lui.
    pub(super) fn rendre(&self, regiment: u32, connexion: u64) {
        self.registre(Instant::now()).retirer(|n, p| n == regiment && p.joueur.connexion == connexion);
    }

    /// Le joueur `connexion` s'en va : ses régiments sont à tous.
    pub(super) fn partir(&self, connexion: u64) {
        self.registre(Instant::now()).retirer(|_, p| p.joueur.connexion == connexion);
    }

    /// L'administrateur lève le verrou du régiment ; `false` : il n'y en a pas.
    pub fn liberer(&self, regiment: u32) -> bool {
        self.registre(Instant::now()).retirer(|n, _| n == regiment)
    }

    /// Les régiments pris, par numéro.
    pub fn liste(&self) -> Vec<VerrouPris> {
        let t = Instant::now();
        let vu = |(&regiment, p): (&u32, &Pris)| VerrouPris {
            regiment,
            connexion: p.joueur.connexion,
            auteur: p.joueur.auteur.clone(),
            reste: p.fin.saturating_duration_since(t),
        };
        self.registre(t).pris.iter().map(vu).collect()
    }

    /// Cet ordre touche-t-il un régiment pris par un autre que son auteur ? Ceux à qui il s'adresse, et la formation à
    /// laquelle il les rattacherait. Le serveur (origine 0) commande toujours.
    pub(super) fn interdit(&self, ordre: &OrdreRecu, vue: &VueOrganigramme, t: Instant) -> bool {
        let r = self.registre(t);
        let a_un_autre = |n: u32| r.pris.get(&n).is_some_and(|p| p.joueur.connexion != ordre.origine);
        if ordre.origine == 0 || !r.pris.keys().any(|n| a_un_autre(*n)) {
            return false;
        }
        let sous_un_autre = |n: u32| chaine(vue, n).any(|f| a_un_autre(f.numero));
        let vises = match &ordre.cible {
            Cible::Formation(n) => sous_un_autre(*n),
            Cible::Unites(unites) => vue
                .formations
                .iter()
                .filter(|(_, f)| unites.iter().any(|u| f.membres.contient(*u)))
                .any(|(_, f)| sous_un_autre(f.numero)),
        };
        vises || matches!(ordre.consigne, Consigne::Rattacher { formation } if sous_un_autre(formation))
    }

    /// La liste, si le joueur `connexion` n'a pas la dernière (`version`).
    pub(super) fn nouvelle(&self, connexion: u64, version: &mut u64, t: Instant) -> Option<ServerMessage> {
        let r = self.registre(t);
        if r.version == *version {
            return None;
        }
        *version = r.version;
        let vu = |(&regiment, p): (&u32, &Pris)| VerrouVue {
            regiment,
            auteur: p.joueur.auteur.clone(),
            couleur: p.joueur.couleur,
            reste: p.fin.saturating_duration_since(t).as_secs().min(u64::from(DUREE_VERROU)) as u16,
            a_moi: p.joueur.connexion == connexion,
        };
        Some(ServerMessage::Verrous { verrous: r.pris.iter().map(vu).collect() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::protocol::{FormationVue, Plages};

    fn formation(numero: u32, echelon: Echelon, parent: Option<u32>, membres: &[u32]) -> (u64, FormationVue) {
        let f = FormationVue {
            numero,
            modele: None,
            echelon,
            parent,
            ordinal: 0,
            regiment: None,
            membres: Plages::depuis(membres.iter().copied()),
            consigne: 0,
            but: None,
            propre: false,
            dissoute: false,
            navire: None,
        };
        (1, f)
    }

    /// Quatre régiments (1, 5, 6, 7) ; le premier a une section (2), qui a un groupe (3).
    fn organigramme() -> VueOrganigramme {
        let formations = vec![
            formation(1, Echelon::Regiment, None, &[10]),
            formation(2, Echelon::Section, Some(1), &[11]),
            formation(3, Echelon::Groupe, Some(2), &[12, 13]),
            formation(4, Echelon::Groupe, None, &[20]),
            formation(5, Echelon::Regiment, None, &[30]),
            formation(6, Echelon::Regiment, None, &[40]),
            formation(7, Echelon::Regiment, None, &[50]),
        ];
        VueOrganigramme { generation: 1, formations }
    }

    fn prendre(v: &Verrous, regiment: u32, connexion: u64, t: Instant) -> bool {
        let joueur = Joueur { connexion, auteur: format!("Joueur {connexion}"), couleur: connexion as u16 };
        v.prendre(regiment, joueur, &organigramme(), t)
    }

    fn interdit(v: &Verrous, origine: u64, cible: Cible, consigne: Consigne, t: Instant) -> bool {
        v.interdit(&OrdreRecu { origine, cible, consigne }, &organigramme(), t)
    }

    #[test]
    fn lui_seul_commande_tout_le_regiment() {
        let (v, t) = (Verrous::default(), Instant::now());
        assert!(!interdit(&v, 8, Cible::Formation(3), Consigne::Tenir, t), "personne ne l'a pris");
        assert!(prendre(&v, 1, 7, t));
        for cible in [Cible::Formation(1), Cible::Formation(3), Cible::Unites(vec![10]), Cible::Unites(vec![13, 20])] {
            assert!(interdit(&v, 8, cible.clone(), Consigne::Tenir, t), "{cible:?}");
            assert!(!interdit(&v, 7, cible.clone(), Consigne::Tenir, t), "{cible:?} : son propre régiment");
            assert!(!interdit(&v, 0, cible, Consigne::Tenir, t), "le serveur");
        }
        assert!(!interdit(&v, 8, Cible::Formation(4), Consigne::Tenir, t), "un groupe d'aucun régiment");
        assert!(!interdit(&v, 8, Cible::Unites(vec![30, 99]), Consigne::Tenir, t));
        // On n'y rattache pas les siens non plus.
        assert!(interdit(&v, 8, Cible::Formation(4), Consigne::Rattacher { formation: 2 }, t));
        assert!(!interdit(&v, 8, Cible::Formation(4), Consigne::Rattacher { formation: 5 }, t));
    }

    #[test]
    fn il_dure_se_renouvelle_et_tombe() {
        let (v, t) = (Verrous::default(), Instant::now());
        let apres = |s: u64| t + Duration::from_secs(s);
        assert!(prendre(&v, 1, 7, t));
        assert!(!prendre(&v, 1, 8, apres(200)), "à un autre");
        assert!(prendre(&v, 1, 7, apres(200)), "renouvelé");
        assert!(interdit(&v, 8, Cible::Formation(1), Consigne::Tenir, apres(499)));
        assert!(!interdit(&v, 8, Cible::Formation(1), Consigne::Tenir, apres(500)));
        assert!(prendre(&v, 1, 8, apres(500)), "fini");
        v.rendre(1, 7);
        assert!(!prendre(&v, 1, 7, apres(501)), "on ne rend que le sien");
        v.partir(8);
        assert!(prendre(&v, 1, 7, apres(502)), "parti");
        assert!(v.liberer(1) && !v.liberer(1));
        assert!(!prendre(&v, 2, 7, t) && !prendre(&v, 99, 7, t), "pas un régiment");
    }

    #[test]
    fn au_dela_le_plus_ancien_est_rendu() {
        let (v, t) = (Verrous::default(), Instant::now());
        for (k, regiment) in [5, 1, 6, 7].into_iter().enumerate() {
            assert!(prendre(&v, regiment, 7, t + Duration::from_secs(k as u64)));
        }
        let pris: Vec<u32> = v.liste().iter().map(|x| x.regiment).collect();
        assert_eq!((pris.len(), pris), (PAR_JOUEUR, vec![1, 6, 7]));
    }

    #[test]
    fn chacun_a_la_liste_quand_elle_change() {
        let (v, t, mut a, mut b) = (Verrous::default(), Instant::now(), 0, 0);
        assert_eq!(v.nouvelle(7, &mut a, t), None, "aucun à la connexion");
        assert!(prendre(&v, 1, 7, t));
        let vu = |a_moi| {
            let verrou = VerrouVue { regiment: 1, auteur: "Joueur 7".into(), couleur: 7, reste: DUREE_VERROU, a_moi };
            Some(ServerMessage::Verrous { verrous: vec![verrou] })
        };
        assert_eq!((v.nouvelle(7, &mut a, t), v.nouvelle(8, &mut b, t)), (vu(true), vu(false)));
        assert_eq!(v.nouvelle(7, &mut a, t), None);
        let fin = t + Duration::from_secs(u64::from(DUREE_VERROU));
        assert_eq!(v.nouvelle(8, &mut b, fin), Some(ServerMessage::Verrous { verrous: vec![] }), "à son terme");
    }
}
