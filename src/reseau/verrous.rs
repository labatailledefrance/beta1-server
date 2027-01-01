//! Contrôle exclusif d'un régiment ou d'un groupement tactique (H-03) : un joueur le demande, et lui seul en commande alors
//! les unités. Deux joueurs ne tiennent jamais la même unité : un contrôle se refuse s'il en couvrait une d'un autre. Il dure [`DUREE_VERROU`], se renouvelle, et tombe quand le joueur s'en va.
//!
//! Comme les paroles ([`super::paroles`]), un verrou ne va pas jusqu'à la simulation : il écarte des ordres avant qu'ils y
//! entrent. Ni le hash d'état, ni un instantané, ni l'enregistrement d'une partie n'en savent rien, et un redémarrage les
//! lève tous.
//!
//! Il tient à la connexion, pas au pseudo, que personne ne réserve (H-03).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use beta1_common::catalogue::Echelon;
use beta1_common::protocol::{
    CibleVerrou, Consigne, DUREE_VERROU, FormationVue, GroupementVue, MAX_VERROUS, Plages, Regroupement, ServerMessage,
    VerrouVue,
};

use crate::commandement::{Cible, OrdreRecu, VueOrganigramme};

/// Régiments et groupements qu'un joueur tient à la fois : au-delà, prendre un autre rend le plus ancien. De quoi mener une opération,
/// pas confisquer l'armée.
pub const PAR_JOUEUR: usize = 3;

/// Ce que les contrôles lisent de la partie : l'organigramme et les groupements, tels que publiés.
#[derive(Default, Clone)]
pub(super) struct Armee {
    pub(super) organigramme: Arc<VueOrganigramme>,
    /// Leur version, et eux, par numéro.
    pub(super) groupements: Arc<(u64, Vec<GroupementVue>)>,
}

/// Qui demande un contrôle.
#[derive(Debug, Clone)]
pub(super) struct Joueur {
    /// Sa connexion.
    pub(super) connexion: u64,
    /// Son pseudo.
    pub(super) auteur: String,
    /// Sa couleur.
    pub(super) couleur: u16,
}

/// Un contrôle pris.
#[derive(Debug, Clone)]
struct Pris {
    joueur: Joueur,
    fin: Instant,
}

/// Un contrôle pris, tel que l'administrateur le voit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerrouPris {
    /// Ce qu'il tient.
    pub cible: CibleVerrou,
    /// Connexion de qui le tient.
    pub connexion: u64,
    /// Son pseudo.
    pub auteur: String,
    /// Ce qu'il lui reste.
    pub reste: Duration,
}

/// Les contrôles pris.
#[derive(Debug, Default)]
pub struct Verrous(Mutex<Registre>);

#[derive(Debug, Default)]
struct Registre {
    pris: BTreeMap<CibleVerrou, Pris>,
    /// Change avec eux : chaque joueur sait s'il a la dernière liste.
    version: u64,
}

impl Registre {
    /// Lève ceux qui sont finis.
    fn echoir(&mut self, t: Instant) {
        self.retirer(|_, p| p.fin <= t);
    }

    /// Ce contrôle est à un autre que `connexion`.
    fn est_a_un_autre(&self, cible: CibleVerrou, connexion: u64) -> bool {
        self.pris.get(&cible).is_some_and(|p| p.joueur.connexion != connexion)
    }

    /// Un autre que `connexion` tient quelque chose.
    fn d_un_autre(&self, connexion: u64) -> bool {
        self.pris.values().any(|p| p.joueur.connexion != connexion)
    }

    fn retirer(&mut self, si: impl Fn(CibleVerrou, &Pris) -> bool) -> bool {
        let avant = self.pris.len();
        self.pris.retain(|n, p| !si(*n, p));
        let change = self.pris.len() < avant;
        self.version += u64::from(change);
        change
    }
}

/// La formation `n` et toutes celles au-dessus d'elle, dans l'ordre.
fn chaine(vue: &VueOrganigramme, n: u32) -> impl Iterator<Item = &FormationVue> {
    let formation = move |n: u32| vue.formations.binary_search_by_key(&n, |(_, f)| f.numero).ok();
    // Borné : un cycle (impossible, refusé au rattachement) ne bouclerait pas.
    std::iter::successors(formation(n), move |&k| formation(vue.formations[k].1.parent?))
        .take(vue.formations.len())
        .map(|k| &vue.formations[k].1)
}

impl Armee {
    /// Cette cible existe et peut se prendre.
    fn existe(&self, cible: CibleVerrou) -> bool {
        match cible {
            CibleVerrou::Regiment(n) => {
                chaine(&self.organigramme, n).next().is_some_and(|f| f.echelon == Echelon::Regiment && !f.dissoute)
            }
            CibleVerrou::Groupement(n) => self.groupement(n).is_some(),
        }
    }

    pub(super) fn groupement(&self, n: u32) -> Option<&GroupementVue> {
        let liste = &self.groupements.1;
        liste.binary_search_by_key(&n, |g| g.numero).ok().map(|k| &liste[k])
    }

    /// Les unités que tient `cible`.
    fn unites(&self, cible: CibleVerrou) -> Vec<u32> {
        match cible {
            CibleVerrou::Regiment(n) => self.sous(n),
            CibleVerrou::Groupement(n) => self.groupement(n).map_or(Vec::new(), |g| g.unites.cases().collect()),
        }
    }

    /// Les unités de la formation `n`, subordonnées comprises.
    fn sous(&self, n: u32) -> Vec<u32> {
        let sous = |f: &&(u64, FormationVue)| chaine(&self.organigramme, f.1.numero).any(|x| x.numero == n);
        self.organigramme.formations.iter().filter(sous).flat_map(|(_, f)| f.membres.cases()).collect()
    }

    /// Tout ce qui tiendrait l'une de ces unités, une fois pris : ses formations, et son groupement.
    fn tenants(&self, unites: &[u32]) -> BTreeSet<CibleVerrou> {
        let formations = self.organigramme.formations.iter().filter(|(_, f)| a_l_un(&f.membres, unites));
        let au_dessus = formations.flat_map(|(_, f)| chaine(&self.organigramme, f.numero));
        let regiments = au_dessus.map(|f| CibleVerrou::Regiment(f.numero));
        let groupements = self.groupements.1.iter().filter(|g| a_l_un(&g.unites, unites));
        regiments.chain(groupements.map(|g| CibleVerrou::Groupement(g.numero))).collect()
    }
}

/// L'une de ces unités en fait partie.
fn a_l_un(membres: &Plages, unites: &[u32]) -> bool {
    unites.iter().any(|u| membres.contient(*u))
}

/// Le groupement que ce geste change, autre que ceux de ses unités.
fn change(g: &Regroupement, groupements: &[GroupementVue]) -> Option<CibleVerrou> {
    let n = match g {
        Regroupement::Rejoindre { nom } => groupements.iter().find(|x| x.nom == *nom)?.numero,
        Regroupement::Dissoudre { groupement } | Regroupement::Renommer { groupement, .. } => *groupement,
        Regroupement::Quitter => return None,
    };
    Some(CibleVerrou::Groupement(n))
}

impl Verrous {
    fn registre(&self, t: Instant) -> MutexGuard<'_, Registre> {
        let mut r = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        r.echoir(t);
        r
    }

    /// Le joueur `connexion` prend la cible, ou la renouvelle ; `false` : une de ses unités est à un autre, ou elle n'existe
    /// pas.
    pub(super) fn prendre(&self, cible: CibleVerrou, joueur: Joueur, armee: &Armee, t: Instant) -> bool {
        let connexion = joueur.connexion;
        let mut r = self.registre(t);
        if !armee.existe(cible) || (r.pris.len() >= MAX_VERROUS && !r.pris.contains_key(&cible)) {
            return false;
        }
        if r.d_un_autre(connexion) {
            let tenants = armee.tenants(&armee.unites(cible));
            if r.est_a_un_autre(cible, connexion) || tenants.iter().any(|c| r.est_a_un_autre(*c, connexion)) {
                return false;
            }
        }
        r.pris.insert(cible, Pris { joueur, fin: t + Duration::from_secs(u64::from(DUREE_VERROU)) });
        r.version += 1;
        let siens: Vec<(Instant, CibleVerrou)> =
            r.pris.iter().filter(|(_, p)| p.joueur.connexion == connexion).map(|(c, p)| (p.fin, *c)).collect();
        if siens.len() > PAR_JOUEUR
            && let Some(&(_, ancien)) = siens.iter().filter(|(_, c)| *c != cible).min()
        {
            r.pris.remove(&ancien);
        }
        true
    }

    /// Le joueur `connexion` rend la cible, si elle est à lui.
    pub(super) fn rendre(&self, cible: CibleVerrou, connexion: u64) {
        self.registre(Instant::now()).retirer(|c, p| c == cible && p.joueur.connexion == connexion);
    }

    /// Le joueur `connexion` s'en va : ce qu'il tenait est à tous.
    pub(super) fn partir(&self, connexion: u64) {
        self.registre(Instant::now()).retirer(|_, p| p.joueur.connexion == connexion);
    }

    /// L'administrateur lève ce contrôle ; `false` : il n'y en a pas.
    pub fn liberer(&self, cible: CibleVerrou) -> bool {
        self.registre(Instant::now()).retirer(|c, _| c == cible)
    }

    /// Les contrôles pris.
    pub fn liste(&self) -> Vec<VerrouPris> {
        let t = Instant::now();
        let vu = |(&cible, p): (&CibleVerrou, &Pris)| VerrouPris {
            cible,
            connexion: p.joueur.connexion,
            auteur: p.joueur.auteur.clone(),
            reste: p.fin.saturating_duration_since(t),
        };
        self.registre(t).pris.iter().map(vu).collect()
    }

    /// Cet ordre touche-t-il ce qu'un autre que son auteur a pris ? Ceux à qui il s'adresse, la formation à laquelle il les
    /// rattacherait, le groupement qu'il changerait. Le serveur (origine 0) commande toujours.
    pub(super) fn interdit(&self, ordre: &OrdreRecu, armee: &Armee, t: Instant) -> bool {
        let r = self.registre(t);
        if ordre.origine == 0 || !r.d_un_autre(ordre.origine) {
            return false;
        }
        let a_un_autre = |c: CibleVerrou| r.est_a_un_autre(c, ordre.origine);
        let sous_un_autre =
            |n: u32| chaine(&armee.organigramme, n).any(|f| a_un_autre(CibleVerrou::Regiment(f.numero)));
        let tenues = |unites: &[u32]| armee.tenants(unites).into_iter().any(a_un_autre);
        let vises = match &ordre.cible {
            Cible::Formation(n) => sous_un_autre(*n) || tenues(&armee.sous(*n)),
            Cible::Unites(unites) => tenues(unites),
        };
        vises
            || match &ordre.consigne {
                Consigne::Rattacher { formation } => sous_un_autre(*formation),
                Consigne::Grouper(g) => change(g, &armee.groupements.1).is_some_and(a_un_autre),
                _ => false,
            }
    }

    /// La liste, si le joueur `connexion` n'a pas la dernière (`version`).
    pub(super) fn nouvelle(&self, connexion: u64, version: &mut u64, t: Instant) -> Option<ServerMessage> {
        let r = self.registre(t);
        if r.version == *version {
            return None;
        }
        *version = r.version;
        let vu = |(&cible, p): (&CibleVerrou, &Pris)| VerrouVue {
            cible,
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

    /// Deux groupements : des unités du régiment 1 et du groupe 4, et d'autres du régiment 6.
    fn groupements() -> Vec<GroupementVue> {
        let g = |numero, nom: &str, unites: [u32; 2]| GroupementVue {
            numero,
            nom: nom.into(),
            unites: Plages::depuis(unites),
        };
        vec![g(1, "Armada", [13, 20]), g(2, "Brest", [40, 90])]
    }

    fn armee() -> Armee {
        Armee { organigramme: Arc::new(organigramme()), groupements: Arc::new((1, groupements())) }
    }

    fn prendre_le_groupement(v: &Verrous, n: u32, connexion: u64, t: Instant) -> bool {
        let joueur = Joueur { connexion, auteur: format!("Joueur {connexion}"), couleur: connexion as u16 };
        v.prendre(CibleVerrou::Groupement(n), joueur, &armee(), t)
    }

    #[test]
    fn un_groupement_se_prend_comme_un_regiment() {
        let (v, t) = (Verrous::default(), Instant::now());
        assert!(!prendre_le_groupement(&v, 9, 7, t), "il n'existe pas");
        assert!(prendre_le_groupement(&v, 1, 7, t));
        for cible in [Cible::Unites(vec![13]), Cible::Unites(vec![20, 99]), Cible::Formation(4), Cible::Formation(1)] {
            assert!(interdit(&v, 8, cible.clone(), Consigne::Tenir, t), "{cible:?}");
            assert!(!interdit(&v, 7, cible, Consigne::Tenir, t));
        }
        assert!(!interdit(&v, 8, Cible::Unites(vec![10]), Consigne::Tenir, t), "du même régiment, pas du groupement");
        // Ni y entrer, ni le dissoudre, ni le renommer.
        let grouper = |g| interdit(&v, 8, Cible::Unites(vec![]), Consigne::Grouper(g), t);
        assert!(grouper(Regroupement::Rejoindre { nom: "Armada".into() }));
        assert!(!grouper(Regroupement::Rejoindre { nom: "Brest".into() }));
        assert!(grouper(Regroupement::Dissoudre { groupement: 1 }));
        assert!(!grouper(Regroupement::Dissoudre { groupement: 2 }));
        assert!(grouper(Regroupement::Renommer { groupement: 1, nom: "Autre".into() }));
    }

    #[test]
    fn deux_joueurs_ne_tiennent_pas_la_meme_unite() {
        let (v, t) = (Verrous::default(), Instant::now());
        assert!(prendre_le_groupement(&v, 1, 7, t));
        assert!(!prendre(&v, 1, 8, t), "le groupement a une de ses unités");
        assert!(prendre(&v, 1, 7, t), "à lui, les deux");
        assert!(prendre(&v, 6, 8, t));
        assert!(!prendre_le_groupement(&v, 2, 7, t), "le régiment 6 est à un autre");
        assert!(prendre_le_groupement(&v, 2, 8, t));
    }

    fn prendre(v: &Verrous, regiment: u32, connexion: u64, t: Instant) -> bool {
        let joueur = Joueur { connexion, auteur: format!("Joueur {connexion}"), couleur: connexion as u16 };
        v.prendre(CibleVerrou::Regiment(regiment), joueur, &armee(), t)
    }

    fn interdit(v: &Verrous, origine: u64, cible: Cible, consigne: Consigne, t: Instant) -> bool {
        v.interdit(&OrdreRecu { origine, cible, consigne }, &armee(), t)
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
        v.rendre(CibleVerrou::Regiment(1), 7);
        assert!(!prendre(&v, 1, 7, apres(501)), "on ne rend que le sien");
        v.partir(8);
        assert!(prendre(&v, 1, 7, apres(502)), "parti");
        assert!(v.liberer(CibleVerrou::Regiment(1)) && !v.liberer(CibleVerrou::Regiment(1)));
        assert!(!prendre(&v, 2, 7, t) && !prendre(&v, 99, 7, t), "pas un régiment");
    }

    #[test]
    fn au_dela_le_plus_ancien_est_rendu() {
        let (v, t) = (Verrous::default(), Instant::now());
        for (k, regiment) in [5, 1, 6, 7].into_iter().enumerate() {
            assert!(prendre(&v, regiment, 7, t + Duration::from_secs(k as u64)));
        }
        let pris: Vec<CibleVerrou> = v.liste().iter().map(|x| x.cible).collect();
        assert_eq!((pris.len(), pris), (PAR_JOUEUR, [1, 6, 7].map(CibleVerrou::Regiment).to_vec()));
    }

    #[test]
    fn chacun_a_la_liste_quand_elle_change() {
        let (v, t, mut a, mut b) = (Verrous::default(), Instant::now(), 0, 0);
        assert_eq!(v.nouvelle(7, &mut a, t), None, "aucun à la connexion");
        assert!(prendre(&v, 1, 7, t));
        let vu = |a_moi| {
            let verrou = VerrouVue {
                cible: CibleVerrou::Regiment(1),
                auteur: "Joueur 7".into(),
                couleur: 7,
                reste: DUREE_VERROU,
                a_moi,
            };
            Some(ServerMessage::Verrous { verrous: vec![verrou] })
        };
        assert_eq!((v.nouvelle(7, &mut a, t), v.nouvelle(8, &mut b, t)), (vu(true), vu(false)));
        assert_eq!(v.nouvelle(7, &mut a, t), None);
        let fin = t + Duration::from_secs(u64::from(DUREE_VERROU));
        assert_eq!(v.nouvelle(8, &mut b, fin), Some(ServerMessage::Verrous { verrous: vec![] }), "à son terme");
    }
}
