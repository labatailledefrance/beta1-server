//! Décomposition des ordres reçus à un tick, dans l'ordre de réception, en ordres à des unités (D-01).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::Echelon;
use beta1_common::formation::NORD;
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, Disposition};

use super::constitues::Constitues;
use super::montee::Sieges;
use super::parcours::ParcoursSuivis;
use super::serrer::Terrain;
use super::{Affectation, Cible, Membres, OrdreRecu, Organigramme, durable, retirer};
use crate::app::Tick;
use crate::groupements::Regrouper;
use crate::unites::{Mobile, OrdreJoueur, ReglerTir, Unite};

/// Ordres à des unités, dans l'ordre où elles les reçoivent.
type Sortie = Vec<(Vec<u32>, Consigne)>;

/// L'organigramme et ceux qui le composent, tels que les ordres du tick les changent l'un après l'autre.
struct EtatMajor<'a, 'w, 's> {
    tick: u64,
    organigramme: &'a mut Organigramme,
    constitues: &'a Constitues<'w, 's>,
    sieges: &'a Sieges<'w, 's>,
    membres: Membres,
    /// Position des unités au sol.
    positions: BTreeMap<u32, Pos>,
    /// Celles d'entre elles qui sont des véhicules.
    vehicules: BTreeSet<u32>,
    /// Tout ce qui peut être d'une formation.
    connues: BTreeSet<u32>,
    /// Changements de formation à demander.
    affectations: Vec<Affectation>,
    /// Consignes de tir à régler.
    reglages: Vec<ReglerTir>,
    /// Gestes sur les groupements tactiques.
    regroupements: Vec<Regrouper>,
}

impl EtatMajor<'_, '_, '_> {
    /// Ceux de `liste` qui peuvent être d'une formation.
    fn connues(&self, liste: &[u32]) -> Vec<u32> {
        liste.iter().copied().filter(|u| self.connues.contains(u)).collect()
    }

    /// Tous ceux à qui `cible` s'adresse, même sous un ordre propre.
    fn tous(&self, cible: &Cible) -> Vec<u32> {
        match cible {
            Cible::Formation(n) => self.organigramme.unites(*n, &self.membres),
            Cible::Unites(liste) => self.connues(liste),
        }
    }

    /// Consigne en cours de la formation `n`, si elle dure : ce que prend qui la rejoint.
    fn consigne_durable(&self, n: u32) -> Option<Consigne> {
        self.organigramme.formations.get(&n).map(|f| f.consigne.clone()).filter(durable)
    }

    fn ordonner(&mut self, n: u32, c: &Consigne, sortie: &mut Sortie) {
        self.organigramme.ordonner(n, c, self.tick, &self.membres, &self.positions, sortie);
    }

    /// La formation `n` va à `but`, dans cette `disposition` ; à la mer et en vol, il n'y en a pas.
    fn former(&mut self, n: u32, (but, disposition): (Pos, Disposition), sortie: &mut Sortie) {
        let formation = self.organigramme.formations.get(&n);
        let serree =
            formation.is_some_and(|f| f.echelon.a_terre() && !f.dissoute) && disposition != Disposition::Etendue;
        if !serree {
            self.ordonner(n, &Consigne::Rejoindre { but }, sortie);
            return;
        }
        let o = &mut *self.organigramme;
        o.liberer(n, &self.membres);
        if let Some(f) = o.formations.get_mut(&n) {
            f.propre = true;
        }
        let terrain = Terrain { positions: &self.positions, vehicules: &self.vehicules };
        o.serrer(n, (but, disposition), self.tick, &self.membres, &terrain, sortie);
    }

    /// Les hommes à pied de `cible` montent dans leurs véhicules, qui s'arrêtent et les attendent ([`super::montee`]).
    fn monter(&mut self, cible: &Cible, sortie: &mut Sortie) {
        let (chef, unites) = match cible {
            Cible::Formation(n) => (Some(*n), self.organigramme.unites(*n, &self.membres)),
            Cible::Unites(liste) => (None, self.connues(liste)),
        };
        let (mut a_pied, mut vehicules) = self.sieges.relever();
        a_pied.retain(|x| unites.binary_search(&x.numero).is_ok());
        // Toute la formation s'arrête ; de simples unités, seuls ceux qui montent et ce qui les prend.
        if let Some(n) = chef {
            self.ordonner(n, &Consigne::Tenir, sortie);
        }
        let voulues = a_pied.len();
        let montent = self.organigramme.repartir_a_bord(a_pied, &mut vehicules, chef);
        let montees = montent.values().map(Vec::len).sum::<usize>();
        info!("monter : {montees} unités sur {voulues} ont une place, dans {} véhicules", montent.len());
        let arretes: Vec<u32> = montent.keys().copied().filter(|v| chef.is_none() || !unites.contains(v)).collect();
        self.organigramme.propres.extend(&arretes);
        if !arretes.is_empty() {
            sortie.push((arretes, Consigne::Tenir));
        }
        for (vehicule, passagers) in montent {
            if chef.is_none() {
                self.organigramme.propres.extend(&passagers);
            }
            sortie.push((passagers, Consigne::Embarquer { vehicule }));
        }
    }

    /// Groupe ad hoc de ces unités.
    fn grouper(&mut self, liste: &[u32], echelon: Echelon) -> Option<u32> {
        self.organigramme.grouper((liste, echelon), &mut self.membres, &mut self.affectations)
    }

    /// Exécute un ordre reçu.
    fn executer(&mut self, r: &OrdreRecu, sortie: &mut Sortie) {
        match (&r.cible, &r.consigne) {
            // Ils s'adressent à des colons, à une usine, pas à qui les reçoit : personne ne change d'ordre.
            (_, c @ (Consigne::Mobiliser { .. } | Consigne::Produire { .. })) => sortie.push((Vec::new(), c.clone())),
            // Un réglage de tir ne change l'ordre de personne, et va aussi à qui a un ordre propre.
            (cible, Consigne::Tirer(consigne)) => {
                self.reglages.push(ReglerTir { unites: self.tous(cible), consigne: *consigne });
            }
            // Un groupement est à côté de l'organigramme : personne ne change d'ordre ni de chef.
            (cible, Consigne::Grouper(geste)) => {
                self.regroupements.push(Regrouper { unites: self.tous(cible), geste: geste.clone() });
            }
            (Cible::Formation(n), Consigne::Detacher) => {
                self.organigramme.detacher(*n);
                if let Some(f) = self.organigramme.formations.get_mut(n) {
                    f.propre = true;
                }
            }
            (Cible::Formation(n), Consigne::Rattacher { formation }) => self.rattacher(*n, *formation, sortie),
            (cible, Consigne::Monter) => self.monter(cible, sortie),
            (Cible::Formation(n), &Consigne::Former { but, disposition }) => {
                self.former(*n, (but, disposition), sortie);
            }
            (Cible::Unites(liste), &Consigne::Former { but, disposition }) => {
                let connues = self.connues(liste);
                self.organigramme.propres.extend(&connues);
                if disposition == Disposition::Etendue {
                    sortie.push((connues, Consigne::Rejoindre { but }));
                } else {
                    let terrain = Terrain { positions: &self.positions, vehicules: &self.vehicules };
                    self.organigramme.serrer_unites(&connues, (but, disposition), &self.membres, &terrain, sortie);
                }
            }
            (Cible::Formation(n), c) => self.ordonner(*n, c, sortie),
            (Cible::Unites(liste), Consigne::Detacher) => {
                // Elles gardent leur ordre en cours : leur nouveau groupe n'en donne pas.
                let liste = self.connues(liste);
                self.grouper(&liste, self.constitues.echelon(&liste));
            }
            // C'est l'ordre d'une formation : elles en forment une.
            (Cible::Unites(liste), c @ Consigne::Securiser { .. }) => {
                let liste = self.connues(liste);
                let deja = self.organigramme.entiere(&liste, &self.membres);
                if let Some(n) = deja.or_else(|| self.grouper(&liste, Echelon::Groupe)) {
                    self.ordonner(n, c, sortie);
                }
            }
            (Cible::Unites(liste), Consigne::Rattacher { formation }) => self.accueillir(*formation, liste, sortie),
            (Cible::Unites(liste), c) => {
                // Donné à elles : propre, jusqu'au prochain ordre donné au-dessus.
                let connues = self.connues(liste);
                self.organigramme.propres.extend(connues);
                sortie.push((liste.clone(), c.clone()));
            }
        }
    }

    /// Rattache la formation `n` à `a` : elle prend la consigne de son nouveau chef, s'il en a une qui dure.
    fn rattacher(&mut self, n: u32, a: u32, sortie: &mut Sortie) {
        let ancien = self.organigramme.formations.get(&n).and_then(|f| f.parent);
        if !self.organigramme.rattacher(n, a) {
            return;
        }
        if let Some(c) = self.consigne_durable(a) {
            let (o, membres) = (&mut *self.organigramme, &self.membres);
            o.liberer(n, membres);
            let disposition = o.disposition(a);
            match c {
                Consigne::Rejoindre { but } if disposition != Disposition::Etendue => {
                    let terrain = Terrain { positions: &self.positions, vehicules: &self.vehicules };
                    o.serrer(a, (but, disposition), self.tick, membres, &terrain, sortie);
                }
                Consigne::Rejoindre { but } => {
                    let cap = o.formations.get(&a).map_or(NORD, |f| f.cap);
                    o.repartir(a, but, cap, self.tick, membres, sortie);
                }
                c => o.descendre(n, &c, self.tick, membres, &self.positions, sortie),
            }
        }
        self.organigramme.dissoudre_vides(&ancien.into_iter().collect(), &self.membres);
    }

    /// Rattache à la formation `a` celles de ces unités qu'elle peut prendre et qui n'en sont pas déjà.
    fn accueillir(&mut self, a: u32, liste: &[u32], sortie: &mut Sortie) {
        let formation = self.organigramme.formations.get(&a).filter(|f| !f.dissoute);
        let Some(echelon) = formation.map(|f| f.echelon) else { return };
        let deja: BTreeSet<u32> = self.membres.get(&a).into_iter().flatten().map(|&(_, u)| u).collect();
        let mut venues = self.connues(liste);
        venues.retain(|u| !deja.contains(u));
        self.constitues.accueillis(echelon, &mut venues);
        if venues.is_empty() {
            return;
        }
        let anciennes = retirer(&mut self.membres, &venues);
        let membres = self.membres.entry(a).or_default();
        let mut rang = membres.iter().map(|&(r, _)| r).max().map_or(0, |r| r + 1);
        for &unite in &venues {
            self.affectations.push(Affectation { unite, formation: a, rang });
            membres.push((rang, unite));
            rang = rang.saturating_add(1);
            self.organigramme.propres.remove(&unite);
        }
        // Elles prennent la consigne de leur nouveau chef, si elle dure ; pour rejoindre,
        // tout le commandement se reforme avec elles.
        match self.consigne_durable(a) {
            Some(Consigne::Rejoindre { but }) => {
                let o = &self.organigramme;
                let commandement = o.place_commandement(a, but, &self.membres);
                let membres = self.membres.get(&a).into_iter().flatten().map(|&(_, u)| u);
                let mut directs: Vec<u32> = membres.filter(|u| !o.propres.contains(u)).collect();
                directs.sort_unstable();
                sortie.push((directs, Consigne::Rejoindre { but: commandement }));
            }
            Some(c) => sortie.push((venues, c)),
            None => {}
        }
        self.organigramme.dissoudre_vides(&anciennes.into_iter().collect(), &self.membres);
    }
}

/// Décompose les ordres reçus, dans l'ordre de réception, en ordres à des unités.
pub(super) fn decomposer(
    tick: Res<Tick>,
    mut lus: MessageReader<OrdreRecu>,
    (mut organigramme, mut suivis): (ResMut<Organigramme>, ResMut<ParcoursSuivis>),
    (unites, constitues, sieges): (Query<(&Unite, Option<&Mobile>)>, Constitues, Sieges),
    mut ordres: MessageWriter<OrdreJoueur>,
    (mut affectations, mut reglages, mut regroupements): (
        MessageWriter<Affectation>,
        MessageWriter<ReglerTir>,
        MessageWriter<Regrouper>,
    ),
) {
    let recus: Vec<&OrdreRecu> = lus.read().collect();
    if recus.is_empty() && organigramme.arrivees.is_empty() {
        return;
    }
    let (membres, positions) = constitues.effectifs(&unites);
    let numeros = || unites.iter().map(|(u, _)| u.numero);
    let connues: BTreeSet<u32> = numeros().chain(constitues.numeros()).collect();
    // Tout ce qui sait suivre un parcours.
    let mobiles: BTreeSet<u32> = numeros().chain(constitues.navires.iter().map(|(_, n, _)| n.numero)).collect();
    let arrivees = std::mem::take(&mut organigramme.arrivees);
    let mut e = EtatMajor {
        tick: tick.0,
        organigramme: &mut organigramme,
        constitues: &constitues,
        sieges: &sieges,
        membres,
        positions,
        vehicules: sieges.vehicules().collect(),
        connues,
        affectations: Vec::new(),
        reglages: Vec::new(),
        regroupements: Vec::new(),
    };
    // Mises à terre, ou levées, au tick d'avant : elles suivent leur formation.
    if !arrivees.is_empty() {
        let mut par_formation: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (u, _) in unites.iter().filter(|(u, _)| arrivees.contains(&u.numero)) {
            par_formation.entry(u.formation).or_default().push(u.numero);
        }
        for (n, v) in par_formation {
            if let Some((unites, consigne)) = e.organigramme.reprendre(n, &v, &e.membres) {
                ordres.write(OrdreJoueur { origine: 0, unites, consigne });
            }
        }
    }
    for r in recus {
        let mut sortie = Sortie::new();
        let premier_point = suivis.prendre(r, e.organigramme, &e.membres, &mobiles, tick.0);
        // D'un groupe mêlé, ceux qui volent suivent les points eux-mêmes ([`crate::aeronefs::passages`]).
        if let (Some(_), Cible::Unites(liste)) = (&premier_point, &r.cible) {
            let mut volent = e.connues(liste);
            volent.retain(|u| !mobiles.contains(u));
            if !volent.is_empty() {
                e.organigramme.propres.extend(&volent);
                sortie.push((volent, r.consigne.clone()));
            }
        }
        e.executer(premier_point.as_ref().unwrap_or(r), &mut sortie);
        for (unites, consigne) in sortie {
            ordres.write(OrdreJoueur { origine: r.origine, unites, consigne });
        }
    }
    affectations.write_batch(e.affectations);
    reglages.write_batch(e.reglages);
    regroupements.write_batch(e.regroupements);
}
