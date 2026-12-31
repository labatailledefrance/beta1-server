//! Ordres logistiques donnés aux véhicules qui ont du fret (D-03, D-05) : l'ordre que devient
//! une consigne ([`ordre`]), l'avancement de ceux qui approvisionnent des chantiers
//! ([`approvisionner`]) et de ceux qui emballent, déballent ou transvasent ([`suivre`]) ;
//! ce qui manque à un groupe à ravitailler ([`besoins_des_membres`]), et où le suivre ([`but_d_escorte`]). Le travail
//! lui-même est au plugin de la logistique ([`crate::logistique::emballage`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::Pos;
use beta1_common::protocol::{Consigne, Destination};

use super::combat::{ARRET, Feu};
use super::{
    ARRIVEE_DEPOT, ARRIVEE_UNITE, Etape, EtapeAppro, EtapeRavitaillement, EtapeTravail, Mobile, Ordre,
    PERIODE_CHANTIER, SUIVRE_UNITE, Trajet, Unite, a_du_fret, au_depot, sans_chemin, trajet_fini,
};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::constructions::zone::ZoneDeTravail;
use crate::constructions::{Construction, RAYON_ZONE};
use crate::logistique::chantiers::{besoins_zone, depot_pour, livraison};
use crate::logistique::{Cargaison, Depots, EtapeFinie, RAYON_MOBILE, VIDE};
use crate::sante::Sante;
use crate::sante::piles::A_CHANGER;
use crate::vehicules::Carburant;

/// Ordre d'un véhicule `u` qui reçoit une consigne logistique au tick `depuis` ; `None` : il
/// n'a pas de fret, ou ce qu'elle désigne n'existe pas. `zone` : celle des chantiers à
/// approvisionner ; `groupes` : groupe de chaque unité.
pub(super) fn ordre(
    consigne: &Consigne,
    zone: Option<&ZoneDeTravail>,
    catalogue: &Catalogue,
    u: &Unite,
    groupes: &BTreeMap<u32, u32>,
    depots: &Depots,
    depuis: u64,
) -> Option<Ordre> {
    if !a_du_fret(catalogue, u.genre) {
        return None;
    }
    let place = |n: u32| depots.de(n).filter(|d| d.navire.is_none()).map(|d| d.pos);
    let connue = |r: u16| catalogue.ressource(IdRessource(r)).map(|_| IdRessource(r));
    // Emballer ou déballer : jamais les corps.
    let au_travail = |depot, r, quantite, colis| {
        let ressource = connue(r).filter(|&r| catalogue.sante().is_none_or(|s| s.corps != r))?;
        catalogue.emballages()?;
        let but = Some(place(depot)?);
        Some(Ordre::Emballer { depot, ressource, quantite, colis, etape: EtapeTravail::EnRoute, but, depuis })
    };
    match *consigne {
        Consigne::Approvisionner { .. } => {
            let z = zone?;
            let (etape, but) = (EtapeAppro::Bilan, None);
            Some(Ordre::Approvisionner { zone: z.centre, rayon: z.rayon, depot: None, etape, but, depuis })
        }
        Consigne::Ravitailler { unite, depot } => {
            place(depot)?;
            let groupe = groupes.get(&unite).copied()?;
            Some(Ordre::Ravitailler { groupe, depot, etape: EtapeRavitaillement::Suivre, but: None, depuis })
        }
        Consigne::Charger { depot, ressource, quantite, vers, navette } => {
            let (ressource, but) = (connue(ressource)?, Some(place(depot)?));
            Some(Ordre::Charger { depot, ressource, quantite, vers, etape: Etape::VersA, but, depuis, navette })
        }
        Consigne::Emballer { depot, ressource, quantite, colis } => au_travail(depot, ressource, quantite, Some(colis)),
        Consigne::Deballer { depot, ressource, quantite } => au_travail(depot, ressource, quantite, None),
        Consigne::Decharger { vers } => {
            let but = match vers {
                Destination::Depot(n) => place(n)?,
                Destination::Point(p) => p,
                Destination::Unite(_) | Destination::ABord => return None,
            };
            Some(Ordre::Decharger { vers, etape: EtapeTravail::EnRoute, but: Some(but), depuis })
        }
        // Le but vient au premier passage de [`suivre`] : la place du véhicule visé.
        Consigne::Transvaser { vers } if vers != u.numero => {
            Some(Ordre::Transvaser { vers, etape: EtapeTravail::EnRoute, but: None, depuis })
        }
        _ => None,
    }
}

/// Fait avancer les ordres `Emballer` et `Transvaser` (D-05) : en route, puis au travail, puis
/// il tient. Le véhicule visé par un transvasement est suivi, une fois par seconde, et rejoint
/// s'il repart. Dépôt ou véhicule disparus, trajet sans chemin : l'ordre s'arrête là, il tient.
pub(super) fn suivre(
    tick: Res<Tick>,
    mut finies: MessageReader<EtapeFinie>,
    depots: Depots,
    vehicules: Query<(&Unite, &Mobile)>,
    mut unites: Query<(&Unite, &Mobile, &Trajet, &mut Ordre)>,
) {
    let finies: BTreeSet<(u32, u64)> = finies.read().map(|f| (f.unite, f.depuis)).collect();
    let seconde = tick.0.is_multiple_of(PERIODE_CHANTIER);
    let position = |n: u32| vehicules.iter().find(|(u, _)| u.numero == n).map(|(_, m)| m.pos);
    for (u, m, trajet, mut ordre) in &mut unites {
        let nouveau = match *ordre {
            Ordre::Emballer { depot, ressource, quantite, colis, etape, but, depuis } => {
                let ici = depots.de(depot).map(|d| (d.pos, d.rayon));
                match (etape, but, ici) {
                    (EtapeTravail::Travail, ..) if !finies.contains(&(u.numero, depuis)) => continue,
                    (EtapeTravail::EnRoute, Some(b), Some(d)) if !sans_chemin(trajet, b) => {
                        if !au_depot(d, m, trajet, b) {
                            continue;
                        }
                        let etape = EtapeTravail::Travail;
                        Ordre::Emballer { depot, ressource, quantite, colis, etape, but: None, depuis }
                    }
                    _ => Ordre::Tenir,
                }
            }
            Ordre::Transvaser { vers, etape, but, depuis } => {
                let avec = |etape, but| Ordre::Transvaser { vers, etape, but, depuis };
                match (etape, but, position(vers)) {
                    (_, _, None) => Ordre::Tenir,
                    (EtapeTravail::Travail, ..) if finies.contains(&(u.numero, depuis)) => Ordre::Tenir,
                    (EtapeTravail::Travail, _, Some(p)) if m.pos.distance(p) <= RAYON_MOBILE => continue,
                    (EtapeTravail::Travail, _, Some(p)) | (_, None, Some(p)) => avec(EtapeTravail::EnRoute, Some(p)),
                    (EtapeTravail::EnRoute, Some(b), _) if sans_chemin(trajet, b) => Ordre::Tenir,
                    (EtapeTravail::EnRoute, Some(b), Some(p)) => {
                        let d = m.pos.distance(p);
                        if d <= ARRIVEE_UNITE || (trajet_fini(trajet, b) && d <= RAYON_MOBILE) {
                            avec(EtapeTravail::Travail, None)
                        } else if seconde && p.distance(b) > SUIVRE_UNITE {
                            avec(EtapeTravail::EnRoute, Some(p))
                        } else {
                            continue;
                        }
                    }
                }
            }
            _ => continue,
        };
        if nouveau == Ordre::Tenir {
            info!(numero = u.numero, "véhicule : ordre de manutention terminé");
        }
        *ordre = nouveau;
    }
}

/// Suite d'un ordre [`Ordre::Approvisionner`] (D-03), étape par étape ; `None` : il continue ce
/// qu'il fait. Une fois par seconde, au bilan : ce qu'il porte d'utile va à la zone
/// ([`livraison`]) ; sinon, il va au dépôt le plus proche qui a ce qui manque, ou attend sur
/// place qu'un dépôt en ait ; rien ne manque, l'ordre est rempli. `finies` : les manutentions
/// terminées, (unité, tick de leur début).
pub(super) fn approvisionner(
    ordre: Ordre,
    (u, m, trajet): (&Unite, &Mobile, &Trajet),
    finies: &BTreeSet<(u32, u64)>,
    tick: u64,
    catalogue: &Catalogue,
    (depots, chantiers): (&Depots, &Query<&Construction>),
    cargaisons: &Query<(&Unite, &Cargaison)>,
) -> Option<Ordre> {
    let Ordre::Approvisionner { zone, rayon, depot: charge, etape, but, depuis } = ordre else { return None };
    let avec = |depot, etape, but, depuis| Ordre::Approvisionner { zone, rayon, depot, etape, but, depuis };
    let depot = |n: u32| depots.de(n).map(|d| (d.pos, d.rayon));
    let fin = finies.contains(&(u.numero, depuis));
    let suite = match etape {
        EtapeAppro::Bilan if tick.is_multiple_of(PERIODE_CHANTIER) => {
            let besoins = besoins_zone(catalogue, chantiers.iter(), depots.ouverts(), (zone, rayon));
            let cargo = cargaisons.iter().find(|(x, _)| x.numero == u.numero).map(|(_, c)| c);
            let porte = |r| cargo.is_some_and(|c| c.disponible(r) > VIDE);
            if besoins.is_empty() {
                info!(numero = u.numero, "véhicule : plus aucun chantier de la zone n'attend de matériaux");
                Ordre::Tenir
            } else if let Some(lieu) = livraison(&besoins, (zone, rayon), m.pos, porte) {
                avec(None, EtapeAppro::VersZone, Some(lieu), tick)
            } else {
                let n = depot_pour(&besoins, depots.ouverts(), zone)?;
                avec(Some(n), EtapeAppro::VersDepot, depot(n).map(|x| x.0), tick)
            }
        }
        EtapeAppro::VersDepot => match (charge, but) {
            (Some(_), Some(b)) if sans_chemin(trajet, b) => Ordre::Tenir,
            (Some(n), Some(b)) if depot(n).is_some_and(|d| au_depot(d, m, trajet, b)) => {
                avec(Some(n), EtapeAppro::Chargement, None, tick)
            }
            (Some(n), Some(_)) if depot(n).is_some() => return None,
            _ => avec(None, EtapeAppro::Bilan, None, depuis),
        },
        EtapeAppro::VersZone => match but {
            Some(b) if sans_chemin(trajet, b) && m.pos.distance(b) > RAYON_ZONE => Ordre::Tenir,
            Some(b) if m.pos.distance(b) <= ARRIVEE_DEPOT || trajet_fini(trajet, b) => {
                avec(None, EtapeAppro::Dechargement, None, tick)
            }
            Some(_) => return None,
            None => avec(None, EtapeAppro::Bilan, None, depuis),
        },
        EtapeAppro::Chargement | EtapeAppro::Dechargement if fin => avec(None, EtapeAppro::Bilan, None, depuis),
        _ => return None,
    };
    Some(suite)
}

/// Un membre d'un groupe à ravitailler : identité, position, munitions, carburant, provisions.
type Membre<'a> = (&'a Unite, &'a Mobile, Option<&'a Feu>, Option<&'a Carburant>, Option<&'a Sante>);

/// But d'un véhicule en `pos` qui suit le chef du groupe, en `chef`, à `cible` m de lui : aucun tant qu'il y est, à
/// [`SUIVRE_UNITE`] près s'il est arrêté ; en route, son but suit le chef, une fois par `seconde`.
pub(super) fn but_d_escorte(pos: Pos, chef: Pos, cible: f32, but: Option<Pos>, seconde: bool) -> Option<Pos> {
    let d = pos.distance(chef);
    if d <= cible || (but.is_none() && d <= cible + SUIVRE_UNITE) {
        return None;
    }
    Some(but.filter(|b| !seconde || chef.distance(*b) <= SUIVRE_UNITE).unwrap_or(chef))
}

/// Ressources qui manquent aux membres à l'arrêt d'un groupe (ordre `Ravitailler`) : munitions de
/// leurs armes, carburant, provisions de leur inventaire (D-05).
pub(super) fn besoins_des_membres<'a>(
    catalogue: &Catalogue,
    membres: impl Iterator<Item = Membre<'a>>,
) -> BTreeSet<IdRessource> {
    let mut besoins = BTreeSet::new();
    for (u, m, feu, carburant, sante) in membres {
        if m.vitesse[0].hypot(m.vitesse[1]) >= ARRET {
            continue;
        }
        let Some(t) = catalogue.unite(u.genre) else { continue };
        for (d, e) in t.armes.iter().zip(feu.map(|f| f.armes.as_slice()).unwrap_or_default()) {
            let Some(arme) = catalogue.arme(d.arme) else { continue };
            let coups = arme.munitions.iter().zip(&d.coups).zip(&e.munitions);
            besoins.extend(coups.filter(|((_, dotation), porte)| porte < dotation).map(|((x, _), _)| x.ressource));
        }
        if let (Some(c), Some(v)) = (carburant, t.vehicule.as_ref())
            && c.litres < v.reservoir
        {
            besoins.insert(v.carburant);
        }
        if let (Some(s), Some(r), Some(repas)) = (sante, catalogue.sante(), catalogue.repas(t)) {
            let plein = crate::sante::plein(Some(t)).par_ressource(r, repas);
            let porte = s.provisions.par_ressource(r, repas);
            // Ses piles, il ne les change qu'à moitié vides (A-11).
            let part = |x: IdRessource| if x == r.piles { A_CHANGER } else { 1.0 };
            let manque = |(plein, porte): &(&(IdRessource, f32), (IdRessource, f32))| porte.1 < plein.1 * part(plein.0);
            besoins.extend(plein.iter().zip(porte).filter(manque).map(|(x, _)| x.0));
        }
    }
    besoins
}

#[cfg(test)]
mod tests {
    use beta1_common::geo::TileId;

    use super::*;

    #[test]
    fn l_escorte_suit_son_chef_sans_le_coller() {
        let ici = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };
        let a = |x: f32| ici.offset([x, 0.0]);
        let but = |chef: f32, but: Option<f32>, seconde| but_d_escorte(ici, a(chef), 30.0, but.map(a), seconde);
        assert_eq!(but(29.0, Some(20.0), true), None, "arrivé");
        assert_eq!(but(30.0 + SUIVRE_UNITE, None, true), None, "arrêté, il ne repart pas pour si peu");
        assert_eq!(but(200.0, None, false), Some(a(200.0)));
        // En route, le but ne change qu'une fois par seconde, et si le chef s'en est écarté.
        let loin = 201.0 + SUIVRE_UNITE;
        assert_eq!(but(loin, Some(200.0), false), Some(a(200.0)));
        assert_eq!(but(loin, Some(200.0), true), Some(a(loin)));
        assert_eq!(but(201.0, Some(200.0), true), Some(a(200.0)));
    }
}
