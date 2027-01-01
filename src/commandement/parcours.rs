//! Parcours (D-02) : des points de passage à rejoindre l'un après l'autre, une fois ou en
//! boucle (une patrouille à terre ou en mer).
//!
//! Un parcours est **un seul ordre**, tenu ici et pas dans les unités : le chef les envoie à un
//! point par un `Rejoindre` ordinaire, puis au suivant quand elles y sont. Comme un orchestrateur
//! qui déroule un déploiement par étapes : il attend que l'étape soit prête, mais pas sans fin.
//! Les derniers ont [`ATTENTE`] après l'arrivée du premier ; passé ce délai, ils rattrapent en
//! chemin. Une formation garde d'un point à l'autre la disposition de son dernier déplacement ([`super::serrer`]). Une unité à sec ou sans chemin ne bloque donc pas les autres.
//!
//! Les domaines disent eux-mêmes qui est arrivé ([`Marche`], écrit dans [`Releve`]).
//!
//! Tout autre ordre, donné à elle ou au-dessus d'elle, fait quitter le parcours à une unité.
//! Les aéronefs suivent le leur eux-mêmes, chacun pour soi ([`crate::aeronefs::passages`]).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::DerefMut;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, Disposition, Parcours};

use super::constitues::Constitues;
use super::montee::Sieges;
use super::serrer::Terrain;
use super::{Cible, Membres, OrdreRecu, Organigramme};
use crate::aeronefs::Aeronef;
use crate::aeronefs::passages::Passages;
use crate::app::{Tick, a_son_tour, secondes};
use crate::horaire;
use crate::unites::{Mobile, OrdreJoueur, Unite};

/// Période du suivi des parcours.
const PERIODE: u64 = secondes(1);
/// Attente au plus des derniers à chaque point, depuis l'arrivée du premier.
pub const ATTENTE: u64 = secondes(60);

/// Où l'on en est d'un parcours.
#[derive(Debug, Clone, PartialEq)]
pub struct Etapes {
    /// Ses points.
    pub parcours: Parcours,
    /// Rang du point où l'on va.
    pub etape: usize,
}

impl Etapes {
    /// Le point où l'on va.
    pub fn but(&self) -> Option<Pos> {
        self.parcours.points.get(self.etape).copied()
    }

    /// Le point suivant ; du dernier, on revient au premier.
    pub fn passer(&mut self) {
        self.etape = (self.etape + 1) % self.parcours.points.len().max(1);
    }

    /// Il mène plus loin que le point où l'on va.
    pub fn continue_apres(&self) -> bool {
        self.parcours.boucle || self.etape + 1 < self.parcours.points.len()
    }

    /// Points après celui où l'on va, dans l'ordre ; en boucle, jusqu'à celui d'avant.
    pub fn suite(&self) -> Parcours {
        let (avant, apres) = self.parcours.points.split_at(self.etape.min(self.parcours.points.len()));
        let mut points = apres.get(1..).unwrap_or_default().to_vec();
        if self.parcours.boucle {
            points.extend(avant);
        }
        Parcours { points, boucle: self.parcours.boucle }
    }
}

/// Un parcours suivi.
#[derive(Debug, Clone, PartialEq)]
pub struct Suivi {
    /// Qui le suit : une formation, ou des unités et des navires.
    pub cible: Cible,
    /// Ses points, et celui où ils vont.
    pub etapes: Etapes,
    /// Tick où ils y ont été envoyés.
    pub depuis: u64,
    /// Tick où l'on a vu arriver le premier.
    pub premier: Option<u64>,
}

/// Parcours suivis, dans l'ordre où ils ont été donnés.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct ParcoursSuivis(pub Vec<Suivi>);

crate::etat::format::sauver_enum!(Cible { Unites(unites), Formation(formation) });

crate::etat::format::sauver_struct!(Etapes { parcours, etape });
crate::etat::format::sauver_struct!(Suivi { cible, etapes, depuis, premier });
crate::etat::format::sauver_newtype!(ParcoursSuivis);

/// Où en est une unité ou un navire envoyé à un point ; qui a un autre ordre n'en écrit pas.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marche {
    /// Son numéro.
    pub numero: u32,
    /// Arrivé, ou sans chemin : il n'ira pas plus loin.
    pub arrivee: bool,
}

/// Écriture des [`Marche`] par chaque domaine, juste avant que le chef les lise ; seulement quand
/// un parcours est suivi, une fois par seconde.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Releve;

/// Condition de [`Releve`].
pub(super) fn a_relever(tick: Res<Tick>, suivis: Res<ParcoursSuivis>) -> bool {
    a_son_tour(tick.0, PERIODE, horaire::PARCOURS) && !suivis.0.is_empty()
}

/// Suite du parcours de chaque unité et de chaque navire qui en suit un, montrée au client avec
/// son itinéraire.
#[derive(Resource, Debug, Clone, Default)]
pub struct Suites(pub Arc<BTreeMap<u32, Arc<Parcours>>>);

/// Ce que le chef lit de ses troupes : l'effectif, les positions, les véhicules, et qui est arrivé parmi celles
/// en route vers un point.
struct Troupes {
    membres: Membres,
    positions: BTreeMap<u32, Pos>,
    vehicules: BTreeSet<u32>,
    arrivees: BTreeMap<u32, bool>,
}

/// Ordres à des unités : (destinataires, consigne).
type Sortie = Vec<(Vec<u32>, Consigne)>;

impl ParcoursSuivis {
    /// Un ordre reçu : ses destinataires quittent leur parcours ; s'il en donne un nouveau, il
    /// est noté, et l'ordre rendu est de rejoindre son premier point. `connus` : numéros des
    /// unités et des navires, seuls à suivre un parcours. `None` : l'ordre ne change rien d'autre.
    pub(super) fn prendre(
        &mut self,
        r: &OrdreRecu,
        o: &Organigramme,
        membres: &Membres,
        connus: &BTreeSet<u32>,
        tick: u64,
    ) -> Option<OrdreRecu> {
        // Détachées ou rattachées, elles gardent leur ordre en cours ; leur consigne de tir et leur groupement n'en sont
        // pas.
        if matches!(
            r.consigne,
            Consigne::Detacher | Consigne::Rattacher { .. } | Consigne::Tirer(_) | Consigne::Grouper(_)
        ) {
            return None;
        }
        let mut cible = r.cible.clone();
        if let Consigne::Parcourir(_) = r.consigne {
            let personne = match &mut cible {
                Cible::Unites(l) => {
                    l.retain(|u| connus.contains(u));
                    l.is_empty()
                }
                Cible::Formation(n) => !o.unites(*n, membres).iter().any(|u| connus.contains(u)),
            };
            if personne {
                return None;
            }
        }
        self.quitter(&cible, o, membres);
        let Consigne::Parcourir(p) = &r.consigne else { return None };
        let but = *p.points.first()?;
        let etapes = Etapes { parcours: p.clone(), etape: 0 };
        self.0.push(Suivi { cible: cible.clone(), etapes, depuis: tick, premier: None });
        let consigne = match cible {
            Cible::Formation(n) => Consigne::Former { but, disposition: o.disposition(n) },
            Cible::Unites(_) => Consigne::Rejoindre { but },
        };
        Some(OrdreRecu { origine: r.origine, cible, consigne })
    }

    /// L'unité `numero`, membre de `formation`, suit un parcours qui la mènera plus loin que le point où elle va.
    pub fn continue_apres(&self, o: &Organigramme, numero: u32, formation: u32) -> bool {
        self.0.iter().filter(|s| s.etapes.continue_apres()).any(|s| match &s.cible {
            Cible::Unites(l) => l.contains(&numero),
            Cible::Formation(n) => o.suit(numero) && o.obeit(formation, *n),
        })
    }

    /// `cible` reçoit un autre ordre : elle ne suit plus de parcours, ni ce qui est sous elle.
    fn quitter(&mut self, cible: &Cible, o: &Organigramme, membres: &Membres) {
        if self.0.is_empty() {
            return;
        }
        let (formations, unites): (Vec<u32>, BTreeSet<u32>) = match cible {
            Cible::Formation(n) => (o.sous(*n), o.unites(*n, membres).into_iter().collect()),
            Cible::Unites(l) => (Vec::new(), l.iter().copied().collect()),
        };
        self.0.retain_mut(|s| match &mut s.cible {
            Cible::Formation(n) => !formations.contains(n),
            Cible::Unites(l) => {
                l.retain(|u| !unites.contains(u));
                !l.is_empty()
            }
        });
    }
}

impl Suivi {
    /// Numéros de ceux qui le suivent.
    fn troupe(&self, o: &Organigramme, membres: &Membres) -> Vec<u32> {
        match &self.cible {
            Cible::Unites(l) => l.clone(),
            Cible::Formation(n) => o.obeissantes(*n, membres),
        }
    }

    /// Envoie la troupe au point suivant si elle est prête. `false` : le parcours est fini, le
    /// dernier point n'étant plus qu'un ordre de rejoindre, ou plus personne ne le suit. L'organigramme
    /// n'est marqué changé que si un ordre part : sa vue se refait alors.
    fn avancer(
        &mut self,
        tick: u64,
        o: &mut impl DerefMut<Target = Organigramme>,
        t: &Troupes,
        sortie: &mut Sortie,
    ) -> bool {
        // Envoyée à ce tick même : ses unités n'ont pas encore l'ordre.
        if self.depuis == tick {
            return true;
        }
        let etats: Vec<bool> = self.troupe(o, &t.membres).iter().filter_map(|u| t.arrivees.get(u).copied()).collect();
        if etats.is_empty() {
            return false;
        }
        if !etats.contains(&true) {
            self.premier = None;
            return true;
        }
        let premier = *self.premier.get_or_insert(tick);
        if etats.contains(&false) && tick - premier < ATTENTE {
            return true;
        }
        self.etapes.passer();
        (self.depuis, self.premier) = (tick, None);
        let Some(but) = self.etapes.but() else { return false };
        let consigne = Consigne::Rejoindre { but };
        match &self.cible {
            Cible::Unites(l) => sortie.push((l.clone(), consigne)),
            Cible::Formation(n) => match o.disposition(*n) {
                Disposition::Etendue => o.descendre(*n, &consigne, tick, &t.membres, &t.positions, sortie),
                serree => {
                    let terrain = Terrain { positions: &t.positions, vehicules: &t.vehicules };
                    o.serrer(*n, (but, serree), tick, &t.membres, &terrain, sortie);
                }
            },
        }
        self.etapes.continue_apres()
    }
}

/// Une fois par seconde, envoie au point suivant les troupes prêtes.
pub(super) fn avancer(
    tick: Res<Tick>,
    mut suivis: ResMut<ParcoursSuivis>,
    mut organigramme: ResMut<Organigramme>,
    (unites, constitues, sieges): (Query<(&Unite, Option<&Mobile>)>, Constitues, Sieges),
    mut marches: MessageReader<Marche>,
    mut ordres: MessageWriter<OrdreJoueur>,
) {
    let arrivees: BTreeMap<u32, bool> = marches.read().map(|m| (m.numero, m.arrivee)).collect();
    if !a_son_tour(tick.0, PERIODE, horaire::PARCOURS) || suivis.0.is_empty() {
        return;
    }
    let (membres, positions) = constitues.effectifs(&unites);
    let troupes = Troupes { membres, positions, vehicules: sieges.vehicules().collect(), arrivees };
    let mut sortie = Sortie::new();
    // Marqués changés seulement s'ils changent : leur vue se refait alors ([`montrer`]).
    let mut suite = suivis.clone();
    suite.0.retain_mut(|s| s.avancer(tick.0, &mut organigramme, &troupes, &mut sortie));
    suivis.set_if_neq(suite);
    ordres.write_batch(sortie.into_iter().map(|(unites, consigne)| OrdreJoueur { origine: 0, unites, consigne }));
}

/// Refait les [`Suites`] quand un parcours ou l'organigramme a changé ; ceux des aéronefs compris.
pub(super) fn montrer(
    suivis: Res<ParcoursSuivis>,
    organigramme: Res<Organigramme>,
    (unites, constitues): (Query<(&Unite, Option<&Mobile>)>, Constitues),
    aeronefs: Query<(&Aeronef, Ref<Passages>)>,
    mut suites: ResMut<Suites>,
) {
    let change = suivis.is_changed() || organigramme.is_changed() || aeronefs.iter().any(|(_, p)| p.is_changed());
    let suite = |p: &Passages| p.0.as_ref().map(Etapes::suite).filter(|s| !s.points.is_empty());
    let volent = || aeronefs.iter().filter_map(|(a, p)| Some((a.numero, Arc::new(suite(&p)?))));
    if !change || (suivis.0.is_empty() && suites.0.is_empty() && volent().next().is_none()) {
        return;
    }
    let (membres, _) = constitues.effectifs(&unites);
    let mut par_unite: BTreeMap<u32, Arc<Parcours>> = volent().collect();
    for s in &suivis.0 {
        let suite = Arc::new(s.etapes.suite());
        par_unite.extend(s.troupe(&organigramme, &membres).into_iter().map(|u| (u, suite.clone())));
    }
    suites.0 = Arc::new(par_unite);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commandement::Formation;
    use beta1_common::catalogue::Echelon;
    use beta1_common::geo::TileId;

    fn suivi(etape: usize, boucle: bool) -> Suivi {
        let ici = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };
        let points = (0..4).map(|k| ici.offset([k as f32 * 10.0, 0.0])).collect();
        let parcours = Parcours { points, boucle };
        Suivi { cible: Cible::Unites(vec![1]), etapes: Etapes { parcours, etape }, depuis: 0, premier: None }
    }

    #[test]
    fn suite_du_parcours() {
        let x = |s: Suivi| s.etapes.suite().points.iter().map(|p| p.local[0]).collect::<Vec<_>>();
        assert_eq!(x(suivi(0, false)), [10.0, 20.0, 30.0]);
        assert!(x(suivi(3, false)).is_empty());
        // En boucle, on repasse par les premiers.
        assert_eq!(x(suivi(2, true)), [30.0, 0.0, 10.0]);
    }

    /// Étape après le passage du chef à `tick`, les unités dans l'état `arrivees` ; `None` : fini.
    fn passer(s: &mut Suivi, tick: u64, arrivees: &[(u32, bool)], sortie: &mut Sortie) -> Option<usize> {
        let t = Troupes {
            membres: Membres::new(),
            positions: BTreeMap::new(),
            vehicules: BTreeSet::new(),
            arrivees: arrivees.iter().copied().collect(),
        };
        s.avancer(tick, &mut Box::<Organigramme>::default(), &t, sortie).then_some(s.etapes.etape)
    }

    #[test]
    fn les_derniers_sont_attendus_mais_pas_sans_fin() {
        let mut s = suivi(0, true);
        s.cible = Cible::Unites(vec![1, 2]);
        let mut sortie = Sortie::new();
        assert_eq!(passer(&mut s, 0, &[(1, true), (2, true)], &mut sortie), Some(0), "ordre donné à ce tick");
        assert_eq!(passer(&mut s, 20, &[(1, false), (2, false)], &mut sortie), Some(0));
        assert_eq!(passer(&mut s, 40, &[(1, true), (2, false)], &mut sortie), Some(0));
        assert_eq!(passer(&mut s, 40 + ATTENTE - 20, &[(1, true), (2, false)], &mut sortie), Some(0));
        assert!(sortie.is_empty());
        assert_eq!(passer(&mut s, 40 + ATTENTE, &[(1, true), (2, false)], &mut sortie), Some(1));
        assert_eq!(sortie, [(vec![1, 2], Consigne::Rejoindre { but: s.etapes.parcours.points[1] })]);
        // Tous arrivés : aussitôt.
        assert_eq!(passer(&mut s, 60 + ATTENTE, &[(1, true), (2, true)], &mut sortie), Some(2));
        // Plus personne en route : fini.
        assert_eq!(passer(&mut s, 80 + ATTENTE, &[], &mut sortie), None);
    }

    /// Au dernier point d'un parcours, on n'ira pas plus loin ; en boucle, si.
    #[test]
    fn qui_ira_plus_loin() {
        let o = Organigramme::default();
        let suivis = |etape, boucle| ParcoursSuivis(vec![suivi(etape, boucle)]);
        assert!(suivis(2, false).continue_apres(&o, 1, 0) && suivis(3, true).continue_apres(&o, 1, 0));
        assert!(!suivis(3, false).continue_apres(&o, 1, 0) && !suivis(2, true).continue_apres(&o, 2, 0));
    }

    /// La section est en route : ses groupes vont aussi loin qu'elle, sauf l'unité ou le groupe qui a un ordre à lui.
    #[test]
    fn un_groupe_va_aussi_loin_que_sa_section() {
        let mut o = Organigramme::default();
        let (section, groupe) = ((Echelon::Section, Some(0)), (Echelon::Groupe, Some(1)));
        let echelons = [(Echelon::Compagnie, None), section, groupe, groupe];
        for (echelon, parent) in echelons {
            o.creer(Formation::neuve(None, echelon, parent, 1, 10.0));
        }
        o.propres.insert(11);
        o.formations.get_mut(&3).unwrap().propre = true;
        let mut s = suivi(0, false);
        s.cible = Cible::Formation(1);
        let suivis = ParcoursSuivis(vec![s]);
        let va = |numero, formation| suivis.continue_apres(&o, numero, formation);
        assert_eq!([va(10, 1), va(10, 2), va(11, 2), va(12, 3), va(13, 0)], [true, true, false, false, false]);
    }

    #[test]
    fn une_fois_ou_en_boucle() {
        let mut sortie = Sortie::new();
        let mut s = suivi(2, false);
        // Envoyée au dernier point, la troupe n'a plus qu'à le rejoindre.
        assert_eq!(passer(&mut s, 20, &[(1, true)], &mut sortie), None);
        assert_eq!(sortie, [(vec![1], Consigne::Rejoindre { but: s.etapes.parcours.points[3] })]);
        let mut s = suivi(3, true);
        assert_eq!(passer(&mut s, 20, &[(1, true)], &mut sortie), Some(0));
    }
}
