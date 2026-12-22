//! Ordres logistiques donnés aux véhicules qui ont du fret (D-03, D-05) : l'ordre que devient
//! une consigne ([`ordre`]), et l'avancement de ceux qui emballent, déballent ou transvasent
//! ([`suivre`]) ; ce qui manque à un groupe à ravitailler ([`besoins_des_membres`]). Le travail
//! lui-même est au plugin de la logistique ([`crate::logistique::emballage`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::Pos;
use beta1_common::protocol::Consigne;

use super::combat::{ARRET, Feu};
use super::{
    ARRIVEE_UNITE, Etape, EtapeAppro, EtapeRavitaillement, EtapeTravail, Mobile, Ordre, PERIODE_CHANTIER, SUIVRE_UNITE,
    Trajet, Unite, a_du_fret, au_depot, trajet_fini,
};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::logistique::{Depot, EtapeFinie, RAYON_MOBILE};
use crate::sante::Sante;
use crate::vehicules::Carburant;

/// Ordre d'un véhicule `u` qui reçoit une consigne logistique au tick `depuis` ; `None` : il
/// n'a pas de fret, ou ce qu'elle désigne n'existe pas. `groupes` : groupe de chaque unité.
pub(super) fn ordre(
    consigne: &Consigne,
    catalogue: &Catalogue,
    u: &Unite,
    groupes: &BTreeMap<u32, u32>,
    depots: &Query<&Depot>,
    depuis: u64,
) -> Option<Ordre> {
    if !a_du_fret(catalogue, u.genre) {
        return None;
    }
    let place = |n: u32| depots.iter().find(|d| d.numero == n && d.navire.is_none()).map(|d| d.pos);
    let connue = |r: u16| catalogue.ressource(IdRessource(r)).map(|_| IdRessource(r));
    // Emballer ou déballer : jamais les corps.
    let au_travail = |depot, r, quantite, colis| {
        let ressource = connue(r).filter(|&r| catalogue.sante().is_none_or(|s| s.corps != r))?;
        catalogue.emballages()?;
        let but = Some(place(depot)?);
        Some(Ordre::Emballer { depot, ressource, quantite, colis, etape: EtapeTravail::EnRoute, but, depuis })
    };
    match *consigne {
        Consigne::Approvisionner { zone } => {
            Some(Ordre::Approvisionner { zone, depot: None, etape: EtapeAppro::Bilan, but: None, depuis })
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
    depots: Query<&Depot>,
    vehicules: Query<(&Unite, &Mobile)>,
    mut unites: Query<(&Unite, &Mobile, &Trajet, &mut Ordre)>,
) {
    let finies: BTreeSet<(u32, u64)> = finies.read().map(|f| (f.unite, f.depuis)).collect();
    let seconde = tick.0.is_multiple_of(PERIODE_CHANTIER);
    let position = |n: u32| vehicules.iter().find(|(u, _)| u.numero == n).map(|(_, m)| m.pos);
    let sans_chemin = |t: &Trajet, but: Pos| t.pour == Some(but) && t.echec;
    for (u, m, trajet, mut ordre) in &mut unites {
        let nouveau = match *ordre {
            Ordre::Emballer { depot, ressource, quantite, colis, etape, but, depuis } => {
                let ici = depots.iter().find(|d| d.numero == depot).map(|d| (d.pos, d.rayon));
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
            info!("véhicule {} : ordre de manutention terminé", u.numero);
        }
        *ordre = nouveau;
    }
}

/// Un membre d'un groupe à ravitailler : identité, position, munitions, carburant, provisions.
type Membre<'a> = (&'a Unite, &'a Mobile, Option<&'a Feu>, Option<&'a Carburant>, Option<&'a Sante>);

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
        if let (Some(s), Some(r)) = (sante, catalogue.sante()) {
            let plein = crate::sante::plein(Some(t)).par_ressource(r);
            let porte = s.provisions.par_ressource(r);
            besoins.extend(plein.iter().zip(porte).filter(|(plein, porte)| porte.1 < plein.1).map(|(x, _)| x.0));
        }
    }
    besoins
}
