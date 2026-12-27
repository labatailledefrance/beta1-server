//! Commandement (D-01) : l'organigramme des formations et la décomposition des ordres par
//! l'IA du chef.
//!
//! Une **formation** (équipe, groupe, section, compagnie, régiment) a des membres directs
//! (des unités : son commandement) et des subordonnées. Le scénario pose des formations
//! entières depuis leur modèle du catalogue ([`deplier`]) ; ses groupes ad hoc sont des
//! formations sans modèle. L'**ordre de commandement** d'une formation : ses membres directs
//! par rang, puis celui de chacune de ses subordonnées, dans l'ordre ; le premier vivant la
//! commande. Un chef tué est donc remplacé sans rien faire.
//!
//! **Décomposition** : comme un controller Kubernetes dérive l'état désiré des ressources
//! enfants de celui de la ressource parente, le chef d'une formation qui reçoit un ordre en
//! dérive celui de ses subordonnées et de ses membres ([`Organigramme::ordonner`]) :
//!
//! - `Rejoindre` : ses subordonnées prennent chacune leur place d'un **dispositif** autour du
//!   point, face à la direction de la marche ([`dispositif`]), et ainsi de suite jusqu'aux
//!   groupes, dont les membres se forment comme d'habitude ([`crate::unites`]) ;
//! - `Construire` : les chantiers sont posés une fois, toutes ses unités vont les bâtir ;
//! - le reste : toutes ses unités reçoivent la consigne telle quelle, et chacune l'applique ou
//!   l'ignore selon ce qu'elle sait faire.
//!
//! **Tout le monde commande tout** (H-03) : aucun verrou, aucun propriétaire. Les ordres
//! s'appliquent dans leur ordre d'arrivée, le dernier l'emporte ; leur auteur ne sert qu'à lui
//! répondre.
//!
//! Un ordre donné à une formation remplace celui de toutes ses unités, même donné plus bas.
//! Un ordre donné plus bas (à une subordonnée, à des unités, ou un réflexe) la rend
//! **propre** : le chef ne la touche plus, jusqu'au prochain ordre donné au-dessus d'elle,
//! comme une ressource annotée qu'un controller ne réconcilie plus.
//!
//! **Détacher** des unités en fait un groupe ad hoc ; **rattacher** des unités ou une
//! formation à une autre leur donne sa consigne en cours, quand elle dure ([`durable`]) : le
//! chef repasse alors.
//!
//! **Parcours** ([`parcours`]) : des points de passage, une fois ou en boucle ; le chef envoie
//! ses unités de l'un à l'autre par des `Rejoindre` ordinaires.
//!
//! Une formation peut aussi se lever en cours de partie, parmi les colons ([`levees`]). Des navires font un groupe naval,
//! des aéronefs une patrouille ([`constitues`]).
//!
//! **Pertes** : quand une subordonnée n'a plus personne, le dispositif se resserre ([`resserrer`]) : l'état voulu n'a pas
//! changé (la formation est à son but), ce qui reste pour le tenir, si.
//!
//! Les ordres passent ici avant les plugins des unités : le réseau et les réflexes écrivent des
//! [`OrdreRecu`], ce plugin écrit des [`OrdreJoueur`] adressés à des unités, que les autres
//! lisent. Les membres d'une formation sont les unités dont c'est la formation
//! ([`Unite::formation`]) : ce plugin demande les changements au plugin des unités par des
//! [`Affectation`]s.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::{Echelon, GroupeInitial, IdFormation, IdRegiment, Scenario};
use beta1_common::formation::{NORD, deploiement, dispositif};
use beta1_common::geo::{Pos, cap_octet};
use beta1_common::protocol::{Consigne, FormationVue, Liaison, Plages};

use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::unites::{ABord, Deceder, FinInstruction, Mobile, OrdreJoueur, ReceptionOrdres, Unite};

pub mod constitues;
mod levees;
pub mod parcours;

use constitues::{Appartenance, Constitues};
use parcours::{ParcoursSuivis, Suites};

/// Écart entre les subordonnées d'une formation sans modèle (m).
pub const ECART_AD_HOC: f32 = 30.0;
/// Période de la mise à jour de la vue de l'organigramme, et de la reprise des dispositifs (ticks) : 1 s.
pub const PERIODE_VUE: u64 = crate::app::secondes(1);

/// À qui s'adresse un ordre reçu.
#[derive(Debug, Clone, PartialEq)]
pub enum Cible {
    /// Des unités, numéros croissants.
    Unites(Vec<u32>),
    /// Une formation.
    Formation(u32),
}

/// Ordre reçu (d'un joueur, ou d'un réflexe), avant sa décomposition.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OrdreRecu {
    /// Auteur : la connexion qui l'a envoyé (0 : le serveur lui-même, un réflexe, un essai).
    pub origine: u64,
    /// Destinataire.
    pub cible: Cible,
    /// Consigne.
    pub consigne: Consigne,
}

/// Changement de formation d'une unité (détacher, rattacher) : le plugin des unités l'applique.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Affectation {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Sa nouvelle formation.
    pub formation: u32,
    /// Son rang parmi les membres directs.
    pub rang: u16,
}

/// Une formation de l'organigramme.
#[derive(Debug, Clone, PartialEq)]
pub struct Formation {
    /// Modèle ; `None` : groupe ad hoc.
    pub modele: Option<IdFormation>,
    /// Échelon.
    pub echelon: Echelon,
    /// Formation supérieure.
    pub parent: Option<u32>,
    /// Subordonnées, dans l'ordre de commandement.
    pub subordonnees: Vec<u32>,
    /// Rang parmi ses sœurs numérotées du même échelon, fixé à sa création (0 : sans numéro).
    pub ordinal: u8,
    /// Régiment, dont les traits s'appliquent à ses membres.
    pub regiment: Option<IdRegiment>,
    /// Écart entre ses subordonnées en dispositif (m).
    pub ecart: f32,
    /// Places de son dispositif, au dernier `Rejoindre` : ses subordonnées qui avaient encore quelqu'un.
    pub places: u16,
    /// Consigne en cours (état désiré).
    pub consigne: Consigne,
    /// Cap de son dispositif (1/256 de tour depuis l'est), fixé à l'ordre.
    pub cap: u8,
    /// Sa consigne lui a été donnée à elle : son chef ne la remplace pas.
    pub propre: bool,
    /// Tick de sa consigne.
    pub depuis: u64,
    /// Dissoute : plus de membres ni de subordonnées (groupe ad hoc vidé).
    pub dissoute: bool,
}

impl Formation {
    /// Formation neuve, sans consigne (tenir), sans subordonnées.
    fn neuve(modele: Option<IdFormation>, echelon: Echelon, parent: Option<u32>, ordinal: u8, ecart: f32) -> Self {
        Formation {
            modele,
            echelon,
            parent,
            subordonnees: Vec::new(),
            ordinal,
            regiment: None,
            ecart,
            places: 0,
            consigne: Consigne::Tenir,
            cap: NORD,
            propre: false,
            depuis: 0,
            dissoute: false,
        }
    }
}

crate::etat::format::sauver_struct!(Formation {
    modele,
    echelon,
    parent,
    subordonnees,
    ordinal,
    regiment,
    ecart,
    places,
    consigne,
    cap,
    propre,
    depuis,
    dissoute,
});
crate::etat::format::sauver_struct!(Organigramme { formations, prochaine, propres, arrivees });

/// Membres directs de chaque formation : (rang, numéro), croissants.
pub type Membres = BTreeMap<u32, Vec<(u16, u32)>>;

/// L'organigramme : toutes les formations, et les unités dont l'ordre leur a été donné à elles.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Organigramme {
    /// Formations, par numéro (dans l'ordre de création).
    pub formations: BTreeMap<u32, Formation>,
    /// Prochain numéro de formation.
    pub prochaine: u32,
    /// Unités à l'ordre propre : leur chef ne le remplace pas.
    pub propres: BTreeSet<u32>,
    /// Unités mises à terre par un navire (G-06), levées parmi les colons ou instruites (A-18) au tick d'avant,
    /// qui prendront la consigne de leur formation : ici, et pas dans un message, pour survivre à un instantané.
    pub arrivees: BTreeSet<u32>,
}

/// La consigne dure : rattachée, une unité la reçoit aussi (tenir, rejoindre, bâtir…) ; les
/// autres s'exécutent une fois (embarquer, mission de feu, chargement sans navette…).
pub fn durable(c: &Consigne) -> bool {
    match c {
        Consigne::Tenir
        | Consigne::Rejoindre { .. }
        | Consigne::Entrer { .. }
        | Consigne::Poster { .. }
        | Consigne::Patrouiller(_)
        | Consigne::Batir { .. }
        | Consigne::Ravitailler { .. }
        | Consigne::Decontaminer { .. }
        | Consigne::Approvisionner { .. }
        | Consigne::TraiterCorps { .. }
        | Consigne::NavetteLargage { .. }
        | Consigne::Transborder { .. }
        | Consigne::Eteindre { .. }
        | Consigne::Securiser { .. }
        | Consigne::Parcourir(_) => true,
        Consigne::Charger { navette, .. } | Consigne::Fret(Liaison { navette, .. }) => *navette,
        Consigne::Embarquer { .. }
        | Consigne::Rembarquer { .. }
        | Consigne::Reprendre { .. }
        | Consigne::Debarquer
        | Consigne::Frapper { .. }
        | Consigne::Construire { .. }
        | Consigne::Demonter { .. }
        | Consigne::MissionDeFeu { .. }
        | Consigne::Larguer { .. }
        | Consigne::Detacher
        | Consigne::Rattacher { .. }
        | Consigne::Emballer { .. }
        | Consigne::Deballer { .. }
        | Consigne::Transvaser { .. }
        | Consigne::Depanner { .. }
        | Consigne::Deteler
        | Consigne::RemettreEnRoute { .. }
        | Consigne::Installer { .. }
        | Consigne::ChercherColons { .. }
        | Consigne::Mobiliser { .. }
        | Consigne::Instruire { .. }
        | Consigne::Produire { .. }
        | Consigne::Armer { .. } => false,
    }
}

/// Cap (1/256 de tour depuis l'est) du vecteur `v` ; `None` s'il est trop court pour en avoir un.
fn cap_de(v: [f32; 2]) -> Option<u8> {
    (v[0].hypot(v[1]) >= 1.0).then(|| cap_octet(v[1].atan2(v[0])))
}

/// Organigramme du départ d'un scénario et groupes à déployer : (formation, groupe). Les groupes
/// navals et les patrouilles d'abord ([`constitues`]), sans rien à déployer ici, puis les groupes
/// ad hoc, puis, pour chaque formation posée, le commandement de chacune de ses formations à sa
/// place du dispositif, en profondeur d'abord.
pub fn deplier(catalogue: &Catalogue, scenario: &Scenario) -> (Organigramme, Vec<(u32, GroupeInitial)>) {
    let mut o = Organigramme::default();
    constitues::creer(&mut o, scenario);
    let mut groupes = Vec::new();
    for g in &scenario.groupes {
        let mut f = Formation::neuve(None, Echelon::Groupe, None, 0, ECART_AD_HOC);
        f.regiment = g.regiment;
        f.cap = g.cap;
        groupes.push((o.creer(f), g.clone()));
    }
    for f in &scenario.formations {
        let p = Pose { regiment: f.regiment, navire: f.navire, rayon: f.rayon_degage, cap: f.cap };
        o.poser(catalogue, &mut groupes, f.modele, f.position, None, 0, &p);
    }
    (o, groupes)
}

/// Ce que toutes les formations d'une même pose partagent.
struct Pose {
    regiment: Option<IdRegiment>,
    navire: Option<u16>,
    rayon: f32,
    cap: u8,
}

impl Organigramme {
    /// Ajoute une formation ; rend son numéro.
    fn creer(&mut self, f: Formation) -> u32 {
        let n = self.prochaine;
        self.prochaine += 1;
        self.formations.insert(n, f);
        n
    }

    /// Pose une formation du modèle `modele` et ses subordonnées, centrée sur `centre`.
    #[allow(clippy::too_many_arguments)]
    fn poser(
        &mut self,
        catalogue: &Catalogue,
        groupes: &mut Vec<(u32, GroupeInitial)>,
        modele: IdFormation,
        centre: Pos,
        parent: Option<u32>,
        ordinal: u8,
        p: &Pose,
    ) -> Option<u32> {
        let t = catalogue.formation(modele)?;
        let d = deploiement(catalogue, modele, centre, p.cap)?;
        let mut f = Formation::neuve(Some(modele), t.echelon, parent, ordinal, t.ecart);
        f.regiment = p.regiment;
        f.cap = p.cap;
        let n = self.creer(f);
        if !d.membres.is_empty() {
            let g = GroupeInitial {
                position: d.commandement,
                cap: p.cap,
                membres: d.membres.to_vec(),
                rayon_degage: p.rayon,
                regiment: p.regiment,
                navire: p.navire,
            };
            groupes.push((n, g));
        }
        // Numéros des subordonnées numérotées, par échelon (« 1re section », « 2e section »).
        let mut numeros: BTreeMap<Echelon, u8> = BTreeMap::new();
        for (modele, place) in d.subordonnees {
            let Some(s) = catalogue.formation(modele) else { continue };
            let ordinal = if s.numerotee {
                let x = numeros.entry(s.echelon).or_insert(0);
                *x = x.saturating_add(1);
                *x
            } else {
                0
            };
            if let Some(x) = self.poser(catalogue, groupes, modele, place, Some(n), ordinal, p)
                && let Some(f) = self.formations.get_mut(&n)
            {
                f.subordonnees.push(x);
            }
        }
        Some(n)
    }

    /// La formation `n` et toutes ses subordonnées, en profondeur d'abord.
    pub fn sous(&self, n: u32) -> Vec<u32> {
        let mut v = Vec::new();
        let mut pile = vec![n];
        while let Some(x) = pile.pop() {
            let Some(f) = self.formations.get(&x) else { continue };
            v.push(x);
            pile.extend(f.subordonnees.iter().rev());
        }
        v
    }

    /// Unités de la formation `n`, subordonnées comprises, numéros croissants.
    pub fn unites(&self, n: u32, membres: &Membres) -> Vec<u32> {
        let mut v: Vec<u32> =
            self.sous(n).iter().filter_map(|x| membres.get(x)).flat_map(|m| m.iter().map(|&(_, u)| u)).collect();
        v.sort_unstable();
        v
    }

    /// Unités qui obéissent à la consigne de `n` : les siennes et celles de ses subordonnées,
    /// sans ce qui a reçu un ordre propre.
    pub fn obeissantes(&self, n: u32, membres: &Membres) -> Vec<u32> {
        let (mut v, mut pile) = (Vec::new(), vec![n]);
        while let Some(x) = pile.pop() {
            let Some(f) = self.formations.get(&x).filter(|f| x == n || !f.propre) else { continue };
            v.extend(self.directs(x, membres));
            pile.extend(&f.subordonnees);
        }
        v
    }

    /// Membres directs de `n`, par rang, sans ceux qui ont reçu un ordre propre.
    pub fn directs(&self, n: u32, membres: &Membres) -> Vec<u32> {
        let directs = membres.get(&n).map(Vec::as_slice).unwrap_or_default();
        directs.iter().map(|&(_, u)| u).filter(|u| !self.propres.contains(u)).collect()
    }

    /// Régiment d'une formation.
    pub fn regiment(&self, n: u32) -> Option<IdRegiment> {
        self.formations.get(&n).and_then(|f| f.regiment)
    }

    /// L'unité, le navire ou l'aéronef suit son chef : il n'a pas reçu d'ordre à lui.
    pub fn suit(&self, numero: u32) -> bool {
        !self.propres.contains(&numero)
    }

    /// La formation `n` suit la consigne de `chef` : elle est sous lui, ou c'est lui, sans qu'un ordre propre les sépare.
    pub fn obeit(&self, mut n: u32, chef: u32) -> bool {
        // Borné, comme [`Self::sommet`].
        for _ in 0..=self.formations.len() {
            if n == chef {
                return true;
            }
            match self.formations.get(&n).filter(|f| !f.propre).and_then(|f| f.parent) {
                Some(p) => n = p,
                None => break,
            }
        }
        false
    }

    /// La formation `n` est un groupe naval.
    pub fn navale(&self, n: u32) -> bool {
        self.formations.get(&n).is_some_and(|f| f.echelon == Echelon::GroupeNaval)
    }

    /// Le plus haut échelon au-dessus de `n` (elle-même si elle est au sommet).
    pub fn sommet(&self, mut n: u32) -> u32 {
        // Borné : un cycle (impossible, refusé au rattachement) ne bouclerait pas.
        for _ in 0..=self.formations.len() {
            match self.formations.get(&n).and_then(|f| f.parent) {
                Some(p) => n = p,
                None => break,
            }
        }
        n
    }

    /// Ordre donné à la formation `n` (par un joueur) : il remplace celui de toutes ses unités,
    /// même donné plus bas, et se décompose dans `sortie` en ordres à des unités, non propres.
    pub fn ordonner(
        &mut self,
        n: u32,
        consigne: &Consigne,
        tick: u64,
        membres: &Membres,
        positions: &BTreeMap<u32, Pos>,
        sortie: &mut Vec<(Vec<u32>, Consigne)>,
    ) {
        if self.formations.get(&n).is_none_or(|f| f.dissoute) {
            return;
        }
        self.liberer(n, membres);
        if let Some(f) = self.formations.get_mut(&n) {
            f.propre = true;
        }
        self.descendre(n, consigne, tick, membres, positions, sortie);
    }

    /// La formation `n` et ses unités prennent `consigne`, sans changer ce qui est propre
    /// sous elle : les ordres qui en découlent vont dans `sortie`.
    fn descendre(
        &mut self,
        n: u32,
        consigne: &Consigne,
        tick: u64,
        membres: &Membres,
        positions: &BTreeMap<u32, Pos>,
        sortie: &mut Vec<(Vec<u32>, Consigne)>,
    ) {
        match consigne {
            Consigne::Rejoindre { but } => {
                // Face à la marche : du centre de ses unités au sol vers le but.
                let au_sol: Vec<Pos> =
                    self.unites(n, membres).iter().filter_map(|u| positions.get(u).copied()).collect();
                let cap = au_sol.first().and_then(|&a| {
                    let k = au_sol.len() as f32;
                    let moy = au_sol.iter().fold([0.0f32; 2], |m, &p| {
                        let v = a.vector_to(p);
                        [m[0] + v[0] / k, m[1] + v[1] / k]
                    });
                    cap_de(a.offset(moy).vector_to(*but))
                });
                let cap = cap.unwrap_or_else(|| self.formations.get(&n).map_or(NORD, |f| f.cap));
                self.repartir(n, *but, cap, tick, membres, sortie);
            }
            Consigne::Detacher | Consigne::Rattacher { .. } => {}
            // Une navette est l'ordre d'engins de débarquement ou d'avions, pas d'une formation à terre.
            Consigne::NavetteLargage { .. } | Consigne::Transborder { .. }
                if self.formations.get(&n).is_none_or(|f| f.echelon.a_terre()) => {}
            _ => {
                let unites: Vec<u32> =
                    self.unites(n, membres).into_iter().filter(|u| !self.propres.contains(u)).collect();
                // Les chantiers se posent une fois, même sans unité ; ensuite, on les bâtit.
                let garde = match consigne {
                    Consigne::Construire { elements, zone, .. } => {
                        Consigne::Batir { zone: crate::constructions::zone::de_la_pose(elements, *zone).centre }
                    }
                    c => c.clone(),
                };
                if !unites.is_empty() || consigne.sans_unite() {
                    sortie.push((unites, consigne.clone()));
                }
                for x in self.sous(n) {
                    if let Some(f) = self.formations.get_mut(&x)
                        && (x == n || !f.propre)
                    {
                        f.consigne = garde.clone();
                        f.depuis = tick;
                    }
                }
            }
        }
    }

    /// `Rejoindre` : la formation `n` va à `but`, en dispositif au cap `cap` ; ses
    /// subordonnées non propres en ont chacune une place, ses membres directs non propres
    /// celle du commandement.
    fn repartir(
        &mut self,
        n: u32,
        but: Pos,
        cap: u8,
        tick: u64,
        membres: &Membres,
        sortie: &mut Vec<(Vec<u32>, Consigne)>,
    ) {
        let vivantes = self.vivantes(n, membres);
        let Some(f) = self.formations.get_mut(&n) else { return };
        f.consigne = Consigne::Rejoindre { but };
        f.cap = cap;
        f.depuis = tick;
        f.places = vivantes.len() as u16;
        let (commandement, places) = dispositif(but, cap, f.ecart, vivantes.len());
        let mut directs = self.directs(n, membres);
        if !directs.is_empty() {
            directs.sort_unstable();
            sortie.push((directs, Consigne::Rejoindre { but: commandement }));
        }
        for (s, place) in vivantes.into_iter().zip(places) {
            if self.formations.get(&s).is_some_and(|x| !x.propre) {
                self.repartir(s, place, cap, tick, membres, sortie);
            }
        }
    }

    /// Subordonnées de `n` qui ont encore quelqu'un, dans l'ordre : elles seules prennent une place.
    fn vivantes(&self, n: u32, membres: &Membres) -> Vec<u32> {
        let sous = self.formations.get(&n).map(|f| f.subordonnees.as_slice()).unwrap_or_default();
        sous.iter().copied().filter(|&s| !self.unites(s, membres).is_empty()).collect()
    }

    /// Place du commandement (membres directs) de `n` pour sa consigne `Rejoindre` vers `but`.
    fn place_commandement(&self, n: u32, but: Pos, membres: &Membres) -> Pos {
        let Some(f) = self.formations.get(&n) else { return but };
        dispositif(but, f.cap, f.ecart, self.vivantes(n, membres).len()).0
    }

    /// Formations à leur `Rejoindre` dont le dispositif n'a plus le bon nombre de places, `peuplee` disant si une
    /// formation a des membres directs ; les plus hautes d'abord.
    fn desserrees(&self, peuplee: impl Fn(u32) -> bool) -> Vec<u32> {
        let vivante = |s: &u32| self.sous(*s).into_iter().any(&peuplee);
        let desserree = |f: &Formation| {
            matches!(f.consigne, Consigne::Rejoindre { .. })
                && !f.dissoute
                && f.subordonnees.iter().filter(|s| vivante(s)).count() != usize::from(f.places)
        };
        let mut v: Vec<u32> = self.formations.iter().filter(|(_, f)| desserree(f)).map(|(&n, _)| n).collect();
        v.sort_by_key(|n| std::cmp::Reverse(self.formations.get(n).map(|f| f.echelon)));
        v
    }

    /// Refait le dispositif de `n` autour du même but, au même cap, pour les subordonnées qui lui restent : seuls ceux
    /// dont la place change en reçoivent l'ordre.
    fn resserrer(&mut self, n: u32, tick: u64, membres: &Membres, sortie: &mut Vec<(Vec<u32>, Consigne)>) {
        let vivantes = self.vivantes(n, membres);
        let Some(f) = self.formations.get_mut(&n) else { return };
        let Consigne::Rejoindre { but } = f.consigne else { return };
        let (cap, ecart) = (f.cap, f.ecart);
        let avant = dispositif(but, cap, ecart, usize::from(f.places)).0;
        f.places = vivantes.len() as u16;
        let (commandement, places) = dispositif(but, cap, ecart, vivantes.len());
        let mut directs = self.directs(n, membres);
        if commandement != avant && !directs.is_empty() {
            directs.sort_unstable();
            sortie.push((directs, Consigne::Rejoindre { but: commandement }));
        }
        for (s, place) in vivantes.into_iter().zip(places) {
            let suit = |x: &Formation| !x.propre && x.consigne != Consigne::Rejoindre { but: place };
            if self.formations.get(&s).is_some_and(suit) {
                self.repartir(s, place, cap, tick, membres, sortie);
            }
        }
    }

    /// Des unités de la formation `n` viennent d'être mises à terre par un navire : ses membres
    /// directs non propres prennent sa consigne en cours, si elle dure. Pour rejoindre, tous se
    /// reforment autour de ceux qui arrivent ; pour tenir, rien à faire : elles tiennent déjà.
    fn reprendre(&self, n: u32, arrivees: &[u32], membres: &Membres) -> Option<(Vec<u32>, Consigne)> {
        let c = self.formations.get(&n).map(|f| &f.consigne).filter(|c| durable(c) && **c != Consigne::Tenir)?;
        let directs = |tous: bool| -> Vec<u32> {
            let mut v: Vec<u32> = membres.get(&n).map(|m| m.iter().map(|&(_, u)| u).collect()).unwrap_or_default();
            v.retain(|u| !self.propres.contains(u) && (tous || arrivees.contains(u)));
            v.sort_unstable();
            v
        };
        let (unites, consigne) = match c {
            Consigne::Rejoindre { but } => {
                (directs(true), Consigne::Rejoindre { but: self.place_commandement(n, *but, membres) })
            }
            c => (directs(false), c.clone()),
        };
        (!unites.is_empty()).then_some((unites, consigne))
    }

    /// Plus rien n'est propre sous `n` (elle comprise) : ses subordonnées et ses unités
    /// reprennent l'ordre de leur chef.
    fn liberer(&mut self, n: u32, membres: &Membres) {
        for x in self.sous(n) {
            if let Some(f) = self.formations.get_mut(&x) {
                f.propre = false;
            }
            for &(_, u) in membres.get(&x).map(Vec::as_slice).unwrap_or_default() {
                self.propres.remove(&u);
            }
        }
    }

    /// La formation dont `liste` (numéros croissants) est tout l'effectif, la plus petite.
    fn entiere(&self, liste: &[u32], membres: &Membres) -> Option<u32> {
        let premier = liste.first()?;
        let mut n = *membres.iter().find(|(_, m)| m.iter().any(|(_, u)| u == premier))?.0;
        // Borné comme [`Self::sommet`].
        for _ in 0..=self.formations.len() {
            let unites = self.unites(n, membres);
            if unites.len() >= liste.len() {
                return (unites == liste).then_some(n);
            }
            n = self.formations.get(&n)?.parent?;
        }
        None
    }

    /// Les unités `liste` quittent leur formation et font ensemble un groupe ad hoc de cet `echelon`, à l'ordre propre ;
    /// rend son numéro.
    fn grouper(
        &mut self,
        (liste, echelon): (&[u32], Echelon),
        membres: &mut Membres,
        affectations: &mut MessageWriter<Affectation>,
    ) -> Option<u32> {
        let premier = liste.first()?;
        let anciennes = retirer(membres, liste);
        let mut f = Formation::neuve(None, echelon, None, 0, ECART_AD_HOC);
        f.regiment = anciennes.first().and_then(|&f| self.regiment(f));
        f.propre = true;
        let n = self.creer(f);
        for (rang, &u) in liste.iter().enumerate() {
            let rang = rang as u16;
            affectations.write(Affectation { unite: u, formation: n, rang });
            membres.entry(n).or_default().push((rang, u));
            self.propres.insert(u);
        }
        info!("unités {premier}… détachées : groupe {n}");
        self.dissoudre_vides(&anciennes.into_iter().collect(), membres);
        Some(n)
    }

    /// Rattache la formation `n` à `a` (d'un échelon plus grand, hors de ses subordonnées) ; rend `false` si c'est
    /// impossible. Un groupe naval ne prend sous lui que des patrouilles ; une patrouille, personne.
    pub fn rattacher(&mut self, n: u32, a: u32) -> bool {
        let valide = match (self.formations.get(&n), self.formations.get(&a)) {
            (Some(x), Some(y)) => {
                let accueille = match y.echelon {
                    Echelon::GroupeNaval => x.echelon == Echelon::Patrouille,
                    Echelon::Patrouille => false,
                    grand => grand > x.echelon,
                };
                accueille && !x.dissoute && !y.dissoute && x.parent != Some(a)
            }
            _ => false,
        };
        if !valide || self.sous(n).contains(&a) {
            return false;
        }
        self.detacher(n);
        if let Some(f) = self.formations.get_mut(&n) {
            f.parent = Some(a);
        }
        if let Some(f) = self.formations.get_mut(&a) {
            f.subordonnees.push(n);
        }
        true
    }

    /// Détache la formation `n` de sa formation supérieure : elle passe au sommet.
    pub fn detacher(&mut self, n: u32) {
        let Some(p) = self.formations.get_mut(&n).and_then(|f| f.parent.take()) else { return };
        if let Some(f) = self.formations.get_mut(&p) {
            f.subordonnees.retain(|&x| x != n);
        }
    }

    /// Dissout les groupes ad hoc qui n'ont plus ni membres ni subordonnées.
    fn dissoudre_vides(&mut self, candidates: &BTreeSet<u32>, membres: &Membres) {
        for &n in candidates {
            let vide = self.formations.get(&n).is_some_and(|f| {
                f.modele.is_none()
                    && !f.dissoute
                    && f.subordonnees.is_empty()
                    && membres.get(&n).is_none_or(Vec::is_empty)
            });
            if vide {
                self.detacher(n);
                if let Some(f) = self.formations.get_mut(&n) {
                    f.dissoute = true;
                    f.propre = false;
                    f.consigne = Consigne::Tenir;
                }
            }
        }
    }

    /// Navire qui porte chaque formation, subordonnées comprises : celui de sa première unité à
    /// bord, dans l'ordre des formations, un engin de débarquement seulement à défaut d'un
    /// navire. `a_bord` : la première unité à bord de chaque formation (engin, rang, navire).
    fn porteurs(&self, a_bord: &BTreeMap<u32, (bool, u16, u32)>) -> BTreeMap<u32, u32> {
        let mut premiers: BTreeMap<u32, (bool, u32, u32)> = BTreeMap::new();
        for (&f, &(engin, _, navire)) in a_bord {
            let (x, mut n) = ((engin, f, navire), Some(f));
            // Borné comme [`Self::sommet`] ; il s'arrête dès qu'une autre passe avant elle.
            for _ in 0..=self.formations.len() {
                let Some(k) = n else { break };
                if premiers.get(&k).is_some_and(|y| *y <= x) {
                    break;
                }
                premiers.insert(k, x);
                n = self.formations.get(&k).and_then(|f| f.parent);
            }
        }
        premiers.into_iter().map(|(f, (_, _, navire))| (f, navire)).collect()
    }
}

/// Vue de l'organigramme envoyée aux clients : chaque formation avec sa version (tick de son
/// dernier changement) ; la génération change dès que l'une d'elles change.
#[derive(Resource, Debug, Clone, Default)]
pub struct OrganigrammeVu(pub Arc<VueOrganigramme>);

/// Contenu de [`OrganigrammeVu`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VueOrganigramme {
    /// Tick du dernier changement.
    pub generation: u64,
    /// (version, formation), numéros croissants.
    pub formations: Vec<(u64, FormationVue)>,
}

impl VueOrganigramme {
    /// Unités de la formation `n`, subordonnées comprises ; 0 si elle n'y est pas.
    pub fn effectif(&self, n: u32) -> usize {
        let parent = |x: &u32| {
            let k = self.formations.binary_search_by_key(x, |(_, f)| f.numero).ok()?;
            self.formations[k].1.parent
        };
        // Borné : un cycle (impossible, refusé au rattachement) ne bouclerait pas.
        let sous_n = |x: u32| {
            std::iter::successors(Some(x), parent).take(self.formations.len()).any(|superieure| superieure == n)
        };
        self.formations.iter().filter(|(_, f)| sous_n(f.numero)).map(|(_, f)| f.membres.len() as usize).sum()
    }
}

/// Décomposition des ordres : les lecteurs d'[`OrdreJoueur`] se rangent après (dans
/// [`ReceptionOrdres`]).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Decomposition;

/// Réception des ordres par les chefs et leurs étapes de parcours : le début de [`Decomposition`]. Qui écrit
/// d'autres [`OrdreJoueur`] d'après l'organigramme ([`crate::securite`]) se range après elle, dans la même.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reception;

/// Mise à jour de la vue de l'organigramme (phase Sortie) : qui la lit se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct VueSet;

/// Plugin du commandement ; l'[`Organigramme`] du départ est posé par l'`App` ([`deplier`]),
/// ou repris d'un instantané.
pub struct CommandementPlugin;

impl Plugin for CommandementPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Organigramme>("commandement")
            .inscrire_composant::<crate::navires::Navire, Appartenance>("commandement.navires")
            .inscrire_composant::<crate::aeronefs::Aeronef, Appartenance>("commandement.aeronefs")
            .inscrire_ressource::<ParcoursSuivis>("commandement.parcours");
        app.init_resource::<Organigramme>()
            .init_resource::<OrganigrammeVu>()
            .init_resource::<ParcoursSuivis>()
            .init_resource::<Suites>()
            .add_message::<OrdreRecu>()
            .add_message::<Affectation>()
            .add_message::<parcours::Marche>()
            .configure_sets(
                FixedUpdate,
                parcours::Releve
                    .in_set(Phase::Entrees)
                    .in_set(ReceptionOrdres)
                    .before(Decomposition)
                    .run_if(parcours::a_relever),
            )
            .add_systems(
                FixedUpdate,
                (decomposer, resserrer.run_if(seconde), parcours::avancer)
                    .chain()
                    .in_set(Phase::Entrees)
                    .in_set(ReceptionOrdres)
                    .in_set(Decomposition)
                    .in_set(Reception),
            )
            .add_systems(
                FixedUpdate,
                (
                    levees::lever.after(crate::colons::Mobilisation),
                    levees::rassembler.after(FinInstruction),
                    levees::recueillir,
                    levees::livrer,
                )
                    .chain()
                    .in_set(Phase::Entrees)
                    .after(ReceptionOrdres),
            )
            .add_systems(
                FixedUpdate,
                constitues::affecter.in_set(Phase::Entrees).in_set(ReceptionOrdres).after(Decomposition),
            )
            .add_systems(FixedUpdate, noter_arrivees.in_set(Phase::Nettoyage).after(Deceder))
            .add_systems(FixedUpdate, voir.in_set(Phase::Sortie).in_set(VueSet).run_if(seconde))
            .add_systems(FixedUpdate, parcours::montrer.in_set(Phase::Sortie).in_set(VueSet));
    }
}

/// Membres directs de chaque formation, et position des unités au sol.
pub(crate) fn effectifs<'a>(
    unites: impl Iterator<Item = (&'a Unite, Option<&'a Mobile>)>,
) -> (Membres, BTreeMap<u32, Pos>) {
    let mut membres: Membres = BTreeMap::new();
    let mut positions = BTreeMap::new();
    for (u, m) in unites {
        membres.entry(u.formation).or_default().push((u.rang, u.numero));
        if let Some(m) = m {
            positions.insert(u.numero, m.pos);
        }
    }
    for v in membres.values_mut() {
        v.sort_unstable();
    }
    (membres, positions)
}

/// Note les unités mises à terre et les recrues déployées à ce tick ; au suivant, au sol, elles suivent
/// leur formation.
fn noter_arrivees(
    mut a_terre: MessageReader<crate::quais::MiseATerre>,
    mut recrues: MessageReader<crate::unites::Recrutee>,
    mut organigramme: ResMut<Organigramme>,
) {
    if !a_terre.is_empty() || !recrues.is_empty() {
        organigramme.arrivees.extend(a_terre.read().map(|x| x.unite).chain(recrues.read().map(|x| x.unite)));
    }
}

/// Décompose les ordres reçus, dans l'ordre de réception, en ordres à des unités.
fn decomposer(
    tick: Res<Tick>,
    mut lus: MessageReader<OrdreRecu>,
    (mut organigramme, mut suivis): (ResMut<Organigramme>, ResMut<ParcoursSuivis>),
    (unites, constitues): (Query<(&Unite, Option<&Mobile>)>, Constitues),
    mut ordres: MessageWriter<OrdreJoueur>,
    mut affectations: MessageWriter<Affectation>,
) {
    let recus: Vec<&OrdreRecu> = lus.read().collect();
    if recus.is_empty() && organigramme.arrivees.is_empty() {
        return;
    }
    let (mut membres, positions) = constitues.effectifs(&unites);
    let numeros = || unites.iter().map(|(u, _)| u.numero);
    // Tout ce qui peut être d'une formation ; tout ce qui sait suivre un parcours.
    let connues: BTreeSet<u32> = numeros().chain(constitues.numeros()).collect();
    let mobiles: BTreeSet<u32> = numeros().chain(constitues.navires.iter().map(|(_, n, _)| n.numero)).collect();
    let o = &mut *organigramme;
    let arrivees = std::mem::take(&mut o.arrivees);
    // Mises à terre, ou levées, au tick d'avant : elles suivent leur formation.
    if !arrivees.is_empty() {
        let mut par_formation: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (u, _) in unites.iter().filter(|(u, _)| arrivees.contains(&u.numero)) {
            par_formation.entry(u.formation).or_default().push(u.numero);
        }
        for (n, v) in par_formation {
            if let Some((unites, consigne)) = o.reprendre(n, &v, &membres) {
                ordres.write(OrdreJoueur { origine: 0, unites, consigne });
            }
        }
    }
    for r in recus {
        let mut sortie: Vec<(Vec<u32>, Consigne)> = Vec::new();
        let premier_point = suivis.prendre(r, o, &membres, &mobiles, tick.0);
        // D'un groupe mêlé, ceux qui volent suivent les points eux-mêmes ([`crate::aeronefs::passages`]).
        if let (Some(_), Cible::Unites(liste)) = (&premier_point, &r.cible) {
            let volent = |u: &u32| connues.contains(u) && !mobiles.contains(u);
            let volent: Vec<u32> = liste.iter().copied().filter(volent).collect();
            if !volent.is_empty() {
                o.propres.extend(&volent);
                sortie.push((volent, r.consigne.clone()));
            }
        }
        let r = premier_point.as_ref().unwrap_or(r);
        match (&r.cible, &r.consigne) {
            // Ils s'adressent à des colons, à une usine, pas à qui les reçoit : personne ne change d'ordre.
            (_, c @ (Consigne::Mobiliser { .. } | Consigne::Produire { .. })) => sortie.push((Vec::new(), c.clone())),
            (Cible::Formation(n), Consigne::Detacher) => {
                o.detacher(*n);
                if let Some(f) = o.formations.get_mut(n) {
                    f.propre = true;
                }
            }
            (Cible::Formation(n), Consigne::Rattacher { formation: a }) => {
                let ancien = o.formations.get(n).and_then(|f| f.parent);
                if o.rattacher(*n, *a) {
                    // Elle prend la consigne de son nouveau chef, s'il en a une qui dure.
                    if let Some(c) = o.formations.get(a).map(|f| f.consigne.clone()).filter(durable) {
                        o.liberer(*n, &membres);
                        match c {
                            Consigne::Rejoindre { but } => {
                                let cap = o.formations.get(a).map_or(NORD, |f| f.cap);
                                o.repartir(*a, but, cap, tick.0, &membres, &mut sortie);
                            }
                            c => o.descendre(*n, &c, tick.0, &membres, &positions, &mut sortie),
                        }
                    }
                    o.dissoudre_vides(&ancien.into_iter().collect(), &membres);
                }
            }
            (Cible::Formation(n), c) => o.ordonner(*n, c, tick.0, &membres, &positions, &mut sortie),
            (Cible::Unites(liste), Consigne::Detacher) => {
                let liste: Vec<u32> = liste.iter().copied().filter(|u| connues.contains(u)).collect();
                // Elles gardent leur ordre en cours : leur nouveau groupe n'en donne pas.
                o.grouper((&liste, constitues.echelon(&liste)), &mut membres, &mut affectations);
            }
            // C'est l'ordre d'une formation : elles en forment une.
            (Cible::Unites(liste), c @ Consigne::Securiser { .. }) => {
                let liste: Vec<u32> = liste.iter().copied().filter(|u| connues.contains(u)).collect();
                let deja = o.entiere(&liste, &membres);
                if let Some(n) = deja.or_else(|| o.grouper((&liste, Echelon::Groupe), &mut membres, &mut affectations))
                {
                    o.ordonner(n, c, tick.0, &membres, &positions, &mut sortie);
                }
            }
            (Cible::Unites(liste), Consigne::Rattacher { formation: a }) => {
                let Some(echelon) = o.formations.get(a).filter(|f| !f.dissoute).map(|f| f.echelon) else { continue };
                let deja: BTreeSet<u32> =
                    membres.get(a).map(|m| m.iter().map(|&(_, u)| u).collect()).unwrap_or_default();
                let mut venues: Vec<u32> =
                    liste.iter().copied().filter(|u| connues.contains(u) && !deja.contains(u)).collect();
                constitues.accueillis(echelon, &mut venues);
                if venues.is_empty() {
                    continue;
                }
                let anciennes = retirer(&mut membres, &venues);
                let mut rang = membres.get(a).and_then(|m| m.iter().map(|&(r, _)| r).max()).map_or(0, |r| r + 1);
                for &u in &venues {
                    affectations.write(Affectation { unite: u, formation: *a, rang });
                    membres.entry(*a).or_default().push((rang, u));
                    rang = rang.saturating_add(1);
                    o.propres.remove(&u);
                }
                // Elles prennent la consigne de leur nouveau chef, si elle dure ; pour rejoindre,
                // tout le commandement se reforme avec elles.
                let consigne = o.formations.get(a).map(|f| f.consigne.clone()).filter(durable);
                match consigne {
                    Some(Consigne::Rejoindre { but }) => {
                        let commandement = o.place_commandement(*a, but, &membres);
                        let mut directs: Vec<u32> =
                            membres[a].iter().map(|&(_, u)| u).filter(|u| !o.propres.contains(u)).collect();
                        directs.sort_unstable();
                        sortie.push((directs, Consigne::Rejoindre { but: commandement }));
                    }
                    Some(c) => sortie.push((venues.clone(), c)),
                    None => {}
                }
                o.dissoudre_vides(&anciennes.into_iter().collect(), &membres);
            }
            (Cible::Unites(liste), c) => {
                // Donné à elles : propre, jusqu'au prochain ordre donné au-dessus.
                o.propres.extend(liste.iter().copied().filter(|u| connues.contains(u)));
                sortie.push((liste.clone(), c.clone()));
            }
        }
        for (unites, consigne) in sortie {
            ordres.write(OrdreJoueur { origine: r.origine, unites, consigne });
        }
    }
}

/// Une fois par seconde, les formations dont une subordonnée s'est vidée (ou repeuplée) refont leur dispositif.
fn resserrer(
    tick: Res<Tick>,
    mut organigramme: ResMut<Organigramme>,
    (unites, constitues): (Query<(&Unite, Option<&Mobile>)>, Constitues),
    mut ordres: MessageWriter<OrdreJoueur>,
) {
    // Lu à chaque seconde pour toute la force : de quoi savoir qui a encore quelqu'un, sans compter.
    let mut peuplees = vec![false; organigramme.prochaine as usize];
    let formations = unites.iter().map(|(u, _)| u.formation).chain(constitues.places().map(|(_, a)| a.formation));
    for f in formations {
        if let Some(x) = peuplees.get_mut(f as usize) {
            *x = true;
        }
    }
    let desserrees = organigramme.desserrees(|f| peuplees.get(f as usize).is_some_and(|x| *x));
    if desserrees.is_empty() {
        return;
    }
    let (membres, _) = constitues.effectifs(&unites);
    let mut sortie = Vec::new();
    for n in desserrees {
        organigramme.resserrer(n, tick.0, &membres, &mut sortie);
    }
    ordres.write_batch(sortie.into_iter().map(|(unites, consigne)| OrdreJoueur { origine: 0, unites, consigne }));
}

/// Retire les unités `liste` des membres de leur formation ; rend leurs anciennes formations.
fn retirer(membres: &mut Membres, liste: &[u32]) -> Vec<u32> {
    let mut anciennes = BTreeSet::new();
    for (&f, m) in membres.iter_mut() {
        let avant = m.len();
        m.retain(|(_, u)| !liste.contains(u));
        if m.len() != avant {
            anciennes.insert(f);
        }
    }
    anciennes.into_iter().collect()
}

/// Ce qui change la vue de l'organigramme hors de l'organigramme lui-même : une unité qui naît,
/// change de formation ou de rang, embarque ; un navire ou un aéronef qui change de formation ; un
/// navire qui apparaît ; et les embarqués, comptés pour voir un débarquement.
type ChangementsVue<'w, 's> = (
    Query<'w, 's, (), Or<(Changed<Unite>, Changed<ABord>, Changed<Appartenance>)>>,
    Query<'w, 's, (), Added<crate::navires::Navire>>,
    Query<'w, 's, (), (With<Unite>, With<ABord>)>,
);

/// Le tick de la seconde, le seul où un dispositif se resserre et où la vue de l'organigramme est refaite.
fn seconde(tick: Res<Tick>) -> bool {
    tick.0.is_multiple_of(PERIODE_VUE)
}

/// Met à jour la vue de l'organigramme, une fois par seconde, si quelque chose l'a changée
/// depuis : l'organigramme (ordres, rattachements), une unité, un embarquement, un navire.
/// La version d'une formation change quand sa vue change (membres, consigne, place). La vue ne
/// sert qu'au réseau (ni hash d'état ni simulation) ; sur la flotte du départ, la recalculer
/// sans raison coûtait une dizaine de millisecondes chaque seconde.
///
/// Le système ne tourne qu'au tick de la seconde : `Changed` et `Added` y voient tout ce qui a
/// changé depuis son dernier passage. Un retrait (mort, débarquement, navire coulé) ne laisse pas
/// de trace lisible une seconde plus tard ; il fait baisser un effectif, et un retrait compensé
/// par un ajout est vu par l'ajout.
#[allow(clippy::too_many_arguments)]
fn voir(
    tick: Res<Tick>,
    organigramme: Res<Organigramme>,
    unites: Query<(&Unite, Option<&ABord>)>,
    constitues: Constitues,
    catalogue: Res<Catalogue>,
    mut vue: ResMut<OrganigrammeVu>,
    (changees, navires_ajoutes, embarques): ChangementsVue,
    mut effectifs: Local<Option<[usize; 4]>>,
) {
    let (navires, places) = (constitues.navires.iter(), constitues.places().count());
    let comptes = [unites.iter().len(), embarques.iter().len(), navires.len(), places];
    let perime =
        organigramme.is_changed() || *effectifs != Some(comptes) || !changees.is_empty() || !navires_ajoutes.is_empty();
    *effectifs = Some(comptes);
    if !perime {
        return;
    }
    let m_membres = crate::mesure!("voir:membres");
    let mut membres: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    // Navires, et si chacun est un engin de débarquement.
    let flotte: BTreeMap<u32, bool> =
        navires.map(|(_, n, _)| (n.numero, catalogue.navire(n.genre).is_some_and(|t| t.embarcation))).collect();
    // Première unité à bord d'un navire, par formation : (engin, rang, navire).
    let mut a_bord: BTreeMap<u32, (bool, u16, u32)> = BTreeMap::new();
    for (u, b) in &unites {
        membres.entry(u.formation).or_default().push(u.numero);
        if let Some((n, &engin)) = b.and_then(|b| flotte.get_key_value(&b.vehicule)) {
            let x = (engin, u.rang, *n);
            a_bord.entry(u.formation).and_modify(|y| *y = x.min(*y)).or_insert(x);
        }
    }
    for (n, a) in constitues.places() {
        membres.entry(a.formation).or_default().push(n);
    }
    drop(m_membres);
    let m_porteurs = crate::mesure!("voir:porteurs");
    let porteurs = organigramme.porteurs(&a_bord);
    drop(m_porteurs);
    let _m_vue = crate::mesure!("voir:vue");
    let avant = vue.0.as_ref();
    let mut anciennes = avant.formations.iter().map(|(v, f)| (f.numero, (*v, f))).collect::<BTreeMap<_, _>>();
    let mut formations = Vec::with_capacity(organigramme.formations.len());
    let mut change = false;
    for (&n, f) in &organigramme.formations {
        let mut m = membres.remove(&n).unwrap_or_default();
        m.sort_unstable();
        let x = FormationVue {
            numero: n,
            modele: f.modele.map(|m| m.0).filter(|&m| usize::from(m) < catalogue.formations().len()),
            echelon: f.echelon,
            parent: f.parent,
            ordinal: f.ordinal,
            regiment: f.regiment.map(|r| r.0),
            membres: if f.dissoute { Plages::default() } else { Plages::depuis(m) },
            consigne: if f.dissoute { Consigne::Tenir.genre() } else { f.consigne.genre() },
            but: if f.dissoute { None } else { f.consigne.but() },
            propre: f.propre && !f.dissoute,
            dissoute: f.dissoute,
            navire: porteurs.get(&n).copied().filter(|_| !f.dissoute),
        };
        let version = match anciennes.remove(&n) {
            Some((v, ancienne)) if *ancienne == x => v,
            _ => {
                change = true;
                tick.0
            }
        };
        formations.push((version, x));
    }
    if change {
        vue.0 = Arc::new(VueOrganigramme { generation: tick.0, formations });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;

    const CENTRE: Pos = Pos { tile: TileId { ix: 100, iy: 6800 }, local: [0.0, 0.0] };

    #[test]
    fn caps() {
        assert_eq!(cap_de([1.0, 0.0]), Some(0));
        assert_eq!(cap_de([0.0, 5.0]), Some(64));
        assert_eq!(cap_de([-3.0, 0.0]), Some(128));
        assert_eq!(cap_de([0.0, -2.0]), Some(192));
        assert_eq!(cap_de([0.1, 0.1]), None);
    }

    /// Une compagnie (0) de deux sections (1, 3), chacune d'un groupe (2, 4), à la main.
    fn compagnie() -> (Organigramme, Membres) {
        let mut o = Organigramme::default();
        let mut cie = Formation::neuve(None, Echelon::Compagnie, None, 1, 100.0);
        cie.subordonnees = vec![1, 3];
        o.creer(cie);
        for k in 0..2u32 {
            let mut s = Formation::neuve(None, Echelon::Section, Some(0), k as u8 + 1, 30.0);
            s.subordonnees = vec![2 + 2 * k];
            o.creer(s);
            o.creer(Formation::neuve(None, Echelon::Groupe, Some(1 + 2 * k), 1, 10.0));
        }
        let mut membres = Membres::new();
        membres.insert(0, vec![(0, 100)]);
        membres.insert(2, vec![(0, 10), (1, 11)]);
        membres.insert(4, vec![(0, 20), (1, 21)]);
        (o, membres)
    }

    #[test]
    fn ordre_a_la_compagnie_decompose() {
        let (mut o, membres) = compagnie();
        let positions = BTreeMap::new();
        let but = CENTRE.offset([0.0, 1000.0]);
        let mut sortie = Vec::new();
        o.ordonner(0, &Consigne::Rejoindre { but }, 5, &membres, &positions, &mut sortie);
        // Le commandement, puis chaque groupe à sa place : trois ordres.
        assert_eq!(sortie.len(), 3, "{sortie:?}");
        assert_eq!(sortie[0].0, vec![100]);
        assert_eq!(sortie[1].0, vec![10, 11]);
        assert_eq!(sortie[2].0, vec![20, 21]);
        let Consigne::Rejoindre { but: b1 } = sortie[1].1 else { panic!() };
        let Consigne::Rejoindre { but: b2 } = sortie[2].1 else { panic!() };
        assert!((b1.distance(b2) - 100.0).abs() < 1e-2);
        assert!(o.formations[&0].propre && !o.formations[&1].propre);
        assert_eq!(o.formations[&3].consigne.genre(), beta1_common::protocol::CONSIGNE_REJOINDRE);
    }

    #[test]
    fn ordre_donne_plus_bas_survit_puis_cede() {
        let (mut o, membres) = compagnie();
        let positions = BTreeMap::new();
        let mut sortie = Vec::new();
        // La 2e section reçoit un ordre à elle : propre.
        o.ordonner(3, &Consigne::Batir { zone: CENTRE }, 1, &membres, &positions, &mut sortie);
        assert_eq!(sortie, vec![(vec![20, 21], Consigne::Batir { zone: CENTRE })]);
        assert!(o.formations[&3].propre);
        // Le chef repasse (rattachement) : la 2e section garde son ordre.
        sortie.clear();
        o.repartir(0, CENTRE, NORD, 2, &membres, &mut sortie);
        assert!(sortie.iter().all(|(u, _)| !u.contains(&20)), "{sortie:?}");
        // Un nouvel ordre à la compagnie la reprend.
        sortie.clear();
        o.ordonner(0, &Consigne::Tenir, 3, &membres, &positions, &mut sortie);
        assert_eq!(sortie, vec![(vec![10, 11, 20, 21, 100], Consigne::Tenir)]);
        assert!(!o.formations[&3].propre);
    }

    #[test]
    fn unites_mises_a_terre_suivent_leur_formation() {
        let (mut o, membres) = compagnie();
        // Sans ordre, elles tiennent : rien à leur donner.
        assert_eq!(o.reprendre(2, &[10], &membres), None);
        // Pour rejoindre, tout le groupe se reforme autour de celui qui arrive.
        let but = CENTRE.offset([0.0, 1000.0]);
        o.ordonner(0, &Consigne::Rejoindre { but }, 1, &membres, &BTreeMap::new(), &mut Vec::new());
        let place = o.formations[&2].consigne.but().unwrap();
        assert_eq!(o.reprendre(2, &[11], &membres), Some((vec![10, 11], Consigne::Rejoindre { but: place })));
        // Une consigne de zone : à celui qui arrive seulement, sauf s'il a son ordre à lui.
        o.ordonner(0, &Consigne::Batir { zone: but }, 2, &membres, &BTreeMap::new(), &mut Vec::new());
        assert_eq!(o.reprendre(2, &[11], &membres), Some((vec![11], Consigne::Batir { zone: but })));
        o.propres.insert(11);
        assert_eq!(o.reprendre(2, &[11], &membres), None);
    }

    #[test]
    fn navire_de_chaque_formation() {
        let (o, _) = compagnie();
        // La 1re section sur un engin (70), le reste sur le navire (50) : la compagnie y est.
        let a_bord = BTreeMap::from([(0, (false, 0, 50)), (2, (true, 0, 70)), (4, (false, 0, 50))]);
        let p = o.porteurs(&a_bord);
        assert_eq!(p, BTreeMap::from([(0, 50), (1, 70), (2, 70), (3, 50), (4, 50)]));
        // Le navire vidé, la compagnie est sur l'engin, puis nulle part.
        let a_bord = BTreeMap::from([(2, (true, 0, 70))]);
        assert_eq!(o.porteurs(&a_bord), BTreeMap::from([(0, 70), (1, 70), (2, 70)]));
        assert!(o.porteurs(&BTreeMap::new()).is_empty());
    }

    #[test]
    fn unites_propres_ignorees_par_le_chef() {
        let (mut o, membres) = compagnie();
        o.propres.insert(11);
        let mut sortie = Vec::new();
        o.descendre(2, &Consigne::Tenir, 1, &membres, &BTreeMap::new(), &mut sortie);
        assert_eq!(sortie, vec![(vec![10], Consigne::Tenir)]);
        // Un ordre donné au-dessus la reprend.
        sortie.clear();
        o.ordonner(1, &Consigne::Tenir, 2, &membres, &BTreeMap::new(), &mut sortie);
        assert_eq!(sortie, vec![(vec![10, 11], Consigne::Tenir)]);
        assert!(o.propres.is_empty());
    }

    #[test]
    fn rattacher_sans_cycle_ni_echelon_egal() {
        let (mut o, _) = compagnie();
        // Une section sous un groupe, la compagnie sous sa section, une section sous une section : non.
        assert!(!o.rattacher(1, 2));
        assert!(!o.rattacher(0, 1));
        assert!(!o.rattacher(1, 3));
        // Le groupe de la 1re section passe à la 2e.
        assert!(o.rattacher(2, 3));
        assert_eq!(o.formations[&1].subordonnees, Vec::<u32>::new());
        assert_eq!(o.formations[&3].subordonnees, vec![4, 2]);
        assert_eq!(o.sommet(2), 0);
        o.detacher(3);
        assert_eq!(o.sommet(2), 3);
        assert_eq!(o.formations[&0].subordonnees, vec![1]);
    }

    #[test]
    fn construire_une_fois() {
        let (mut o, membres) = compagnie();
        let e = beta1_common::protocol::ElementPose { construction: 0, pos: CENTRE, cap: 0, niveau: 0 };
        let zone = beta1_common::protocol::ZonePose::de(&[e]).unwrap();
        let c = Consigne::Construire { elements: vec![e], zone, jeton: 1 };
        let mut sortie = Vec::new();
        o.ordonner(0, &c, 1, &membres, &BTreeMap::new(), &mut sortie);
        assert_eq!(sortie.len(), 1);
        assert_eq!(sortie[0].0, vec![10, 11, 20, 21, 100]);
        assert!(matches!(o.formations[&2].consigne, Consigne::Batir { .. }));
    }
}
