//! Colonnes de véhicules : plusieurs véhicules envoyés au même point roulent en
//! file, sans se chevaucher, et restent groupés (SYSTEMES, véhicules).
//!
//! Un ordre `Rejoindre` donné à plusieurs véhicules forme une **colonne** : tous
//! visent le même point, et chacun porte une [`Colonne`]. Quand tous ont leur
//! trajet, ils sont rangés par longueur restante : le plus avancé prend la tête
//! ([`ranger`]). Ensuite, à chaque tick ([`suivre`]) :
//!
//! - chacun garde derrière celui qui le précède une **distance de suivi**
//!   (demi-longueurs des deux véhicules plus [`INTERVALLE`]), mesurée en
//!   longueur restante de trajet, comme une file d'attente où l'on ne double
//!   pas : il freine en approchant, s'arrête en deçà ;
//! - chacun ralentit quand celui qui le suit s'est trop laissé distancer (plus
//!   de [`ETIREMENT`] au-delà de la distance de suivi), et l'attend : la colonne
//!   va à la vitesse du plus lent et ne perd pas ses camions (P-25). C'est la
//!   contre-pression d'un pipeline : l'étage aval qui ralentit ralentit l'amont.
//!
//! Arrivée, la tête s'arrête au point visé, les autres derrière elle, en file
//! sur l'itinéraire. Les deux règles portent sur des paires voisines et sur des
//! intervalles disjoints : la colonne ne se bloque pas elle-même.
//!
//! Un membre qui reçoit un autre ordre quitte la colonne ; ceux qui le
//! suivaient serrent sur le précédent. Un membre qui ne peut plus rouler
//! (immobilisé, sans conducteur) n'est ni suivi ni attendu.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::{Attelages, Intention, Mobile, Ordre, SansConducteur, Trajet, Unite};
use crate::catalogue::{Catalogue, IdUnite};
use crate::vehicules::Avaries;

/// Intervalle entre deux véhicules qui se suivent, pare-chocs à pare-chocs (m).
pub const INTERVALLE: f32 = 8.0;
/// Distance sur laquelle un véhicule passe de l'arrêt à sa pleine vitesse (m).
pub const FREINAGE: f32 = 8.0;
/// Retard toléré de celui qui suit, au-delà de la distance de suivi (m).
pub const ETIREMENT: f32 = 30.0;
/// Rang d'un membre pas encore rangé : il attend.
pub const NON_RANGE: u16 = u16::MAX;
/// Rang d'un membre sans chemin : il ne compte plus dans la colonne.
pub const EXCLU: u16 = u16::MAX - 1;

/// Appartenance à une colonne.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colonne {
    /// Numéro de la colonne, unique dans le monde.
    pub numero: u32,
    /// Rang dans la colonne (0 : la tête), [`NON_RANGE`] ou [`EXCLU`].
    pub rang: u16,
}

impl Colonne {
    /// Le membre roule dans la colonne (rangé, pas exclu).
    pub fn active(&self) -> bool {
        self.rang < EXCLU
    }
}

/// Prochain numéro de colonne.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct ProchaineColonne(pub u32);

/// Gabarit au sol d'un véhicule, vu comme une capsule : un segment le long de
/// son cap, épaissi de la demi-largeur.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gabarit {
    /// Longueur hors tout (m).
    pub longueur: f32,
    /// Largeur hors tout (m).
    pub largeur: f32,
}

impl Gabarit {
    /// Gabarit d'un type d'unité, s'il est un véhicule.
    pub fn de(catalogue: &Catalogue, genre: IdUnite) -> Option<Gabarit> {
        let v = catalogue.unite(genre)?.vehicule.as_ref()?;
        Some(Gabarit { longueur: v.longueur, largeur: v.largeur })
    }
    /// Demi-longueur du segment de la capsule (m).
    pub fn demi_axe(&self) -> f32 {
        ((self.longueur - self.largeur) / 2.0).max(0.0)
    }
    /// Rayon de la capsule : la demi-largeur (m).
    pub fn rayon(&self) -> f32 {
        self.largeur / 2.0
    }
}

/// Dispositif des unités à pied envoyées au même point : en carré, la première au centre du premier rang
/// (vers le nord). Avec des véhicules, elles se forment derrière (au sud), hors de leur file d'arrivée.
pub(super) struct Carre {
    par_rang: usize,
    ecart: f32,
    recul: f32,
    places: usize,
}

impl Carre {
    /// Pour les types des unités à pied et ceux des véhicules qui les accompagnent.
    pub(super) fn new(catalogue: &Catalogue, a_pied: &[IdUnite], roulants: &[IdUnite]) -> Carre {
        let demi = |g: &IdUnite| Gabarit::de(catalogue, *g).map(|g| g.longueur / 2.0 + INTERVALLE);
        Carre {
            par_rang: (a_pied.len() as f32).sqrt().ceil().max(1.0) as usize,
            ecart: a_pied.iter().map(|&g| super::ecart(catalogue, g)).fold(0.0f32, f32::max),
            recul: roulants.iter().filter_map(demi).fold(0.0f32, f32::max),
            places: 0,
        }
    }

    /// La place de l'unité suivante, autour de `but`.
    pub(super) fn prochaine(&mut self, but: Pos) -> Pos {
        let (c, l) = (self.places % self.par_rang, self.places / self.par_rang);
        self.places += 1;
        let dx = (c as f32 - (self.par_rang - 1) as f32 / 2.0) * self.ecart;
        but.offset([dx, -(l as f32) * self.ecart - self.recul])
    }
}

/// Distance à garder entre les centres de deux véhicules qui se suivent (m).
pub fn distance_de_suivi(a: Gabarit, b: Gabarit) -> f32 {
    (a.longueur + b.longueur) / 2.0 + INTERVALLE
}

/// Range les colonnes dont tous les membres ont leur trajet : par longueur
/// restante croissante, puis par numéro. Un membre sans chemin est exclu ; un membre remorqué
/// ([`super::depannage`]) n'est pas attendu, il prendra son rang une fois dételé.
pub fn ranger(attelages: Res<Attelages>, mut membres: Query<(&Unite, &Mobile, &Ordre, &Trajet, &mut Colonne)>) {
    let libre = |u: &Unite| !attelages.est_remorquee(u.numero);
    // Par colonne : (un membre n'est pas rangé, tous ont leur trajet).
    let mut etat: BTreeMap<u32, (bool, bool)> = BTreeMap::new();
    for (_, _, o, t, c) in membres.iter().filter(|x| libre(x.0)) {
        let e = etat.entry(c.numero).or_insert((false, true));
        e.0 |= c.rang == NON_RANGE;
        e.1 &= o.but().is_some() && t.pour == o.but();
    }
    etat.retain(|_, &mut (a_ranger, pretes)| a_ranger && pretes);
    if etat.is_empty() {
        return;
    }
    // (sans chemin, restant, unité) par colonne.
    let mut listes: BTreeMap<u32, Vec<(bool, f32, u32)>> = BTreeMap::new();
    for (u, m, _, t, c) in membres.iter().filter(|x| libre(x.0)) {
        if etat.contains_key(&c.numero) {
            listes.entry(c.numero).or_default().push((t.echec, t.restant(m.pos), u.numero));
        }
    }
    let mut rangs: BTreeMap<u32, u16> = BTreeMap::new();
    for mut liste in listes.into_values() {
        liste.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let mut rang = 0u16;
        for (echec, _, unite) in liste {
            rangs.insert(unite, if echec { EXCLU } else { rang });
            rang += u16::from(!echec);
        }
    }
    for (u, .., mut c) in &mut membres {
        if let Some(&r) = rangs.get(&u.numero)
            && c.rang != r
        {
            c.rang = r;
        }
    }
}

/// Membre d'une colonne vu par le suivi : (rang, unité, longueur restante, gabarit, en route).
type Suivi = (u16, u32, f32, Gabarit, bool);

/// Ce que le suivi lit et écrit d'un membre.
type Membre = (&'static Unite, &'static Mobile, &'static Trajet, &'static Colonne, &'static mut Intention);

/// Distance de suivi et regroupement : réduit la vitesse voulue de chaque membre. Un membre immobilisé ou sans conducteur
/// n'est pas attendu : les autres le contournent.
pub fn suivre(
    catalogue: Res<Catalogue>,
    attelages: Res<Attelages>,
    (avaries, sans_conducteur): (Res<Avaries>, Res<SansConducteur>),
    mut membres: Query<Membre>,
) {
    let reste = |numero: u32| avaries.immobilise(numero) || sans_conducteur.0.contains(&numero);
    // Par colonne, les membres actifs dans l'ordre des rangs.
    let mut colonnes: BTreeMap<u32, Vec<Suivi>> = BTreeMap::new();
    for (u, m, t, c, _) in &membres {
        let Some(g) = attelages.gabarit(&catalogue, u) else { continue };
        if c.active() && !reste(u.numero) {
            let en_route = !t.pas.is_empty() && !t.echec;
            colonnes.entry(c.numero).or_default().push((c.rang, u.numero, t.restant(m.pos), g, en_route));
        }
    }
    let mut facteurs: BTreeMap<u32, f32> = BTreeMap::new();
    for liste in colonnes.values_mut() {
        liste.sort_unstable_by_key(|x| x.0);
        for k in 0..liste.len() {
            let (_, unite, restant, g, _) = liste[k];
            let mut f: f32 = 1.0;
            if k > 0 {
                let (_, _, r_avant, g_avant, _) = liste[k - 1];
                let d = restant - r_avant;
                f = f.min(((d - distance_de_suivi(g, g_avant)) / FREINAGE).clamp(0.0, 1.0));
            }
            if let Some(&(_, _, r_apres, g_apres, en_route)) = liste.get(k + 1)
                && en_route
            {
                let d = r_apres - restant;
                let limite = distance_de_suivi(g, g_apres) + ETIREMENT;
                f = f.min((1.0 - (d - limite) / FREINAGE).clamp(0.0, 1.0));
            }
            facteurs.insert(unite, f);
        }
    }
    for (u, _, _, c, mut i) in &mut membres {
        if c.rang == NON_RANGE {
            if i.vitesse != [0.0; 2] {
                i.vitesse = [0.0; 2];
            }
            continue;
        }
        if let Some(&f) = facteurs.get(&u.numero)
            && f < 1.0
            && i.vitesse != [0.0; 2]
        {
            i.vitesse = [i.vitesse[0] * f, i.vitesse[1] * f];
        }
    }
}

crate::etat::format::sauver_struct!(Colonne { numero, rang });
