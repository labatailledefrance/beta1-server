//! Livraisons des véhicules logistiques (D-03), étape par étape : porter une ressource d'un dépôt
//! à un autre lieu ([`charger`]), vider sa cargaison ([`decharger`]), tenir un groupe ravitaillé ([`ravitailler`]),
//! approvisionner des chantiers ([`manutention::approvisionner`]). La manutention elle-même est à la logistique
//! ([`crate::logistique`]), qui annonce la fin d'une étape ([`EtapeFinie`]).

use std::collections::BTreeSet;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::Destination;

use super::combat::Feu;
use super::manutention::{self, besoins_des_membres, but_d_escorte};
use super::{
    ARRIVEE_UNITE, Etape, EtapeRavitaillement, EtapeTravail, Mobile, Ordre, PERIODE_CHANTIER, SUIVRE_UNITE, Trajet,
    Unite, au_depot, sans_chemin, trajet_fini,
};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::logistique::{Cargaison, Depots, EtapeFinie, RAYON_MOBILE, dotation_du_groupe};
use crate::sante::Sante;
use crate::vehicules::Carburant;

/// Distance d'un point de déchargement sous laquelle un véhicule y est arrivé (m).
const ARRIVEE_POINT: f32 = 5.0;
/// Distance à laquelle un véhicule qui tient un groupe ravitaillé le suit (m).
const ESCORTE: f32 = 60.0;

/// Ce que [`suivre`] lit des unités au sol : identité, position, munitions, carburant, provisions.
type EtatMembre =
    (&'static Unite, &'static Mobile, Option<&'static Feu>, Option<&'static Carburant>, Option<&'static Sante>);

/// Un véhicule, là où il est, et son trajet.
type Vehicule<'a> = (&'a Unite, &'a Mobile, &'a Trajet);

/// Ce que lisent les livraisons à un tick.
struct Vue<'a, 'w, 's> {
    tick: u64,
    /// Ce qui bouge se suit une fois par seconde.
    seconde: bool,
    catalogue: &'a Catalogue,
    /// Manutentions terminées : (unité, tick de leur début).
    finies: BTreeSet<(u32, u64)>,
    depots: &'a Depots<'w, 's>,
    membres: &'a Query<'w, 's, EtatMembre>,
    cargaisons: &'a Query<'w, 's, (&'static Unite, &'static Cargaison)>,
}

impl Vue<'_, '_, '_> {
    /// Position et rayon d'un dépôt.
    fn depot(&self, numero: u32) -> Option<(Pos, f32)> {
        self.depots.de(numero).map(|d| (d.pos, d.rayon))
    }

    /// Où décharger ; `None` : le dépôt ou l'unité a disparu, ou il garde tout à bord.
    fn position(&self, vers: Destination) -> Option<Pos> {
        match vers {
            Destination::Depot(n) => self.depot(n).map(|d| d.0),
            Destination::Point(p) => Some(p),
            Destination::Unite(n) => self.membres.iter().find(|(u, ..)| u.numero == n).map(|(_, m, ..)| m.pos),
            Destination::ABord => None,
        }
    }

    /// Le véhicule, en route vers `but`, est-il arrivé à sa destination, en `lieu` ?
    fn arrive(&self, (_, m, trajet): Vehicule, vers: Destination, lieu: Pos, but: Pos) -> bool {
        let d = m.pos.distance(lieu);
        match vers {
            Destination::Depot(n) => self.depot(n).is_some_and(|x| au_depot(x, m, trajet, but)),
            Destination::Point(_) => d <= ARRIVEE_POINT || trajet_fini(trajet, but),
            Destination::Unite(_) => d <= ARRIVEE_UNITE || (trajet_fini(trajet, but) && d <= RAYON_MOBILE),
            Destination::ABord => true,
        }
    }
}

/// Fait avancer les livraisons. Un dépôt ou une unité disparus, un trajet sans chemin : l'ordre
/// s'arrête là, le véhicule tient.
#[allow(clippy::too_many_arguments)]
pub(super) fn suivre(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    mut finies: MessageReader<EtapeFinie>,
    depots: Depots,
    membres: Query<EtatMembre>,
    cargaisons: Query<(&'static Unite, &'static Cargaison)>,
    chantiers: Query<&Construction>,
    mut unites: Query<(&Unite, &Mobile, &Trajet, &mut Ordre)>,
) {
    let finies = finies.read().map(|f| (f.unite, f.depuis)).collect();
    let mut liste: Vec<_> = unites
        .iter_mut()
        .filter(|(.., o)| {
            matches!(
                **o,
                Ordre::Charger { .. }
                    | Ordre::Decharger { .. }
                    | Ordre::Ravitailler { .. }
                    | Ordre::Approvisionner { .. }
            )
        })
        .collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    let vue = Vue {
        tick: tick.0,
        seconde: tick.0.is_multiple_of(PERIODE_CHANTIER),
        catalogue: &catalogue,
        finies,
        depots: &depots,
        membres: &membres,
        cargaisons: &cargaisons,
    };
    for (u, m, trajet, mut ordre) in liste {
        let vehicule = (u, m, trajet);
        let suite = match *ordre {
            o @ Ordre::Charger { .. } => charger(&vue, vehicule, o),
            o @ Ordre::Decharger { .. } => decharger(&vue, vehicule, o),
            o @ Ordre::Ravitailler { .. } => ravitailler(&vue, vehicule, o),
            o => {
                let lus = (&depots, &chantiers);
                manutention::approvisionner(o, vehicule, &vue.finies, tick.0, &catalogue, lus, &cargaisons)
            }
        };
        let Some(nouveau) = suite.filter(|n| *n != *ordre) else { continue };
        if nouveau == Ordre::Tenir {
            info!(numero = u.numero, "véhicule : ordre logistique terminé");
        }
        *ordre = nouveau;
    }
}

/// Suite d'un ordre [`Ordre::Charger`] ; `None` : il continue ce qu'il fait. Arrivé au dépôt A, le
/// véhicule charge ; chargé, il part vers B ; arrivé, il décharge ; déchargé, il tient, ou, en
/// navette, repart vers A. Vers une unité, son but la suit, une fois par seconde.
fn charger(vue: &Vue, vehicule: Vehicule, ordre: Ordre) -> Option<Ordre> {
    let Ordre::Charger { depot: a, ressource, quantite, vers, etape, but, depuis, navette } = ordre else {
        return None;
    };
    let (u, m, trajet) = vehicule;
    let avec = |etape, but, depuis| Ordre::Charger { depot: a, ressource, quantite, vers, etape, but, depuis, navette };
    let fin = vue.finies.contains(&(u.numero, depuis));
    let suite = match (etape, but) {
        (Etape::VersA, Some(but)) => match vue.depot(a) {
            None => Ordre::Tenir,
            Some(_) if sans_chemin(trajet, but) => Ordre::Tenir,
            Some(d) if au_depot(d, m, trajet, but) => avec(Etape::Chargement, None, depuis),
            Some(_) => return None,
        },
        (Etape::Chargement, _) if fin => match vue.position(vers) {
            Some(p) => avec(Etape::VersB, Some(p), depuis),
            None => Ordre::Tenir,
        },
        (Etape::VersB, Some(but)) => match vue.position(vers) {
            None => Ordre::Tenir,
            Some(_) if sans_chemin(trajet, but) => Ordre::Tenir,
            Some(p) if vue.arrive(vehicule, vers, p, but) => avec(Etape::Dechargement, None, depuis),
            Some(p) if vue.seconde && p.distance(but) > SUIVRE_UNITE => avec(Etape::VersB, Some(p), depuis),
            Some(_) => return None,
        },
        // En navette, un nouveau tour : vers A, sous un nouveau tick.
        (Etape::Dechargement, _) if fin && navette => match vue.depot(a) {
            Some((pos, _)) => avec(Etape::VersA, Some(pos), vue.tick),
            None => Ordre::Tenir,
        },
        (Etape::Dechargement, _) if fin => Ordre::Tenir,
        _ => return None,
    };
    Some(suite)
}

/// Suite d'un ordre [`Ordre::Decharger`] ; `None` : il continue ce qu'il fait. Arrivé, il décharge ; vide, il tient.
fn decharger(vue: &Vue, vehicule: Vehicule, ordre: Ordre) -> Option<Ordre> {
    let Ordre::Decharger { vers, etape, but, depuis } = ordre else { return None };
    let (u, _, trajet) = vehicule;
    let suite = match (etape, but, vue.position(vers)) {
        (EtapeTravail::Travail, ..) if !vue.finies.contains(&(u.numero, depuis)) => return None,
        (EtapeTravail::EnRoute, Some(but), Some(lieu)) if !sans_chemin(trajet, but) => {
            if !vue.arrive(vehicule, vers, lieu, but) {
                return None;
            }
            Ordre::Decharger { vers, etape: EtapeTravail::Travail, but: None, depuis }
        }
        _ => Ordre::Tenir,
    };
    Some(suite)
}

/// Suite d'un ordre [`Ordre::Ravitailler`] ; `None` : il continue ce qu'il fait. Le véhicule suit
/// le chef du groupe à [`ESCORTE`] ; quand un membre à l'arrêt manque de ce qu'il porte
/// (munitions, provisions, carburant), il s'en approche à [`ARRIVEE_UNITE`] (dépôt mobile) ; s'il
/// n'a plus rien pour le groupe, ou pas ce qui manque quand le dépôt l'a, il y retourne charger de
/// quoi refaire la dotation complète du groupe, puis revient.
fn ravitailler(vue: &Vue, (u, m, trajet): Vehicule, ordre: Ordre) -> Option<Ordre> {
    let Ordre::Ravitailler { groupe, depot: a, etape, but, depuis } = ordre else { return None };
    let avec = |etape, but, depuis| Ordre::Ravitailler { groupe, depot: a, etape, but, depuis };
    let Some(depot) = vue.depot(a) else { return Some(Ordre::Tenir) };
    let mut membres: Vec<_> =
        vue.membres.iter().filter(|(x, ..)| x.formation == groupe && x.numero != u.numero).collect();
    membres.sort_unstable_by_key(|(x, ..)| (x.rang, x.numero));
    // Plus personne à ravitailler : il tient.
    let Some(chef) = membres.first().map(|(_, x, ..)| x.pos) else { return Some(Ordre::Tenir) };
    let suite = match etape {
        EtapeRavitaillement::Suivre => {
            let cargo = vue.cargaisons.iter().find(|(x, _)| x.numero == u.numero).map(|(_, c)| c);
            let porte = |r| cargo.map_or(0.0, |c| c.disponible(r));
            let besoins = besoins_des_membres(vue.catalogue, membres.iter().copied());
            let dotation = dotation_du_groupe(vue.catalogue, membres.iter().map(|x| x.0), u.numero);
            let vide = dotation.keys().all(|&r| porte(r) <= 0.0);
            let sert = besoins.iter().any(|&r| porte(r) > 0.0);
            // Ce que le dépôt n'a pas non plus ne vaut pas le voyage.
            let au_depot_a = |r| vue.depots.de(a).is_some_and(|d| d.disponible(r) > 0.0);
            if vide || (!sert && besoins.iter().any(|&r| au_depot_a(r))) {
                info!(numero = u.numero, "véhicule : retour au dépôt {a} pour le groupe {groupe}");
                avec(EtapeRavitaillement::VersDepot, Some(depot.0), vue.tick)
            } else {
                let cible = if sert { ARRIVEE_UNITE } else { ESCORTE };
                let but = but_d_escorte(m.pos, chef, cible, but, vue.seconde);
                avec(EtapeRavitaillement::Suivre, but, depuis)
            }
        }
        EtapeRavitaillement::VersDepot => match but {
            Some(b) if sans_chemin(trajet, b) => Ordre::Tenir,
            Some(b) if au_depot(depot, m, trajet, b) => avec(EtapeRavitaillement::Chargement, None, depuis),
            Some(_) => return None,
            None => avec(EtapeRavitaillement::VersDepot, Some(depot.0), depuis),
        },
        EtapeRavitaillement::Chargement if vue.finies.contains(&(u.numero, depuis)) => {
            avec(EtapeRavitaillement::Suivre, None, depuis)
        }
        EtapeRavitaillement::Chargement => return None,
    };
    Some(suite)
}
