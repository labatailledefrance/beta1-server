//! Traitement des corps (A-16) : les unités affectées à un incinérateur ou à une fosse commune, un
//! **site** (ordre `TraiterCorps`).
//!
//! Comme un ordonnanceur de tâches : une fois par seconde, chaque site dresse la liste
//! des cases de 10 m de sa commune, à sa portée, qui ont des corps. Ses personnes sanitaires
//! prennent chacune la case la plus proche du point où elles déposent (un camion arrêté qui a
//! de la place, sinon le site), sans être plus nombreuses sur une case qu'elle n'a de
//! corps ; ses camions s'arrêtent à la case la plus proche du site et y restent tant
//! qu'il en reste autour.
//!
//! Une fosse commune se remplit : on n'y ramasse pas plus de corps qu'il n'y reste de places, ceux
//! de son dépôt et ceux qu'on y porte déjà comptés ; pleine, ses équipes attendent un autre ordre.
//!
//! - Une personne sans corps ([`EtapeCorps::Cherche`]) va à sa case ; le plugin des
//!   corps l'y fait ramasser ([`crate::corps::CorpsPris`]) : elle passe à `Porte`.
//! - Une personne qui porte un corps va au point de dépôt ; arrivée, elle le dépose
//!   ([`CorpsApportes`], que la logistique pose) et repart chercher.
//! - Un camion ([`EtapeCorps::Collecte`]) attend qu'elles le chargent ; plein, ou sans
//!   corps à portée, il rentre (`Retour`), décharge (`Dechargement`, la logistique ;
//!   [`crate::logistique::EtapeFinie`]) et repart.
//!
//! Sans arme, les équipes laissent les corps à moins de [`DANGER`] d'un zombie, et ceux des
//! tiles inertes qui en ont encore : on y retourne une fois la zone nettoyée.
//!
//! Sans site (jamais posé, ou une autre construction) : l'ordre devient `Tenir`. Tant
//! qu'il n'est pas bâti, il n'a pas de dépôt : ses équipes n'y portent rien.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{IdRessource, TypeUnite};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{CASE_CORPS, CASES_CORPS};

use super::{Dedans, EtapeCorps, Mobile, Ordre, Trajet, Unite};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::corps::{Corps, CorpsPris};
use crate::logistique::{Cargaison, Depot, EtapeFinie, fret};
use crate::tiles::{TileActive, TilesActives};
use crate::zombies::{Stocks, Zombies};

/// Période des choix (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);
/// Une personne dépose son corps à moins de cela du bord du site (m).
const DEPOSE: f32 = 4.0;
/// Une personne dépose son corps à moins de cela du centre du camion (m).
const DEPOSE_CAMION: f32 = 7.0;
/// Écart entre le bord du site et le point où l'on va le rejoindre (m).
const ECART_BORD: f32 = 2.0;
/// Un camion est arrivé à son point de collecte à moins de cela (m).
const ARRIVEE_COLLECTE: f32 = 10.0;
/// Un camion rentré décharge à moins de cela du bord du site (m).
const ARRIVEE_SITE: f32 = 12.0;
/// Un camion reste à son point de collecte tant qu'il y a des corps à moins de cela (m).
const RAYON_COLLECTE: f32 = 150.0;
/// Une case de corps à moins de cela d'un zombie est laissée (m) : les équipes n'ont pas d'arme.
pub const DANGER: f32 = 50.0;

/// Ordre d'une unité du type `t`, à l'ordre `actuel`, affectée au site `site` au tick
/// `depuis` : les personnes sanitaires et les véhicules qui ont un plateau ; `None` : les autres,
/// et celle qui y est déjà affectée, qui continue ce qu'elle faisait.
pub(super) fn affecter(site: u32, t: Option<&TypeUnite>, actuel: Ordre, depuis: u64) -> Option<Ordre> {
    let etape = match &t?.vehicule {
        Some(v) if v.fret.is_some_and(|f| f.volume > 0.0) => EtapeCorps::Collecte,
        None if t?.sanitaire => EtapeCorps::Cherche,
        _ => return None,
    };
    if matches!(actuel, Ordre::TraiterCorps { site: s, .. } if s == site) {
        return None;
    }
    Some(Ordre::TraiterCorps { site, etape, but: None, depuis })
}

/// Position absolue (m) d'une position, dans la zone de sa tile.
fn absolu(p: Pos) -> [f64; 2] {
    [
        f64::from(p.tile.ix) * 1000.0 + 500.0 + f64::from(p.local[0]),
        f64::from(p.tile.iy) * 1000.0 + 500.0 + f64::from(p.local[1]),
    ]
}

/// Zombies des tiles actives autour d'un site, rangés par carré de [`DANGER`] de côté.
#[derive(Default)]
struct Menaces(BTreeMap<(i64, i64), Vec<[f64; 2]>>);

impl Menaces {
    fn carre(a: [f64; 2]) -> (i64, i64) {
        ((a[0] / f64::from(DANGER)).floor() as i64, (a[1] / f64::from(DANGER)).floor() as i64)
    }

    fn ajouter(&mut self, p: Pos) {
        let a = absolu(p);
        self.0.entry(Menaces::carre(a)).or_default().push(a);
    }

    /// Un zombie à moins de [`DANGER`] de `p`.
    fn pres(&self, p: Pos) -> bool {
        let a = absolu(p);
        let (i, j) = Menaces::carre(a);
        let d2 = f64::from(DANGER) * f64::from(DANGER);
        (i - 1..=i + 1).any(|x| {
            (j - 1..=j + 1).any(|y| {
                self.0.get(&(x, y)).is_some_and(|v| {
                    v.iter().any(|z| (z[0] - a[0]) * (z[0] - a[0]) + (z[1] - a[1]) * (z[1] - a[1]) < d2)
                })
            })
        })
    }
}

/// Où une personne dépose le corps qu'elle porte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Apport {
    /// Au dépôt d'un site (son numéro).
    Depot(u32),
    /// Dans la cargaison d'un camion (son numéro).
    Vehicule(u32),
}

/// Des corps apportés par une personne (phase Decision) : la logistique les pose (phase
/// Logistique).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CorpsApportes {
    /// Où.
    pub vers: Apport,
    /// Combien.
    pub nombre: u16,
}

/// Un incinérateur ou une fosse commune, vu de ses équipes.
struct Site {
    /// Centre.
    pos: Pos,
    /// Demi-diagonale de son emprise (m).
    demi: f32,
    /// Commune où ses équipes cherchent (aucune connue : partout à portée).
    commune: Option<u32>,
    /// Portée (m).
    portee: f32,
    /// Numéro de son dépôt, une fois bâti.
    depot: Option<u32>,
    /// Corps que ses équipes peuvent encore ramasser ; `None` : autant qu'il y en a.
    places: Option<u32>,
}

impl Site {
    /// Point au bord du site, du côté de `de` : on ne marche pas dans son emprise.
    fn bord(&self, de: Pos) -> Pos {
        let v = self.pos.vector_to(de);
        let n = v[0].hypot(v[1]);
        let u = if n > 1e-3 { [v[0] / n, v[1] / n] } else { [0.0, -1.0] };
        let r = self.demi + ECART_BORD;
        self.pos.offset([u[0] * r, u[1] * r])
    }
}

/// Une case de 10 m qui a des corps : centre, clé, nombre.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CaseCorps {
    centre: Pos,
    cle: (TileId, u16),
    nombre: u16,
}

/// Centre de la case `k` de la tile `t`.
fn centre(t: TileId, k: u16) -> Pos {
    let (i, j) = (usize::from(k) % CASES_CORPS, usize::from(k) / CASES_CORPS);
    Pos { tile: t, local: [(i as f32 + 0.5) * CASE_CORPS - 500.0, (j as f32 + 0.5) * CASE_CORPS - 500.0] }
}

/// Cases de corps à la portée du site et dans sa commune, sûres, la plus proche de lui d'abord.
/// `commune_de(tile, centre)` : la commune d'une case ; `sure(tile, centre)` : pas de zombie autour.
fn cases_du_site(
    corps: &Corps,
    site: &Site,
    commune_de: impl Fn(TileId, Pos) -> Option<u32>,
    sure: impl Fn(TileId, Pos) -> bool,
) -> Vec<CaseCorps> {
    // Une tile dont le centre est au-delà de la portée plus sa demi-diagonale n'a aucune case à portée.
    let marge = site.portee + 710.0;
    let mut v: Vec<(f32, CaseCorps)> = Vec::new();
    for (&t, ct) in &corps.tiles {
        if ct.cases.is_empty() || (Pos { tile: t, local: [0.0, 0.0] }).distance(site.pos) > marge {
            continue;
        }
        for (&k, &n) in &ct.cases {
            let c = centre(t, k);
            let d = c.distance(site.pos);
            if n == 0 || d > site.portee {
                continue;
            }
            if (site.commune.is_some() && commune_de(t, c) != site.commune) || !sure(t, c) {
                continue;
            }
            v.push((d, CaseCorps { centre: c, cle: (t, k), nombre: n }));
        }
    }
    v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cle.cmp(&b.1.cle)));
    v.into_iter().map(|x| x.1).collect()
}

/// Case encore libre la plus proche de `de`.
fn plus_proche(cases: &[CaseCorps], reste: &BTreeMap<(TileId, u16), u16>, de: Pos) -> Option<CaseCorps> {
    cases
        .iter()
        .filter(|c| reste.get(&c.cle).is_some_and(|&n| n > 0))
        .map(|c| (c.centre.distance(de), c))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cle.cmp(&b.1.cle)))
        .map(|x| *x.1)
}

/// Ce que le système lit et écrit d'une unité.
type Affectee =
    (&'static Unite, &'static Mobile, &'static Trajet, &'static mut Ordre, Option<&'static Cargaison>, Has<Dedans>);
/// Une unité affectée à un site.
type Equipier<'a> = (&'a Unite, &'a Mobile, &'a Trajet, Mut<'a, Ordre>, Option<&'a Cargaison>, bool);

/// Les équipes d'un site, cette seconde : ce qu'il leur reste à prendre, et leurs camions.
struct Tournee<'a> {
    /// Numéro du site.
    numero: u32,
    /// Le site.
    site: &'a Site,
    /// Ce tick.
    tick: u64,
    /// Cases à vider, la plus proche du site d'abord.
    cases: Vec<CaseCorps>,
    /// Corps de chaque case que personne ne va encore prendre.
    reste: BTreeMap<(TileId, u16), u16>,
    /// Corps que ses équipes peuvent encore ramasser ([`Site::places`]).
    places: Option<u32>,
    /// Camions qui attendent d'être chargés : numéro, position, places pour des corps.
    camions: Vec<(u32, Pos, u16)>,
}

impl<'a> Tournee<'a> {
    fn new(numero: u32, site: &'a Site, tick: u64, cases: Vec<CaseCorps>) -> Tournee<'a> {
        let reste = cases.iter().map(|c| (c.cle, c.nombre)).collect();
        Tournee { numero, site, tick, cases, reste, places: site.places, camions: Vec::new() }
    }

    /// Ordre suivant d'un camion qui a `a_bord` corps et de la place pour `place` autres ; `None` : il
    /// continue. Arrêté à son point de collecte, les personnes peuvent le charger.
    fn un_camion(&mut self, (u, m, trajet, o, ..): &Equipier, place: f32, a_bord: f32) -> Option<Ordre> {
        let Ordre::TraiterCorps { etape, but, depuis, .. } = **o else { return None };
        let (numero, site) = (self.numero, self.site);
        let avec = |etape, but| Ordre::TraiterCorps { site: numero, etape, but, depuis };
        let nouveau = match etape {
            EtapeCorps::Collecte | EtapeCorps::Cherche | EtapeCorps::Porte => {
                let a_prendre = |x: &CaseCorps| self.reste.get(&x.cle).is_some_and(|&n| n > 0);
                let autour = |b: Pos| self.cases.iter().any(|x| a_prendre(x) && x.centre.distance(b) <= RAYON_COLLECTE);
                let garde = but.filter(|b| autour(*b));
                let cible = garde.or_else(|| self.cases.first().map(|x| x.centre));
                match (cible, site.depot) {
                    // Plein, ou plus rien à prendre : il rentre.
                    (_, Some(_)) if place < 1.0 && a_bord >= 1.0 => avec(EtapeCorps::Retour, Some(site.bord(m.pos))),
                    (None, Some(_)) if a_bord >= 1.0 => avec(EtapeCorps::Retour, Some(site.bord(m.pos))),
                    (Some(b), _) if place >= 1.0 => {
                        if m.pos.distance(b) <= ARRIVEE_COLLECTE || fini(trajet, b) {
                            self.camions.push((u.numero, m.pos, place.floor().min(f32::from(u16::MAX)) as u16));
                        }
                        avec(EtapeCorps::Collecte, Some(b))
                    }
                    // Rien à prendre et vide : il attend au site.
                    _ => {
                        let attente = site.depot.map(|_| but.unwrap_or_else(|| site.bord(m.pos)));
                        avec(EtapeCorps::Collecte, attente)
                    }
                }
            }
            EtapeCorps::Retour if site.depot.is_none() => avec(EtapeCorps::Collecte, None),
            EtapeCorps::Retour => {
                let b = but.unwrap_or_else(|| site.bord(m.pos));
                if m.pos.distance(site.pos) <= site.demi + ARRIVEE_SITE || fini(trajet, b) {
                    let etape = EtapeCorps::Dechargement;
                    Ordre::TraiterCorps { site: numero, etape, but: None, depuis: self.tick }
                } else {
                    avec(EtapeCorps::Retour, Some(b))
                }
            }
            EtapeCorps::Dechargement => return None,
        };
        Some(nouveau)
    }

    /// Ordre suivant d'une personne en `pos`, à l'ordre `ordre`, et le corps qu'elle dépose.
    fn une_personne(&mut self, pos: Pos, ordre: Ordre) -> (Ordre, Option<CorpsApportes>) {
        let Ordre::TraiterCorps { mut etape, mut but, depuis, .. } = ordre else { return (ordre, None) };
        let site = self.site;
        // Point de dépôt : le camion arrêté le plus proche qui a de la place, sinon le site bâti.
        let camion = self
            .camions
            .iter()
            .enumerate()
            .filter(|(_, c)| c.2 > 0)
            .min_by(|a, b| a.1.1.distance(pos).total_cmp(&b.1.1.distance(pos)).then(a.1.0.cmp(&b.1.0)))
            .map(|(i, c)| (i, c.0, c.1));
        let mut vers = None;
        if etape == EtapeCorps::Porte {
            match (camion, site.depot) {
                (Some((i, n, p)), _) if pos.distance(p) <= DEPOSE_CAMION => {
                    self.camions[i].2 -= 1;
                    vers = Some(Apport::Vehicule(n));
                }
                (Some((_, _, p)), _) => but = Some(p),
                (None, Some(d)) if pos.distance(site.pos) <= site.demi + DEPOSE => vers = Some(Apport::Depot(d)),
                (None, Some(_)) => {
                    but = but.filter(|b| b.distance(site.pos) <= site.demi + ECART_BORD + 0.5);
                    but = but.or_else(|| Some(site.bord(pos)));
                }
                // Ni camion ni site bâti : elle attend, son corps sur l'épaule.
                (None, None) => but = None,
            }
            if vers.is_some() {
                (etape, but) = (EtapeCorps::Cherche, None);
            }
        }
        if etape != EtapeCorps::Porte {
            etape = EtapeCorps::Cherche;
            let depot = camion.map(|(_, _, p)| p).or_else(|| site.depot.map(|_| site.pos));
            but = depot.and_then(|d| self.prendre(but, d));
        }
        let ordre = Ordre::TraiterCorps { site: self.numero, etape, but, depuis };
        (ordre, vers.map(|vers| CorpsApportes { vers, nombre: 1 }))
    }

    /// Où une personne va prendre un corps, qui n'est plus à prendre : à sa case (`but`) tant qu'il y
    /// en a, sinon à la plus proche du point de dépôt `depot` ; nulle part si la fosse n'a plus de place.
    fn prendre(&mut self, but: Option<Pos>, depot: Pos) -> Option<Pos> {
        if self.places == Some(0) {
            return None;
        }
        let sienne = but
            .and_then(|b| crate::corps::case(b.local).map(|c| (b.tile, c)))
            .filter(|c| self.reste.get(c).is_some_and(|&n| n > 0));
        let c = sienne.or_else(|| plus_proche(&self.cases, &self.reste, depot).map(|c| c.cle))?;
        *self.reste.get_mut(&c)? -= 1;
        self.places = self.places.map(|n| n - 1);
        Some(centre(c.0, c.1))
    }
}

/// Le trajet vers `but` est fini, arrivé ou non.
fn fini(t: &Trajet, but: Pos) -> bool {
    t.pour == Some(but) && (t.echec || t.pas.is_empty())
}

/// Corps ramassés (`pris`, par numéro) et déchargements finis : (unité, tick de l'étape).
fn avancer(liste: &mut [Equipier], pris: &BTreeSet<u32>, finies: &BTreeSet<(u32, u64)>) {
    for (u, _, _, o, ..) in liste {
        let Ordre::TraiterCorps { site, etape, depuis, .. } = **o else { continue };
        let etape = match etape {
            EtapeCorps::Cherche if pris.contains(&u.numero) => EtapeCorps::Porte,
            EtapeCorps::Dechargement if finies.contains(&(u.numero, depuis)) => EtapeCorps::Collecte,
            _ => continue,
        };
        **o = Ordre::TraiterCorps { site, etape, but: None, depuis };
    }
}

/// Les sites où des unités sont affectées, par numéro ; `None` : il n'existe plus, ou n'en est pas un.
fn sites_des_ordres(
    catalogue: &Catalogue,
    id_corps: IdRessource,
    liste: &[Equipier],
    constructions: &Query<&Construction>,
    depots: &Query<&Depot>,
) -> BTreeMap<u32, Option<Site>> {
    let mut sites: BTreeMap<u32, Option<Site>> = BTreeMap::new();
    for (.., o, cargaison, _) in liste {
        let Ordre::TraiterCorps { site: numero, etape, .. } = **o else { continue };
        let site = sites.entry(numero).or_insert_with(|| {
            let c = constructions.iter().find(|c| c.numero == numero)?;
            let t = catalogue.construction(c.genre)?;
            let portee = t.traitement?.portee;
            let depot = depots.iter().find(|d| d.construction == Some(numero));
            let attendent = depot.map_or(0.0, |d| d.quantite(id_corps)).ceil() as u32;
            Some(Site {
                pos: c.pos,
                demi: t.longueur.hypot(t.largeur) / 2.0,
                commune: c.commune,
                portee,
                depot: depot.map(|d| d.numero),
                places: depot.and_then(|d| d.traites?.reste()).map(|n| n.saturating_sub(attendent)),
            })
        });
        // Les corps en chemin ont déjà leur place dans la fosse.
        if let Some(Site { places: Some(n), .. }) = site {
            let a_bord = cargaison.map_or(0, |c| c.quantite(id_corps).ceil() as u32);
            *n = n.saturating_sub(a_bord + u32::from(etape == EtapeCorps::Porte));
        }
    }
    sites
}

/// Zombies des tiles actives à portée du site.
fn menaces_du_site(site: &Site, actives: &TilesActives, zombies: &Query<&Zombies>) -> Menaces {
    let mut menaces = Menaces::default();
    for (&tile, &e) in &actives.0 {
        if (Pos { tile, local: [0.0, 0.0] }).distance(site.pos) > site.portee + 710.0 + DANGER {
            continue;
        }
        for z in zombies.get(e).map(|z| z.liste.as_slice()).unwrap_or_default() {
            menaces.ajouter(Pos { tile, local: z.local });
        }
    }
    menaces
}

/// Fait avancer les ordres `TraiterCorps` (phase Decision, avant le calcul des trajets) : à
/// chaque tick, les corps ramassés et les déchargements finis ; une fois par seconde, les
/// cases visées, les dépôts et les allers et retours des camions.
#[allow(clippy::too_many_arguments)]
pub(crate) fn traiter(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    corps: Res<Corps>,
    controle: Option<Res<crate::controle::Controle>>,
    (actives, tiles, zombies, stocks): (Res<TilesActives>, Query<&TileActive>, Query<&Zombies>, Res<Stocks>),
    (constructions, depots): (Query<&Construction>, Query<&Depot>),
    (mut pris, mut finies): (MessageReader<CorpsPris>, MessageReader<EtapeFinie>),
    mut apportes: MessageWriter<CorpsApportes>,
    mut unites: Query<Affectee>,
) {
    let pris: BTreeSet<u32> = pris.read().map(|x| x.unite).collect();
    let finies: BTreeSet<(u32, u64)> = finies.read().map(|f| (f.unite, f.depuis)).collect();
    let seconde = tick.0.is_multiple_of(PERIODE);
    if pris.is_empty() && finies.is_empty() && !seconde {
        return;
    }
    let mut liste: Vec<Equipier> = unites.iter_mut().filter(|x| matches!(*x.3, Ordre::TraiterCorps { .. })).collect();
    liste.sort_unstable_by_key(|x| x.0.numero);
    avancer(&mut liste, &pris, &finies);
    if liste.is_empty() || !seconde {
        return;
    }
    let Some(id_corps) = catalogue.sante().map(|s| s.corps) else { return };
    // Commune d'une case : la carte de sa tile si elle est active, sinon la commune principale de la tile.
    let communes = controle.as_ref().and_then(|c| c.communes.clone());
    let commune_de = |t: TileId, c: Pos| -> Option<u32> {
        match actives.0.get(&t).and_then(|&e| tiles.get(e).ok()) {
            Some(x) => x.terrain.communes.as_ref().and_then(|com| com.code_10m(c.local)),
            None => communes.as_ref().and_then(|j| j.principale(t).map(|k| j.codes[k])),
        }
    };
    for (&numero, site) in &sites_des_ordres(&catalogue, id_corps, &liste, &constructions, &depots) {
        let equipe = liste.iter_mut().filter(|x| matches!(*x.3, Ordre::TraiterCorps { site, .. } if site == numero));
        let mut equipe: Vec<&mut Equipier> = equipe.collect();
        let Some(site) = site else {
            for x in equipe {
                info!(numero = x.0.numero, "unité : site {numero} introuvable, elle tient");
                *x.3 = Ordre::Tenir;
            }
            continue;
        };
        let menaces = menaces_du_site(site, &actives, &zombies);
        // Une tile inerte qui compte encore des zombies n'est pas sûre.
        let sure = |t: TileId, c: Pos| {
            if actives.0.contains_key(&t) {
                !menaces.pres(c)
            } else {
                communes.as_ref().and_then(|j| j.rang(t)).is_none_or(|k| stocks.n(k) == 0)
            }
        };
        // Une fosse pleine n'a plus de corps à prendre.
        let cases = if site.places == Some(0) { Vec::new() } else { cases_du_site(&corps, site, commune_de, sure) };
        let mut tournee = Tournee::new(numero, site, tick.0, cases);
        // Les camions d'abord : les personnes y déposent.
        for x in &mut equipe {
            let (Some(f), Some(c)) = (fret(&catalogue, x.0), x.4) else { continue };
            let place = c.place(&catalogue, &f, id_corps).max(0.0);
            if let Some(o) = tournee.un_camion(x, place, c.quantite(id_corps)) {
                x.3.set_if_neq(o);
            }
        }
        for x in &mut equipe {
            if x.5 || x.4.is_some() || fret(&catalogue, x.0).is_some() {
                continue;
            }
            let (ordre, corps) = tournee.une_personne(x.1.pos, *x.3);
            x.3.set_if_neq(ordre);
            apportes.write_batch(corps);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: TileId = TileId { ix: 146, iy: 6837 };

    fn site(commune: Option<u32>) -> Site {
        Site {
            pos: Pos { tile: T, local: [0.0, 0.0] },
            demi: 4.5,
            commune,
            portee: 300.0,
            depot: Some(3),
            places: None,
        }
    }

    #[test]
    fn cases_de_la_commune_a_portee_la_plus_proche_d_abord() {
        let mut corps = Corps::default();
        corps.deposer(Pos { tile: T, local: [100.0, 0.0] }, 2, 1);
        corps.deposer(Pos { tile: T, local: [-30.0, 5.0] }, 1, 1);
        corps.deposer(Pos { tile: T, local: [400.0, 0.0] }, 9, 1);
        corps.deposer(Pos { tile: TileId { ix: 147, iy: 6837 }, local: [-480.0, 0.0] }, 3, 1);
        let v = cases_du_site(&corps, &site(None), |_, _| None, |_, _| true);
        let distances: Vec<f32> = v.iter().map(|c| c.centre.distance(site(None).pos).round()).collect();
        assert_eq!(distances, [25.0, 105.0], "à portée seulement, la plus proche d'abord");
        // Dans une commune : la case à l'est (x > 50) seule en est.
        let est = |_: TileId, c: Pos| Some(if c.local[0] > 50.0 { 29_238 } else { 29_042 });
        let v = cases_du_site(&corps, &site(Some(29_238)), est, |_, _| true);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].nombre, 2);
    }

    #[test]
    fn une_case_pour_autant_de_personnes_que_de_corps() {
        let mut corps = Corps::default();
        corps.deposer(Pos { tile: T, local: [20.0, 0.0] }, 1, 1);
        corps.deposer(Pos { tile: T, local: [60.0, 0.0] }, 2, 1);
        let cases = cases_du_site(&corps, &site(None), |_, _| None, |_, _| true);
        let mut reste: BTreeMap<(TileId, u16), u16> = cases.iter().map(|c| (c.cle, c.nombre)).collect();
        let de = site(None).pos;
        let mut prises = Vec::new();
        while let Some(c) = plus_proche(&cases, &reste, de) {
            *reste.get_mut(&c.cle).unwrap() -= 1;
            prises.push(c.centre.local[0]);
        }
        assert_eq!(prises, [25.0, 65.0, 65.0]);
    }

    #[test]
    fn pas_de_corps_pres_d_un_zombie() {
        let mut m = Menaces::default();
        // Un zombie au bord est de la tile voisine : la menace passe la frontière des tiles.
        m.ajouter(Pos { tile: TileId { ix: 147, iy: 6837 }, local: [-495.0, 0.0] });
        assert!(m.pres(Pos { tile: T, local: [470.0, 10.0] }));
        assert!(!m.pres(Pos { tile: T, local: [440.0, 10.0] }));
        let mut corps = Corps::default();
        corps.deposer(Pos { tile: T, local: [100.0, 0.0] }, 2, 1);
        corps.deposer(Pos { tile: T, local: [200.0, 0.0] }, 1, 1);
        m.ajouter(Pos { tile: T, local: [130.0, 10.0] });
        let v = cases_du_site(&corps, &site(None), |_, _| None, |_, c| !m.pres(c));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].centre.local[0], 205.0);
    }

    #[test]
    fn le_bord_est_hors_de_l_emprise() {
        let s = site(None);
        let b = s.bord(Pos { tile: T, local: [0.0, 50.0] });
        assert!((b.local[1] - (s.demi + ECART_BORD)).abs() < 1e-4 && b.local[0].abs() < 1e-4);
        // Sur le centre même : au sud.
        assert!(s.bord(s.pos).local[1] < 0.0);
    }
}
