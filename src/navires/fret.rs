//! Fret maritime (D-03, G-03) : un navire porte les stocks d'un port à un autre.
//!
//! Un ordre ([`Consigne::Fret`]) : aller mouiller devant le port de chargement ([`Escales`]), y charger ce que ses
//! dépôts ont, aller au port de déchargement, par la haute mer s'il le faut ([`super::traversee`]), l'y laisser ;
//! une fois, ou sans fin. Déjà chargé, il commence par décharger. Un autre ordre y met fin : la cargaison reste à
//! bord.
//!
//! Toutes les [`PERIODE`] ticks, [`conduire`] fait avancer chaque liaison d'une étape et décharge ; [`charger`]
//! demande ensuite aux dépôts du port de quoi remplir les cales, **la même part de tout** : un navire trop petit
//! pour ce qu'il y a emporte un peu de chaque ressource, pas la première venue. [`recevoir`] met en cale ce que la
//! logistique a servi au même tick. Le débit est celui des dockers du port, au catalogue.
//!
//! Encore simplifié : les palettes et les conteneurs restent au port, comme pour tout ce qui puise à un dépôt.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;
use beta1_common::geo::Pos;
use beta1_common::protocol::{CaleVue, Consigne, EtatFret, Liaison, LiaisonVue, MAX_LOTS, TICKS_PER_SECOND};

use super::soutes::Soutes;
use super::traversee::Traversee;
use super::{Cale, Nage, Navire, OrdreNavire, reduire, sans_route};
use crate::app::{Phase, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::lieux::Lieux;
use crate::logistique::{
    Demande, Demandeur, Depot, DepotsPrets, Livraison, Service, StocksDeLieu, VIDE, ajouter, disponibles,
};
use crate::navigation::RouteMer;
use crate::navigation::escales::Escales;
use crate::unites::{OrdreJoueur, ReceptionOrdres};

/// Période du fret et des pleins (ticks) : 10 s.
pub(super) const PERIODE: u64 = secondes(10);
/// Un navire sans mouillage assez profond en cherche un autre toutes les minutes (ticks) : une place s'est peut-être
/// libérée.
const REPRISE: u64 = secondes(60);

/// Liaison de fret d'un navire, s'il en a une.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct LiaisonFret(pub Option<Voyage>);

/// Où en est un navire de sa liaison.
#[derive(Debug, Clone, PartialEq)]
pub struct Voyage {
    /// Son ordre.
    pub liaison: Liaison,
    /// Il va décharger, ou décharge ; sinon, il va charger, ou charge.
    pub decharge: bool,
    /// Il a chargé depuis son dernier déchargement, ou depuis l'ordre.
    pub charge: bool,
    /// Où il en est, tel que le client le voit.
    pub etat: EtatFret,
    /// Mouillage où il va.
    pub mouillage: Option<Pos>,
}

crate::etat::format::sauver_newtype!(LiaisonFret);
crate::etat::format::sauver_struct!(Voyage { liaison, decharge, charge, etat, mouillage });

/// Ajoute le fret au plugin des navires.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_composant::<Navire, LiaisonFret>("navires.fret");
    app.add_systems(FixedUpdate, ordonner.in_set(Phase::Entrees).after(ReceptionOrdres))
        .add_systems(
            FixedUpdate,
            charger
                .in_set(Phase::Logistique)
                .after(super::Debarquements)
                .after(DepotsPrets)
                .after(crate::production::DemandesDesSites)
                .before(Service),
        )
        .add_systems(FixedUpdate, recevoir.in_set(Phase::Logistique).after(Service));
}

impl Voyage {
    /// Une liaison qui commence ; `plein` : le navire a déjà une cargaison.
    fn nouveau(liaison: Liaison, plein: bool) -> Voyage {
        let decharge = liaison.vers.is_some() && (plein || liaison.de.is_none());
        Voyage { liaison, decharge, charge: false, etat: EtatFret::EnRoute, mouillage: None }
    }

    /// Son étape finie, la suivante ; `None` : la liaison l'est aussi.
    fn suite(self) -> Option<Voyage> {
        let decharge = !self.decharge;
        let encore = if decharge {
            self.liaison.vers.is_some()
        } else {
            self.liaison.de.is_some() && (self.liaison.navette || !self.charge)
        };
        encore.then_some(Voyage { decharge, charge: decharge, etat: EtatFret::EnRoute, mouillage: None, ..self })
    }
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
                    des_cales.then(|| Voyage::nouveau(liaison.clone(), !cale.stocks.is_empty()))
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
    (&'static Traversee, &'static RouteMer, &'static Soutes),
    &'static mut Cale,
    &'static mut LiaisonFret,
);

/// Fait avancer chaque liaison : le navire rejoint son port, y attend une garnison, y décharge.
pub(super) fn conduire(
    (tick, catalogue, escales): (Res<Tick>, Res<Catalogue>, Escales),
    mut navires: Query<EnLiaison>,
    mut depots: MessageWriter<StocksDeLieu>,
) {
    if !tick.0.is_multiple_of(PERIODE) || navires.iter().all(|(.., f)| f.0.is_none()) {
        return;
    }
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let mut pris: Vec<(u32, Pos)> =
        liste.iter().filter_map(|(n, nage, ..)| Some((n.numero, nage.as_ref()?.pos))).collect();
    for (n, nage, ordre, (traversee, route, soutes), cale, fret) in &mut liste {
        let (Some(mut v), Some(t)) = (fret.0.clone(), catalogue.navire(n.genre)) else { continue };
        let vise = v.liaison.port(v.decharge).and_then(|p| escales.tenue.lieux.indice(p.categorie, p.rang));
        let Some((port, (_, escale))) = vise.and_then(|k| Some((k, escales.escale(k)?))) else {
            info!("navire {} : ce lieu n'est pas un port", n.numero);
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
        if v.etat == EtatFret::PeuProfond && !tick.0.is_multiple_of(REPRISE) {
            continue;
        }
        let arrete = |x: &Nage| **ordre == OrdreNavire::Tenir && x.vitesse == 0.0;
        if !nage.is_some_and(|x| arrete(x) && escales.y_est(port, x.pos)) {
            let autres: Vec<Pos> = pris.iter().filter(|(k, _)| *k != n.numero).map(|(_, p)| *p).collect();
            v.mouillage = escales.mouillage(port, t, &autres);
            v.etat = if v.mouillage.is_some() { EtatFret::EnRoute } else { EtatFret::PeuProfond };
            if let Some(but) = v.mouillage {
                info!("navire {} : fret, il rejoint « {} »", n.numero, escales.tenue.lieux.nom(port));
                pris.push((n.numero, but));
                **ordre = OrdreNavire::Rejoindre { but };
            }
        } else if !escales.tenue.tenu(port) {
            v.etat = EtatFret::SansGarnison;
        } else {
            v.etat = EtatFret::AuPort;
            if v.decharge {
                let stocks = cale.prendre(&catalogue, par_periode(escale.debit));
                if !stocks.is_empty() {
                    depots.write(StocksDeLieu { lieu: port, stocks });
                }
                if cale.stocks.is_empty() {
                    info!("navire {} : fret déchargé à « {} »", n.numero, escales.tenue.lieux.nom(port));
                    fret.0 = v.suite();
                    continue;
                }
            }
        }
        fret.set_if_neq(LiaisonFret(Some(v)));
    }
}

/// Ce que des dockers de ce débit (kg/s) manipulent en une période (kg).
pub(super) fn par_periode(debit: f32) -> f32 {
    debit * PERIODE as f32 / TICKS_PER_SECOND as f32
}

/// Les navires au port de chargement demandent de quoi remplir leurs cales ; plein, ou le port vidé, un navire
/// passe à la suite. Sans rien à bord ni rien à charger, il attend.
pub(super) fn charger(
    (tick, catalogue, lieux): (Res<Tick>, Res<Catalogue>, Res<Lieux>),
    mut navires: Query<(&Navire, &Cale, &mut LiaisonFret), With<Nage>>,
    depots: Query<&Depot>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let corps = catalogue.sante().map(|s| s.corps);
    for (n, cale, mut fret) in &mut navires {
        let Some(v) = fret.0.as_ref().filter(|v| !v.decharge && v.etat == EtatFret::AuPort) else { continue };
        let vise = v.liaison.de.and_then(|p| lieux.indice(p.categorie, p.rang));
        let port = vise.and_then(|k| Some((lieux.position(k)?, lieux.genre(&catalogue, k)?)));
        let (Some((pos, genre)), Some(t)) = (port, catalogue.navire(n.genre)) else { continue };
        let voulue = |r: IdRessource| {
            let liste = &v.liaison.ressources;
            Some(r) != corps && (liste.is_empty() || liste.binary_search(&r.0).is_ok())
        };
        let mut la: Vec<(IdRessource, f32)> = disponibles(depots.iter(), pos, genre.rayon).into_iter().collect();
        la.retain(|(r, _)| voulue(*r));
        let place = t.charge - cale.masse(&catalogue);
        let debit = genre.escale.map_or(0.0, |e| par_periode(e.debit));
        let choix = if place > VIDE { a_charger(&catalogue, cale, &la, place.min(debit)) } else { Vec::new() };
        if choix.is_empty() {
            let suite = if cale.stocks.is_empty() {
                Some(Voyage { etat: EtatFret::RienACharger, ..v.clone() })
            } else {
                info!("navire {} : {:.0} t de fret à bord", n.numero, cale.masse(&catalogue) / 1000.0);
                v.clone().suite()
            };
            fret.set_if_neq(LiaisonFret(suite));
            continue;
        }
        demandes.write_batch(choix.into_iter().map(|(ressource, quantite)| Demande {
            demandeur: Demandeur::Navire(n.numero),
            pos,
            ressource,
            quantite,
            portee: genre.rayon,
        }));
    }
}

/// Ce qu'un navire demande de ce qu'il y a (`la`), pour `masse` kg ([`reduire`]) ; [`MAX_LOTS`] ressources à bord au
/// plus, celles qui y sont déjà d'abord.
fn a_charger(catalogue: &Catalogue, cale: &Cale, la: &[(IdRessource, f32)], masse: f32) -> Vec<(IdRessource, f32)> {
    let a_bord = |r: IdRessource| cale.stocks.iter().any(|x| x.0 == r);
    let mut nouvelles = MAX_LOTS.saturating_sub(cale.stocks.len());
    let mut choix: Vec<(IdRessource, f32)> = Vec::with_capacity(la.len());
    for &(r, q) in la {
        if !a_bord(r) {
            if nouvelles == 0 {
                continue;
            }
            nouvelles -= 1;
        }
        choix.push((r, q));
    }
    reduire(catalogue, &mut choix, masse);
    choix
}

/// Met en cale ce que les dépôts du port ont servi.
pub(super) fn recevoir(mut livraisons: MessageReader<Livraison>, mut navires: Query<(&Navire, &mut Cale)>) {
    let mut recus: BTreeMap<u32, Vec<(IdRessource, f32)>> = BTreeMap::new();
    for l in livraisons.read() {
        if let Demandeur::Navire(n) = l.demandeur {
            recus.entry(n).or_default().push((l.ressource, l.quantite));
        }
    }
    if recus.is_empty() {
        return;
    }
    for (n, mut cale) in &mut navires {
        for (r, q) in recus.remove(&n.numero).into_iter().flatten() {
            ajouter(&mut cale.stocks, r, q);
        }
    }
}

/// Ce qu'un navire a à bord, tel que le client le voit ; `None` : rien, ni liaison, ni soutes.
pub fn cale_vue(
    catalogue: &Catalogue,
    (n, cale, fret, soutes): (&Navire, &Cale, &LiaisonFret, &Soutes),
) -> Option<CaleVue> {
    let t = catalogue.navire(n.genre)?;
    let vue = |v: &Voyage| LiaisonVue { liaison: v.liaison.clone(), decharge: v.decharge, etat: v.etat };
    let vue = CaleVue {
        numero: n.numero,
        lots: cale.stocks.iter().take(MAX_LOTS).map(|&(r, q)| (r.0, q)).collect(),
        liaison: fret.0.as_ref().map(vue),
        carburant: soutes.jauge(t.propulsion.as_ref()),
        attend: soutes.attend,
        obus: t.canon.map(|_| soutes.obus),
    };
    let rien = CaleVue { numero: n.numero, ..CaleVue::default() };
    (vue != rien).then_some(vue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::protocol::Port;

    fn liaison(de: bool, vers: bool, navette: bool) -> Liaison {
        let port = |rang| Port { categorie: 6, rang };
        Liaison { de: de.then(|| port(1)), vers: vers.then(|| port(2)), ressources: vec![], navette }
    }

    /// Étapes d'une liaison, jusqu'à six : vrai, il décharge.
    fn etapes(l: Liaison, plein: bool) -> Vec<bool> {
        std::iter::successors(Some(Voyage::nouveau(l, plein)), |v| v.clone().suite())
            .map(|v| v.decharge)
            .take(6)
            .collect()
    }

    #[test]
    fn chaque_ordre_a_ses_etapes() {
        assert_eq!(etapes(liaison(true, false, false), false), [false]);
        assert_eq!(etapes(liaison(true, false, false), true), [false], "il complète sa cargaison");
        assert_eq!(etapes(liaison(false, true, false), true), [true]);
        assert_eq!(etapes(liaison(true, true, false), false), [false, true]);
        assert_eq!(etapes(liaison(true, true, true), false), [false, true, false, true, false, true]);
        // Déjà chargé, il décharge d'abord, puis fait la liaison demandée.
        assert_eq!(etapes(liaison(true, true, false), true), [true, false, true]);
        assert_eq!(etapes(liaison(true, true, true), true), [true, false, true, false, true, false]);
    }

    #[test]
    fn un_peu_de_tout() {
        let mods = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/mods"));
        let c = crate::catalogue::charger(mods, &["base".to_owned()]).unwrap();
        let r = |nom| c.id_ressource(nom).unwrap();
        let mut la = vec![(r("acier"), 3000.0), (r("cuivre"), 1000.0)];
        la.sort_unstable_by_key(|x| x.0);
        let masse = |v: &[(IdRessource, f32)]| Cale { stocks: v.to_vec() }.masse(&c);
        // Deux tonnes sur quatre : la moitié de chacune. Assez de place : tout.
        let moitie = a_charger(&c, &Cale::default(), &la, 2000.0);
        assert!((masse(&moitie) - 2000.0).abs() < 2.0, "{moitie:?}");
        assert!(moitie.iter().zip(&la).all(|(a, b)| a.0 == b.0 && (a.1 / b.1 - 0.5).abs() < 1e-3), "{moitie:?}");
        assert_eq!(a_charger(&c, &Cale::default(), &la, 1e6), la);
        // Les cales ont déjà trop de ressources différentes : seules celles-ci se complètent.
        let autres = (0..).map(IdRessource).filter(|x| la.iter().all(|y| y.0 != *x));
        let mut stocks: Vec<(IdRessource, f32)> = autres.take(MAX_LOTS - 1).map(|x| (x, 1.0)).collect();
        stocks.push((r("cuivre"), 1.0));
        stocks.sort_unstable_by_key(|x| x.0);
        assert_eq!(a_charger(&c, &Cale { stocks }, &la, 1e6), [(r("cuivre"), 1000.0)]);
    }
}
