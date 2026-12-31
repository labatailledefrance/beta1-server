//! Fret maritime (D-03, G-03) : un navire porte les stocks d'un port à un autre ([`crate::fret`]).
//!
//! Il va mouiller devant le port de chargement ([`Escales`]), y charge, va au port de déchargement, par la haute mer
//! s'il le faut ([`super::traversee`]), et l'y laisse.
//!
//! Toutes les [`PERIODE`] ticks, [`conduire`] fait avancer chaque liaison d'une étape et décharge ; [`charger`]
//! demande ensuite aux dépôts du port de quoi remplir les cales ; [`recevoir`] y met ce que la logistique a cédé au
//! même tick, tel que c'est emballé.

use bevy::prelude::*;

use beta1_common::catalogue::TypeNavire;
use beta1_common::geo::Pos;
use beta1_common::protocol::{CaleVue, Consigne, EtatFret, MAX_LOTS};

use super::avaries::Coque;
use super::soutes::Soutes;
use super::traversee::Traversee;
use super::{Cale, Nage, Navire, OrdreNavire, sans_route};
use crate::app::{Phase, Tick, a_son_tour, secondes};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::fret::{Contenant, PERIODE, Quai, Voyage, au_lieu, remplir};
use crate::horaire;
use crate::logistique::{
    DemandeDeFret, Depots, DepotsPrets, LivraisonDeFret, Service, StocksDeLieu, conteneurs_vus, emballes_vus, lots_vus,
};
use crate::navigation::RouteMer;
use crate::navigation::escales::Escales;
use crate::quais::Debarquements;
use crate::unites::combat::Feu;
use crate::unites::{OrdreJoueur, ReceptionOrdres};

/// Un navire sans mouillage assez profond en cherche un autre toutes les minutes (ticks) : une place s'est peut-être
/// libérée.
const REPRISE: u64 = secondes(60);

/// Liaison de fret d'un navire, s'il en a une.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct LiaisonFret(pub Option<Voyage>);

crate::etat::format::sauver_newtype!(LiaisonFret);

/// Ajoute le fret au plugin des navires.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_composant::<Navire, LiaisonFret>("navires.fret");
    app.add_systems(FixedUpdate, ordonner.in_set(Phase::Entrees).after(ReceptionOrdres))
        .add_systems(
            FixedUpdate,
            charger
                .in_set(Phase::Logistique)
                .after(Debarquements)
                .after(DepotsPrets)
                .after(crate::production::DemandesDesSites)
                .before(Service),
        )
        .add_systems(FixedUpdate, recevoir.in_set(Phase::Logistique).after(Service));
}

/// L'ordre donne sa liaison à un navire qui a des cales ; tout autre ordre y met fin.
fn ordonner(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<OrdreJoueur>,
    mut navires: Query<(&Navire, &Cale, &mut LiaisonFret)>,
) {
    for o in lus.read() {
        for (n, cale, mut fret) in navires.iter_mut().filter(|(n, ..)| o.unites.contains(&n.numero)) {
            let nouveau = match &o.consigne {
                Consigne::Fret(liaison) => {
                    let des_cales = catalogue.navire(n.genre).is_some_and(|t| t.charge > 0.0 && !t.embarcation);
                    des_cales.then(|| Voyage::nouveau(liaison.clone(), !cale.stock.est_vide()))
                }
                _ => None,
            };
            fret.set_if_neq(LiaisonFret(nouveau));
        }
    }
}

/// Un navire et sa liaison ; sans [`Nage`], il est en haute mer.
type EnLiaison = (
    &'static Navire,
    Option<&'static Nage>,
    &'static mut OrdreNavire,
    (&'static Traversee, &'static RouteMer, &'static Soutes, &'static Coque),
    &'static mut Cale,
    &'static mut LiaisonFret,
);

/// Fait avancer chaque liaison : le navire rejoint son port, y attend une garnison, y décharge.
pub fn conduire(
    (tick, catalogue, escales): (Res<Tick>, Res<Catalogue>, Escales),
    mut navires: Query<EnLiaison>,
    mut depots: MessageWriter<StocksDeLieu>,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS) || navires.iter().all(|(.., f)| f.0.is_none()) {
        return;
    }
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let mut pris: Vec<(u32, Pos)> =
        liste.iter().filter_map(|(n, nage, ..)| Some((n.numero, nage.as_ref()?.pos))).collect();
    for (n, nage, ordre, (traversee, route, soutes, coque), cale, fret) in &mut liste {
        let (Some(mut v), Some(t)) = (fret.0.clone(), catalogue.navire(n.genre)) else { continue };
        let Some(port) = v.lieu(&escales.tenue.lieux).filter(|&k| escales.escale(k).is_some()) else {
            info!(numero = n.numero, "navire : ce lieu n'est pas un port");
            fret.0 = None;
            continue;
        };
        let en_route = v.mouillage.is_some_and(|but| **ordre == OrdreNavire::Rejoindre { but });
        if en_route && !soutes.attend && sans_route(ordre, traversee, &route.0) {
            // Une eau assez profonde, mais que rien ne relie à la sienne.
            **ordre = OrdreNavire::Tenir;
            fret.0 = Some(Voyage { etat: EtatFret::PeuProfond, mouillage: None, ..v });
            continue;
        }
        if en_route {
            v.etat = if soutes.attend { EtatFret::SansCarburant } else { EtatFret::EnRoute };
            fret.set_if_neq(LiaisonFret(Some(v)));
            continue;
        }
        if v.etat == EtatFret::PeuProfond && !a_son_tour(tick.0, REPRISE, horaire::QUAIS) {
            continue;
        }
        let arrete = |x: &Nage| **ordre == OrdreNavire::Tenir && x.vitesse == 0.0;
        if !nage.is_some_and(|x| arrete(x) && escales.y_est(port, x.pos)) {
            if coque.hors_de_combat() {
                fret.0 = None;
                continue;
            }
            let autres: Vec<Pos> = pris.iter().filter(|(k, _)| *k != n.numero).map(|(_, p)| *p).collect();
            v.mouillage = escales.mouillage(port, t, &autres);
            v.etat = if v.mouillage.is_some() { EtatFret::EnRoute } else { EtatFret::PeuProfond };
            if let Some(but) = v.mouillage {
                info!(numero = n.numero, "navire : fret, il rejoint « {} »", escales.tenue.lieux.nom(port));
                pris.push((n.numero, but));
                **ordre = OrdreNavire::Rejoindre { but };
            }
        } else {
            let decharge = v.decharge;
            let port_tenu = (escales.tenue.tenu(port), quai(&escales, port, t));
            let (suite, laisse) = au_lieu(&catalogue, v, port_tenu, &cale.stock);
            if let Some((reste, stock)) = laisse {
                cale.stock = reste;
                depots.write(StocksDeLieu { lieu: port, stock });
            }
            if decharge && suite.as_ref().is_none_or(|x| !x.decharge) {
                info!(numero = n.numero, "navire : fret déchargé à « {} »", escales.tenue.lieux.nom(port));
            }
            fret.set_if_neq(LiaisonFret(suite));
            continue;
        }
        fret.set_if_neq(LiaisonFret(Some(v)));
    }
}

/// Ce que ce port a, à cette heure, pour un navire de type `t`.
fn quai(escales: &Escales, port: u32, t: &TypeNavire) -> Quai {
    let part = escales.part(port, t);
    escales.escale(port).map_or(Quai { debit: 0.0, levage: 0.0 }, |(_, e)| Quai::de(&e, part))
}

/// Les navires au port de chargement demandent de quoi remplir leurs cales ; plein, ou le port vidé, un navire
/// passe à la suite.
pub(super) fn charger(
    (tick, catalogue, escales): (Res<Tick>, Res<Catalogue>, Escales),
    mut navires: Query<(&Navire, &Cale, &mut LiaisonFret), With<Nage>>,
    depots: Depots,
    mut demandes: MessageWriter<DemandeDeFret>,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::QUAIS) {
        return;
    }
    for (n, cale, mut fret) in &mut navires {
        let Some(v) = fret.0.as_ref().filter(|v| v.a_charger()) else { continue };
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let lieux = &escales.tenue.lieux;
        let Some(port) = v.lieu(lieux) else { continue };
        let quai = quai(&escales, port, t);
        let c = Contenant { numero: n.numero, stock: &cale.stock, charge: t.charge, cargaison: t.cargaison, quai };
        match remplir((&catalogue, lieux), depots.ouverts(), v, c) {
            Ok((suite, sienne)) => {
                fret.set_if_neq(LiaisonFret(Some(suite)));
                demandes.write_batch(sienne);
            }
            Err(suite) => {
                if !cale.stock.est_vide() {
                    info!(numero = n.numero, "navire : {:.0} t de fret à bord", cale.masse(&catalogue) / 1000.0);
                }
                fret.set_if_neq(LiaisonFret(suite));
            }
        }
    }
}

/// Met en cale ce que les dépôts du port ont cédé.
pub(super) fn recevoir(mut livraisons: MessageReader<LivraisonDeFret>, mut navires: Query<(&Navire, &mut Cale)>) {
    for l in livraisons.read() {
        if let Some((_, mut cale)) = navires.iter_mut().find(|(n, _)| n.numero == l.contenant) {
            cale.stock.absorber(l.stock.clone());
        }
    }
}

/// Ce qu'un navire a à bord, tel que le client le voit ; `None` : rien, ni liaison, ni soutes.
pub fn cale_vue(
    catalogue: &Catalogue,
    (n, cale, fret, soutes, feu): (&Navire, &Cale, &LiaisonFret, &Soutes, Option<&Feu>),
) -> Option<CaleVue> {
    let t = catalogue.navire(n.genre)?;
    let vue = CaleVue {
        numero: n.numero,
        lots: lots_vus(&cale.stock.lots, MAX_LOTS),
        emballes: emballes_vus(&cale.stock.emballes, MAX_LOTS),
        conteneurs: conteneurs_vus(&cale.stock.conteneurs),
        liaison: fret.0.as_ref().map(Voyage::vue),
        carburant: soutes.jauge(t.propulsion.as_ref()),
        attend: soutes.attend,
        obus: t.canon.map(|_| soutes.obus),
        munitions: feu.and_then(|f| f.jauge(&t.armes)),
    };
    let rien = CaleVue { numero: n.numero, ..CaleVue::default() };
    (vue != rien).then_some(vue)
}
