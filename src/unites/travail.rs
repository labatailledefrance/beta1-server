//! Unités au travail (D-02, A-16, A-18) : ce plugin sait qui travaille, où, et s'il en est
//! capable. Il l'annonce aux domaines dont c'est l'ouvrage, qui n'ont ainsi à connaître ni les
//! ordres ni la santé des unités : à chaque tick, les bâtisseurs aptes à leur chantier
//! ([`Batisseur`]), engins du génie compris ; une fois par seconde, les chantiers dont des unités ou des aéronefs au sol
//! occupent l'emprise ([`Degager`], qui en écarte aussi les unités) ; à chaque période de santé, ceux qui ramassent des
//! corps ([`Ramasseur`]).
//!
//! L'annonce part en début de phase Logistique, après le combat et avant le ramassage et les
//! travaux : rien n'écrit entre-temps les ordres, les positions ni la santé qu'elle lit.

use std::collections::{BTreeMap, BTreeSet};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{IdRegiment, TypeConstruction};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{PhaseVol, cap_octet};

use super::evitement::Index;
use super::{Attelages, EtapeCorps, Gabarit, Mobile, Ordre, SansConducteur, Unite};
use crate::aeronefs::{Aeronef, Vol};
use crate::app::Tick;
use crate::catalogue::{Catalogue, IdUnite};
use crate::constructions::{Batisseur, Construction, Degager, ECART_PLACE, Emprise, Engin};
use crate::corps::Ramasseur;
use crate::sante::{AU_TRAVAIL, Sante};
use crate::vehicules::{Avaries, Carburant, a_l_arret};

/// Marge autour de l'emprise d'un chantier où une unité la gêne (m).
pub const MARGE_UNITE: f32 = 0.3;
/// Côté des cellules où l'on cherche les unités qui gênent un chantier (m) : la taille d'un élément.
const CELLULE: f64 = 10.0;

/// Unités au sol : type, position, ordre, santé (une unité sans santé travaille toujours), réservoir d'un véhicule.
type AuSol<'w, 's> = Query<
    'w,
    's,
    (&'static Unite, &'static Mobile, &'static Ordre, Option<&'static Sante>, Option<&'static Carburant>),
>;

/// Une unité qui choisit son chantier.
pub type AEnvoyer =
    (&'static Unite, &'static Mobile, &'static mut Ordre, Option<&'static Sante>, Option<&'static Carburant>);

/// Bâtisseurs que vaut une unité du type `genre`, et l'écart de sa place à l'emprise de son chantier (m) : un engin s'en
/// tient à sa demi-longueur de plus qu'une personne, pour que sa caisse n'y soit jamais.
pub fn batisseur(catalogue: &Catalogue, genre: IdUnite) -> (u16, f32) {
    let bras = catalogue.unite(genre).map_or(1, |t| t.bras());
    (bras, ECART_PLACE + Gabarit::de(catalogue, genre).map_or(0.0, |g| g.longueur / 2.0))
}

/// Une unité de ce type est un engin, pas une personne.
pub fn est_engin(catalogue: &Catalogue, genre: IdUnite) -> bool {
    catalogue.unite(genre).is_some_and(|t| t.vehicule.is_some())
}

/// Ce qui empêche un engin de travailler, hors de sa panne sèche : en panne, remorqué, ou personne aux commandes.
#[derive(SystemParam)]
pub struct Engins<'w> {
    avaries: Res<'w, Avaries>,
    attelages: Res<'w, Attelages>,
    sans_conducteur: Res<'w, SansConducteur>,
}

impl Engins<'_> {
    /// L'engin `numero` peut travailler, son réservoir (`carburant`) compris.
    pub fn pret(&self, numero: u32, carburant: Option<&Carburant>) -> bool {
        !self.avaries.immobilise(numero)
            && !self.attelages.est_remorquee(numero)
            && !self.sans_conducteur.0.contains(&numero)
            && carburant.is_some_and(|c| !c.immobile())
    }
}

/// Bâtisseurs affectés à un chantier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Affectes {
    /// Bras : une personne, un ; un engin, plusieurs.
    pub bras: u16,
    /// L'un d'eux est un engin.
    pub engin: bool,
}

impl Affectes {
    /// Affecte une unité du type `genre`.
    pub fn ajouter(&mut self, catalogue: &Catalogue, genre: IdUnite) {
        self.bras = self.bras.saturating_add(batisseur(catalogue, genre).0);
        self.engin |= est_engin(catalogue, genre);
    }

    /// L'ouvrage de `c`, du type `t`, demande une grue, et aucun engin n'y est affecté.
    pub fn sans_grue(&self, t: &TypeConstruction, c: &Construction) -> bool {
        !self.engin && c.ouvrage().is_some_and(|o| o.leve(t))
    }

    /// Rang du chantier `c`, du type `t`, pour un bâtisseur de plus (`engin` : ce n'est pas une personne), le plus petit
    /// d'abord. Un engin va d'abord là où on l'attend. Puis viennent un chantier commencé sous son minimum (il attend),
    /// un sous le double (il ira plus vite), un vide, démontage d'abord : pas de bâtisseur seul sur un chantier quand un
    /// autre en manque. Au-delà du double, il n'ajoute rien ; sans la grue qu'il faut, rien n'avance.
    pub fn rang(&self, t: &TypeConstruction, c: &Construction, engin: bool) -> u8 {
        let min = t.batisseurs_min;
        match self.bras {
            _ if self.sans_grue(t, c) => {
                if engin {
                    0
                } else {
                    5
                }
            }
            0 if c.demontage => 2,
            0 => 3,
            n if n < min => 0,
            n if n < min.saturating_mul(2) => 1,
            _ => 4,
        }
    }
}

/// Une unité envoyée bâtir une zone.
#[derive(Debug, Clone, Copy)]
pub struct Envoye {
    /// Son numéro.
    pub numero: u32,
    /// Son type.
    pub genre: IdUnite,
    /// Son régiment.
    pub regiment: Option<IdRegiment>,
    /// Où elle est.
    pub pos: Pos,
    /// Sa zone : centre et rayon (m).
    pub zone: (Pos, f32),
    /// Le chantier qu'elle a choisi.
    pub chantier: Option<u32>,
}

/// Affecte à leur chantier ceux qui en ont un encore ouvert (`ouvert` le rend, par son numéro), et rend ceux qui ont à en
/// choisir un, dans l'ordre où ils choisissent : les engins, puis les personnes, par numéro. Qui vient de perdre le sien
/// choisit tout de suite ; qui n'en a pas, ou attend une grue au sien, une fois par seconde (`cherche`).
pub fn repartir<'a>(
    catalogue: &Catalogue,
    envoyes: Vec<Envoye>,
    ouvert: impl Fn(u32) -> Option<&'a Construction>,
    cherche: bool,
) -> (BTreeMap<u32, Affectes>, Vec<Envoye>) {
    let mut affectes: BTreeMap<u32, Affectes> = BTreeMap::new();
    // Les engins d'abord : ils disent quels chantiers ont leur grue.
    let (mut engins, mut personnes): (Vec<Envoye>, Vec<Envoye>) =
        envoyes.into_iter().partition(|e| est_engin(catalogue, e.genre));
    let mut sans_chantier = |e: &Envoye, engin: bool| {
        let Some(c) = e.chantier.and_then(&ouvert) else { return e.chantier.is_some() || cherche };
        let ici = affectes.entry(c.numero).or_default();
        let attend = !engin && catalogue.construction(c.genre).is_some_and(|t| ici.sans_grue(t, c));
        if attend && cherche {
            return true;
        }
        ici.ajouter(catalogue, e.genre);
        false
    };
    engins.retain(|e| sans_chantier(e, true));
    personnes.retain(|e| sans_chantier(e, false));
    engins.sort_unstable_by_key(|e| e.numero);
    personnes.sort_unstable_by_key(|e| e.numero);
    engins.append(&mut personnes);
    (affectes, engins)
}

/// Une unité en `pos`, au cap `cap` (radians), gêne-t-elle l'emprise ? Un fantassin, si son
/// point y est (à [`MARGE_UNITE`] près) ; un véhicule (son `gabarit`), si sa caisse la recouvre.
pub fn gene(emprise: &Emprise, pos: Pos, cap: f32, gabarit: Option<Gabarit>) -> bool {
    match gabarit {
        Some(g) => Emprise::new(pos, cap_octet(cap), g.longueur, g.largeur).recouvre(emprise),
        None => emprise.contient(pos, MARGE_UNITE),
    }
}

/// Annonce qui travaille : les bâtisseurs à chaque tick, les emprises occupées une fois par
/// seconde, les ramasseurs de corps à chaque période de santé. Un inapte ou un homme en
/// débandade ne travaille pas ; l'expérience donne du rendement (A-18).
pub fn signaler(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    unites: AuSol,
    aeronefs: Query<(&Aeronef, &Vol)>,
    constructions: Query<&Construction>,
    engins: Engins,
    (mut batisseurs, mut occupes, mut ramasseurs): (
        MessageWriter<Batisseur>,
        MessageWriter<Degager>,
        MessageWriter<Ramasseur>,
    ),
) {
    let rendement = catalogue.sante().map_or(0.0, |r| r.rendement_xp);
    let engin = |u: &Unite, m: &Mobile, c: Option<&Carburant>| {
        let pret = a_l_arret(m) && engins.pret(u.numero, c);
        let longueur = Gabarit::de(&catalogue, u.genre).filter(|_| pret)?.longueur;
        Some(Engin { numero: u.numero, bras: batisseur(&catalogue, u.genre).0, demi: longueur / 2.0 })
    };
    batisseurs.write_batch(unites.iter().filter_map(|(u, m, o, s, c)| match *o {
        Ordre::Batir { chantier: Some(n), .. } if s.is_none_or(|s| s.peut_travailler()) => Some(Batisseur {
            chantier: n,
            genre: u.genre,
            regiment: s.and_then(|s| s.regiment),
            pos: m.pos,
            bonus: s.map_or(0.0, |s| s.experience * rendement),
            engin: if catalogue.est_vehicule(u.genre) { Some(engin(u, m, c)?) } else { None },
        }),
        _ => None,
    }));
    if tick.0.is_multiple_of(crate::constructions::PERIODE) {
        occupes.write_batch(emprises_occupees(&catalogue, &unites, &aeronefs, &constructions));
    }
    if tick.0.is_multiple_of(crate::sante::PERIODE) {
        ramasseurs.write_batch(unites.iter().filter_map(|(u, m, o, s, _)| ramasseur(u, m, o, s?)));
    }
}

/// Emprise d'un aéronef au sol : posé, au roulage ou sur la piste ; `None` en vol.
fn emprise_au_sol(catalogue: &Catalogue, a: &Aeronef, v: &Vol) -> Option<Emprise> {
    let au_sol = matches!(v.phase, PhaseVol::Pose | PhaseVol::Taxi | PhaseVol::Roulage);
    let t = catalogue.aeronef(a.genre).filter(|_| au_sol)?;
    Some(Emprise::new(v.pos, cap_octet(v.cap), t.longueur, t.envergure))
}

/// Chantiers à bâtir, et ponts du génie à démonter, dont des unités ou des aéronefs au sol occupent l'emprise, par numéro
/// croissant ; pas ceux qui s'élèvent par-dessus eux (`TypeConstruction::par_dessus`).
fn emprises_occupees(
    catalogue: &Catalogue,
    unites: &AuSol,
    aeronefs: &Query<(&Aeronef, &Vol)>,
    constructions: &Query<&Construction>,
) -> Vec<Degager> {
    let a_vider = |c: &&Construction| catalogue.construction(c.genre).is_some_and(|t| c.a_vider(t));
    let mut chantiers: Vec<&Construction> = constructions.iter().filter(a_vider).collect();
    chantiers.sort_unstable_by_key(|c| c.numero);
    // Un plan ouvre des milliers de chantiers : les seules unités de leurs tiles et des voisines.
    let autour = |t: TileId| (-1..=1).flat_map(move |x| (-1..=1).map(move |y| TileId { ix: t.ix + x, iy: t.iy + y }));
    let tiles: BTreeSet<TileId> = chantiers.iter().flat_map(|c| autour(c.pos.tile)).collect();
    let au_sol: Vec<Emprise> = aeronefs
        .iter()
        .filter(|(_, v)| tiles.contains(&v.pos.tile))
        .filter_map(|(a, v)| emprise_au_sol(catalogue, a, v))
        .collect();
    let positions: Vec<(Pos, f32, Option<Gabarit>)> = unites
        .iter()
        .filter(|(_, m, ..)| tiles.contains(&m.pos.tile))
        .map(|(u, m, ..)| (m.pos, m.cap, Gabarit::de(catalogue, u.genre)))
        .collect();
    // Un chantier ne regarde que les unités assez près pour toucher son emprise : une FOB en a des milliers.
    let index = Index::par(CELLULE, &positions, |x| x.0);
    let gabarits = positions.iter().filter_map(|x| x.2);
    let bras = gabarits.map(|g| g.longueur.hypot(g.largeur) / 2.0).fold(MARGE_UNITE, f32::max);
    chantiers
        .into_iter()
        .filter_map(|c| {
            let t = catalogue.construction(c.genre)?;
            let emprise = Emprise::de(t, c.pos, c.cap);
            let portee = emprise.demi[0].hypot(emprise.demi[1]) + bras + 1.0;
            let dedans = !t.par_dessus()
                && (index.autour(c.pos, portee).any(|&(p, cap, g)| gene(&emprise, p, cap, g))
                    || au_sol.iter().any(|a| a.recouvre(&emprise)));
            dedans.then_some(Degager { chantier: c.numero, emprise })
        })
        .collect()
}

/// L'unité ramasse des corps là où elle est : elle décontamine une zone (A-16), ou cherche un
/// corps pour un site de traitement ; apte, et arrivée.
fn ramasseur(u: &Unite, m: &Mobile, o: &Ordre, s: &Sante) -> Option<Ramasseur> {
    if !s.peut_travailler() {
        return None;
    }
    let (zone, but) = match *o {
        Ordre::Decontaminer { zone, but: Some(b) } => (Some(zone), b),
        Ordre::TraiterCorps { etape: EtapeCorps::Cherche, but: Some(b), .. } => (None, b),
        _ => return None,
    };
    (m.pos.distance(but) < AU_TRAVAIL).then_some(Ramasseur { unite: u.numero, zone, but })
}
