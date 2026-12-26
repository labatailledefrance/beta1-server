//! Fret (D-03, G-03) : porter les stocks d'un lieu à un autre, par navire ou par train.
//!
//! Un ordre ([`beta1_common::protocol::Consigne::Fret`]) : aller au lieu de chargement, y charger ce que ses dépôts
//! ont, aller au lieu de déchargement, l'y laisser ; une fois, ou sans fin. Déjà chargé, le contenant commence par
//! décharger. Un autre ordre y met fin : la cargaison reste à bord.
//!
//! Toutes les [`PERIODE`] ticks, au débit des dockers ou des manutentionnaires du lieu (au catalogue), il charge **la
//! même part de tout** : trop petit pour ce qu'il y a, il emporte un peu de chaque ressource, pas la première venue.
//!
//! Ici, les seules règles communes, sans rien écrire : chaque domaine a ses contenants, les y mène
//! ([`crate::navires::fret`], [`crate::trains`]), et range ce qu'ils portent.
//!
//! Encore simplifié : les palettes et les conteneurs restent au lieu, comme pour tout ce qui puise à un dépôt.

use std::collections::BTreeMap;

use beta1_common::catalogue::{Cargaison, IdRessource};
use beta1_common::geo::Pos;
use beta1_common::protocol::{EtatFret, Liaison, LiaisonVue, MAX_LOTS, TICKS_PER_SECOND};

use crate::app::secondes;
use crate::catalogue::Catalogue;
use crate::lieux::Lieux;
use crate::logistique::{Demande, Demandeur, Depot, Livraison, VIDE, disponibles, retirer};

/// Période du fret et des pleins (ticks) : 10 s.
pub const PERIODE: u64 = secondes(10);

/// Une cargaison : (ressource, quantité), ressources strictement croissantes.
pub type Lots = Vec<(IdRessource, f32)>;

/// Masse (kg) de ces lots.
pub fn masse(catalogue: &Catalogue, lots: &[(IdRessource, f32)]) -> f32 {
    lots.iter().map(|&(r, q)| catalogue.ressource(r).map_or(0.0, |t| t.masse * q)).sum()
}

/// Ramène ces lots à `au_plus` kg : la même part de chaque ressource, en quantités entières, au moins une. Un
/// contenant trop petit pour ce qu'il y a emporte un peu de tout.
pub fn reduire(catalogue: &Catalogue, lots: &mut Lots, au_plus: f32) {
    let total = masse(catalogue, lots);
    if total > au_plus {
        let part = (au_plus / total).max(0.0);
        lots.iter_mut().for_each(|(_, q)| *q = (*q * part).ceil().min(*q));
    }
    lots.retain(|(_, q)| *q > VIDE);
}

/// Prend au plus `charge` kg de ces lots, la même part de chaque ressource (au moins une unité) : le premier voyage
/// porte déjà un peu de tout.
pub fn prendre(catalogue: &Catalogue, lots: &mut Lots, charge: f32) -> Lots {
    let mut pris = lots.clone();
    reduire(catalogue, &mut pris, charge);
    oter(lots, &pris);
    pris
}

/// Ôte `pris` de ces lots.
pub fn oter(lots: &mut Lots, pris: &[(IdRessource, f32)]) {
    for &(r, q) in pris {
        retirer(lots, r, q);
    }
}

/// Ce que des manutentionnaires de ce débit (kg/s) manipulent en une période (kg).
pub fn par_periode(debit: f32) -> f32 {
    debit * PERIODE as f32 / TICKS_PER_SECOND as f32
}

/// Où en est un contenant de sa liaison.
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
    /// Mouillage où va un navire ; un train n'en a pas.
    pub mouillage: Option<Pos>,
}

crate::etat::format::sauver_struct!(Voyage { liaison, decharge, charge, etat, mouillage });

impl Voyage {
    /// Une liaison qui commence ; `plein` : le contenant a déjà une cargaison.
    pub fn nouveau(liaison: Liaison, plein: bool) -> Voyage {
        let decharge = liaison.vers.is_some() && (plein || liaison.de.is_none());
        Voyage { liaison, decharge, charge: false, etat: EtatFret::EnRoute, mouillage: None }
    }

    /// Son étape finie, la suivante ; `None` : la liaison l'est aussi.
    pub fn suite(self) -> Option<Voyage> {
        let decharge = !self.decharge;
        let encore = if decharge {
            self.liaison.vers.is_some()
        } else {
            self.liaison.de.is_some() && (self.liaison.navette || !self.charge)
        };
        encore.then_some(Voyage { decharge, charge: decharge, etat: EtatFret::EnRoute, mouillage: None, ..self })
    }

    /// Le lieu de son étape ; `None` : la carte ne l'a pas.
    pub fn lieu(&self, lieux: &Lieux) -> Option<u32> {
        self.liaison.port(self.decharge).and_then(|p| lieux.indice(p.categorie, p.rang))
    }

    /// Il est arrivé, le lieu est tenu, et il y charge.
    pub fn a_charger(&self) -> bool {
        !self.decharge && self.etat == EtatFret::AuPort
    }

    /// Tel que le client le voit.
    pub fn vue(&self) -> LiaisonVue {
        LiaisonVue { liaison: self.liaison.clone(), decharge: self.decharge, etat: self.etat }
    }
}

/// Un contenant qui a `lots` à bord est arrivé au lieu de son étape, `tenu` ou non : rend où il en est, et ce qu'il y
/// laisse, à `debit` (kg/s) pendant une période.
pub fn au_lieu(
    catalogue: &Catalogue,
    v: Voyage,
    (tenu, debit): (bool, f32),
    lots: &[(IdRessource, f32)],
) -> (Option<Voyage>, Lots) {
    if !tenu {
        return (Some(Voyage { etat: EtatFret::SansGarnison, ..v }), Lots::new());
    }
    let v = Voyage { etat: EtatFret::AuPort, ..v };
    if !v.decharge {
        return (Some(v), Lots::new());
    }
    let mut reste = lots.to_vec();
    let laisses = prendre(catalogue, &mut reste, par_periode(debit));
    (if reste.is_empty() { v.suite() } else { Some(v) }, laisses)
}

/// Un contenant qui charge : son numéro, ce qu'il a déjà, et ce qu'il porte au plus (kg).
#[derive(Debug, Clone, Copy)]
pub struct Contenant<'a> {
    /// Numéro.
    pub numero: u32,
    /// Ce qu'il a à bord.
    pub lots: &'a [(IdRessource, f32)],
    /// Charge utile (kg).
    pub charge: f32,
    /// Ce qu'il prend : un pétrolier n'emporte pas d'acier (G-03).
    pub cargaison: Cargaison,
    /// Ce que le lieu manipule pour lui (kg/s).
    pub debit: f32,
}

/// Ce que demande aux dépôts du lieu un contenant qui y charge ([`Voyage::a_charger`]). `Err` : il est plein, ou le
/// lieu n'a plus rien pour lui, et voici où il en est ; sans rien à bord ni rien à charger, il attend.
pub fn remplir<'a>(
    (catalogue, lieux): (&Catalogue, &Lieux),
    depots: impl Iterator<Item = &'a Depot>,
    v: &Voyage,
    c: Contenant,
) -> Result<Vec<Demande>, Option<Voyage>> {
    let ici = v.lieu(lieux).and_then(|k| Some((lieux.position(k)?, lieux.genre(catalogue, k)?)));
    let Some((pos, genre)) = ici else { return Err(None) };
    let corps = catalogue.sante().map(|s| s.corps);
    let voulue = |r: IdRessource| {
        let liste = &v.liaison.ressources;
        Some(r) != corps && (liste.is_empty() || liste.binary_search(&r.0).is_ok())
    };
    let mut la: Lots = disponibles(depots, pos, genre.rayon).into_iter().collect();
    la.retain(|&(r, _)| voulue(r) && catalogue.ressource(r).is_some_and(|t| c.cargaison.prend(t.unite)));
    let place = c.charge - masse(catalogue, c.lots);
    let au_plus = place.min(par_periode(c.debit));
    let choix = if place > VIDE { choisir(catalogue, c.lots, &la, au_plus) } else { Lots::new() };
    if choix.is_empty() {
        return Err(match c.lots.is_empty() {
            true => Some(Voyage { etat: EtatFret::RienACharger, ..v.clone() }),
            false => v.clone().suite(),
        });
    }
    let demandeur = Demandeur::Fret(c.numero);
    let demande =
        |(ressource, quantite)| Demande { demandeur, pos, ressource, secours: None, quantite, portee: genre.rayon };
    Ok(choix.into_iter().map(demande).collect())
}

/// Ce qu'un contenant qui a `a_bord` demande de ce qu'il y a (`la`), pour `masse` kg ([`reduire`]) ; [`MAX_LOTS`]
/// ressources à bord au plus, celles qui y sont déjà d'abord.
fn choisir(catalogue: &Catalogue, a_bord: &[(IdRessource, f32)], la: &[(IdRessource, f32)], masse: f32) -> Lots {
    let deja = |r: IdRessource| a_bord.iter().any(|x| x.0 == r);
    let mut nouvelles = MAX_LOTS.saturating_sub(a_bord.len());
    let mut choix = Lots::with_capacity(la.len());
    for &(r, q) in la {
        if !deja(r) {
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

/// Ce que les dépôts ont servi à chaque contenant, par son numéro.
pub fn recus<'a>(livraisons: impl Iterator<Item = &'a Livraison>) -> BTreeMap<u32, Lots> {
    let mut recus: BTreeMap<u32, Lots> = BTreeMap::new();
    for l in livraisons {
        if let Demandeur::Fret(n) = l.demandeur {
            recus.entry(n).or_default().push((l.ressource, l.quantite));
        }
    }
    recus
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
        let masse = |v: &[(IdRessource, f32)]| masse(&c, v);
        // Deux tonnes sur quatre : la moitié de chacune. Assez de place : tout.
        let moitie = choisir(&c, &[], &la, 2000.0);
        assert!((masse(&moitie) - 2000.0).abs() < 2.0, "{moitie:?}");
        assert!(moitie.iter().zip(&la).all(|(a, b)| a.0 == b.0 && (a.1 / b.1 - 0.5).abs() < 1e-3), "{moitie:?}");
        assert_eq!(choisir(&c, &[], &la, 1e6), la);
        // Les cales ont déjà trop de ressources différentes : seules celles-ci se complètent.
        let autres = (0..).map(IdRessource).filter(|x| la.iter().all(|y| y.0 != *x));
        let mut stocks: Vec<(IdRessource, f32)> = autres.take(MAX_LOTS - 1).map(|x| (x, 1.0)).collect();
        stocks.push((r("cuivre"), 1.0));
        stocks.sort_unstable_by_key(|x| x.0);
        assert_eq!(choisir(&c, &stocks, &la, 1e6), [(r("cuivre"), 1000.0)]);
    }
}
