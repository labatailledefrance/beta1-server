//! Groupements tactiques (D-01) : des unités, des aéronefs et des navires de toute provenance, réunis par les joueurs sous
//! un nom ([`Regroupement`]).
//!
//! Un groupement n'est pas une formation : il ne change ni l'organigramme, ni l'ordre de personne. Ses membres gardent leur
//! chef ; le joueur qui commande un groupement commande ses unités. Analogie : des étiquettes posées sur des machines, à
//! côté de l'arbre qui dit à qui elles sont.
//!
//! Chacun est d'un seul groupement à la fois. Un groupement sans personne disparaît ; un numéro ne ressert jamais.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::protocol::{GroupementVue, MAX_GROUPEMENTS, MAX_UNITES_GROUPEMENT, Plages, Regroupement, nom_valide};

use crate::aeronefs::Aeronef;
use crate::app::{Phase, Tick, a_son_tour, secondes};
use crate::etat::Inscrire as _;
use crate::etat::format::sauver_struct;
use crate::horaire;
use crate::navires::Navire;
use crate::unites::{ReceptionOrdres, Unite};

/// Période où les groupements oublient ceux qui ne sont plus là (ticks) : 1 s.
const PERIODE: u64 = secondes(1);

/// Un joueur change les groupements (phase Entrees).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Regrouper {
    /// À qui il s'adresse : des numéros connus.
    pub unites: Vec<u32>,
    /// Ce qui change.
    pub geste: Regroupement,
}

/// Un groupement.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Groupement {
    /// Son nom, à lui seul.
    nom: String,
    /// Ses membres.
    unites: BTreeSet<u32>,
}

/// Les groupements, par leur numéro.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct Groupements {
    liste: BTreeMap<u32, Groupement>,
    /// Numéro du dernier créé.
    dernier: u32,
    /// Tick du dernier changement que voient les clients.
    version: u64,
}

sauver_struct!(Groupement { nom, unites });
sauver_struct!(Groupements { liste, dernier, version });

impl Groupements {
    /// Change avec [`Self::vues`] ; 0 tant qu'il n'y en a pas eu.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Ce que les clients en voient.
    pub fn vues(&self) -> Vec<GroupementVue> {
        let vue = |(&numero, g): (&u32, &Groupement)| GroupementVue {
            numero,
            nom: g.nom.clone(),
            unites: Plages::depuis(g.unites.iter().copied()),
        };
        self.liste.iter().map(vue).collect()
    }

    fn du_nom(&self, nom: &str) -> Option<u32> {
        self.liste.iter().find(|(_, g)| g.nom == nom).map(|(&n, _)| n)
    }

    /// Ils quittent leur groupement, sauf `garde` ; vide, il disparaît.
    fn quitter(&mut self, unites: &[u32], garde: Option<u32>) {
        for (_, g) in self.liste.iter_mut().filter(|(n, _)| Some(**n) != garde) {
            unites.iter().for_each(|u| {
                g.unites.remove(u);
            });
        }
        self.liste.retain(|_, g| !g.unites.is_empty());
    }

    /// Ils rejoignent le groupement de ce nom, créé au besoin ; ceux qui n'y ont plus de place restent où ils sont.
    fn rejoindre(&mut self, unites: &[u32], nom: &str) {
        let ancien = self.du_nom(nom);
        if !nom_valide(nom) || (ancien.is_none() && self.liste.len() >= MAX_GROUPEMENTS) {
            return;
        }
        let mut membres = ancien.and_then(|n| self.liste.get(&n)).map(|g| g.unites.clone()).unwrap_or_default();
        let place = MAX_UNITES_GROUPEMENT.saturating_sub(membres.len());
        let venus: Vec<u32> = unites.iter().copied().filter(|u| !membres.contains(u)).take(place).collect();
        if venus.is_empty() {
            return;
        }
        self.quitter(&venus, ancien);
        membres.extend(venus);
        let n = ancien.unwrap_or_else(|| {
            self.dernier += 1;
            self.dernier
        });
        self.liste.insert(n, Groupement { nom: nom.to_owned(), unites: membres });
    }

    fn appliquer(&mut self, r: &Regrouper) {
        match &r.geste {
            Regroupement::Rejoindre { nom } => self.rejoindre(&r.unites, nom),
            Regroupement::Quitter => self.quitter(&r.unites, None),
            Regroupement::Dissoudre { groupement } => {
                self.liste.remove(groupement);
            }
            Regroupement::Renommer { groupement, nom } => {
                let libre = nom_valide(nom) && self.du_nom(nom).is_none();
                if let Some(g) = self.liste.get_mut(groupement).filter(|_| libre) {
                    g.nom.clone_from(nom);
                }
            }
        }
    }
}

/// Plugin des groupements.
pub struct GroupementsPlugin;

impl Plugin for GroupementsPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Groupements>("groupements");
        app.init_resource::<Groupements>()
            .add_message::<Regrouper>()
            .add_systems(FixedUpdate, regrouper.in_set(Phase::Entrees).after(ReceptionOrdres));
    }
}

/// Les gestes des joueurs, dans l'ordre de réception ; une fois par seconde, ceux qui ne sont plus là s'oublient.
fn regrouper(
    tick: Res<Tick>,
    mut lus: MessageReader<Regrouper>,
    (unites, aeronefs, navires): (Query<&Unite>, Query<&Aeronef>, Query<&Navire>),
    mut groupements: ResMut<Groupements>,
) {
    let menage = a_son_tour(tick.0, PERIODE, horaire::GROUPEMENTS) && !groupements.liste.is_empty();
    if lus.is_empty() && !menage {
        return;
    }
    let mut apres = groupements.clone();
    lus.read().for_each(|r| apres.appliquer(r));
    if menage {
        let numeros = unites.iter().map(|u| u.numero).chain(aeronefs.iter().map(|a| a.numero));
        let la: BTreeSet<u32> = numeros.chain(navires.iter().map(|n| n.numero)).collect();
        apres.liste.values_mut().for_each(|g| g.unites.retain(|u| la.contains(u)));
        apres.liste.retain(|_, g| !g.unites.is_empty());
    }
    if apres != *groupements {
        apres.version = tick.0.max(1);
        *groupements = apres;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apres(g: &mut Groupements, unites: &[u32], geste: Regroupement) -> Vec<(u32, String, Vec<u32>)> {
        g.appliquer(&Regrouper { unites: unites.to_vec(), geste });
        g.vues().into_iter().map(|v| (v.numero, v.nom, v.unites.cases().collect())).collect()
    }

    fn rejoindre(nom: &str) -> Regroupement {
        Regroupement::Rejoindre { nom: nom.into() }
    }

    #[test]
    fn chacun_est_d_un_seul_groupement() {
        let mut g = Groupements::default();
        apres(&mut g, &[1, 2, 3], rejoindre("Armada"));
        // Le même nom : ils s'y ajoutent, d'une provenance ou d'une autre.
        assert_eq!(apres(&mut g, &[900], rejoindre("Armada")), [(1, "Armada".into(), vec![1, 2, 3, 900])]);
        assert_eq!(
            apres(&mut g, &[3, 4], rejoindre("Brest")),
            [(1, "Armada".into(), vec![1, 2, 900]), (2, "Brest".into(), vec![3, 4])]
        );
        // Vide, il disparaît ; son numéro ne ressert pas.
        assert_eq!(apres(&mut g, &[3, 4], Regroupement::Quitter), [(1, "Armada".into(), vec![1, 2, 900])]);
        assert_eq!(apres(&mut g, &[5], rejoindre("Brest"))[1].0, 3);
        assert_eq!(apres(&mut g, &[], Regroupement::Dissoudre { groupement: 1 }), [(3, "Brest".into(), vec![5])]);
    }

    #[test]
    fn un_nom_est_a_un_seul() {
        let mut g = Groupements::default();
        apres(&mut g, &[1], rejoindre("Armada"));
        apres(&mut g, &[2], rejoindre("Brest"));
        let renommer = |nom: &str| Regroupement::Renommer { groupement: 2, nom: nom.into() };
        assert_eq!(apres(&mut g, &[], renommer("Armada"))[1].1, "Brest");
        assert_eq!(apres(&mut g, &[], renommer(" bord"))[1].1, "Brest");
        assert_eq!(apres(&mut g, &[], renommer("Lannion"))[1].1, "Lannion");
        assert!(apres(&mut g, &[7], rejoindre("")).iter().all(|x| !x.2.contains(&7)));
    }

    #[test]
    fn un_groupement_plein_n_en_prend_plus() {
        let mut g = Groupements::default();
        apres(&mut g, &[9000], rejoindre("Brest"));
        let beaucoup: Vec<u32> = (0..MAX_UNITES_GROUPEMENT as u32 - 1).collect();
        apres(&mut g, &beaucoup, rejoindre("Armada"));
        let v = apres(&mut g, &[8000, 9000], rejoindre("Armada"));
        assert_eq!(v.iter().map(|x| (x.0, x.2.len())).collect::<Vec<_>>(), [(1, 1), (2, MAX_UNITES_GROUPEMENT)]);
    }

    #[test]
    fn leur_nombre_est_borne() {
        let mut g = Groupements::default();
        for n in 0..=MAX_GROUPEMENTS as u32 {
            apres(&mut g, &[n], rejoindre(&format!("n{n}")));
        }
        assert_eq!(g.liste.len(), MAX_GROUPEMENTS);
    }
}
