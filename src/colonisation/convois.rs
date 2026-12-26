//! Convois de colons (A-14, A-15) : les réfugiés de l'outre-mer qu'un navire va chercher, et le port où il les débarque.
//!
//! `ChercherColons` l'envoie au port d'outre-mer le plus proche du point choisi où il en reste ; il y fait le plein, au
//! débit d'un débarquement, et attend la suite. `Installer`, donné à un navire vide, en fait une **navette** : il commence
//! par là, revient les installer, et recommence jusqu'à un autre ordre ; un aller et retour, c'est plusieurs semaines de
//! mer en temps réel.
//!
//! Les réfugiés ne sont qu'un compte par territoire ([`crate::refugies`]) : chacun a son dossier quand il descend en
//! métropole ([`crate::colons`]).

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::{Pos, TERRITOIRES};
use beta1_common::geodesie;
use beta1_common::protocol::{Consigne, EtapeConvoi};

use super::{ACCROCHE, PERIODE, PERIODE_ECHANGE};
use crate::app::{ScenarioEnCours, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::navigation::escales::Escales;
use crate::navires::{Appareiller, Nage, Navire, OrdreNavire};
use crate::passagers::charges;
use crate::refugies::{Embarquent, Partis};
use crate::routes::Routes;
use crate::unites::{ABord, OrdreJoueur, Unite};
use crate::zombies::presence::Presence;

/// Colons à bord d'un navire qui peut en prendre, et ce qu'il doit faire d'eux.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct ColonsABord {
    /// Combien.
    pub nombre: u32,
    /// Ordre `ChercherColons` ou `Installer` en cours.
    pub convoi: Option<Convoi>,
}

/// Un navire va chercher des colons, en installer, ou l'un puis l'autre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Convoi {
    /// En embarquer d'abord, au port d'outre-mer le plus proche de ce point ; `None` : c'est fait, ou inutile.
    pub chercher: Option<Pos>,
    /// Installer ensuite ceux qu'il a autour de ce point ; `None` : il les garde à bord.
    pub installer: Option<Pos>,
    /// Une fois à terre, il repart en chercher d'autres.
    pub navette: bool,
    /// Port où il les prend ou les débarque (son indice dans les lieux) ; `None` : il en attend un.
    pub port: Option<u32>,
    /// Où il en est.
    pub etape: EtapeConvoi,
    /// Part de colon déjà passée : le débit ne tombe pas juste.
    pub(super) credit: f32,
}

crate::etat::format::sauver_struct!(ColonsABord { nombre, convoi });
crate::etat::format::sauver_struct!(Convoi { chercher, installer, navette, port, etape, credit });

/// Distance de `a` à `b` par la mer du globe, sans les côtes (m) : d'un territoire à l'autre, leurs tiles n'en disent
/// rien.
fn eloignement(a: Pos, b: Pos) -> f64 {
    let points = geodesie::geo_de(a).zip(geodesie::geo_de(b));
    points.map_or(f64::INFINITY, |(a, b)| geodesie::distance(a, b))
}

impl Convoi {
    fn neuf(chercher: Option<Pos>, installer: Option<Pos>) -> Convoi {
        let etape = if chercher.is_some() { EtapeConvoi::VersRefuge } else { EtapeConvoi::VersPort };
        Convoi { chercher, installer, navette: false, port: None, etape, credit: 0.0 }
    }

    /// En chercher au port d'outre-mer le plus proche de `zone`, les y installer, et recommencer.
    fn navette(zone: Pos) -> Convoi {
        Convoi { navette: true, ..Convoi::neuf(Some(zone), Some(zone)) }
    }

    /// L'ordre `Installer` autour de `zone`, pour un navire dont c'est le convoi en cours et qui a `nombre` colons.
    fn vers(en_cours: Option<Convoi>, nombre: u32, zone: Pos) -> Convoi {
        match en_cours {
            // En navette, un autre point : il continue ce qu'il faisait, et les installera là.
            Some(c) if c.navette && c.chercher.is_some() => Convoi { installer: Some(zone), ..c },
            Some(c) if nombre > 0 => Convoi { navette: c.navette, ..Convoi::neuf(None, Some(zone)) },
            None if nombre > 0 => Convoi::neuf(None, Some(zone)),
            _ => Convoi::navette(zone),
        }
    }

    /// Il a ses colons : la suite de l'ordre, s'il en a une.
    fn embarques(&self) -> Option<Convoi> {
        self.installer.map(|zone| Convoi { navette: self.navette, ..Convoi::neuf(None, Some(zone)) })
    }

    /// Ils sont tous à terre : la suite de l'ordre, s'il en a une.
    pub(super) fn debarques(&self) -> Option<Convoi> {
        self.installer.filter(|_| self.navette).map(Convoi::navette)
    }

    /// Où il installe ceux qu'il a à bord, s'il n'a plus personne à aller chercher.
    pub(super) fn installe(&self) -> Option<Pos> {
        self.installer.filter(|_| self.chercher.is_none())
    }

    /// Ce port, en `p`, lui convient-il ? En outre-mer, il y `reste` des réfugiés ; sinon, c'est le territoire où il
    /// installe : d'un autre, il traverse (G-01).
    fn convient(&self, p: Pos, reste: &[u32; TERRITOIRES]) -> bool {
        let zone = usize::from(p.tile.zone());
        match self.chercher {
            Some(_) => reste.get(zone).is_some_and(|n| *n > 0),
            None => self.installer.is_some_and(|i| usize::from(i.tile.zone()) == zone),
        }
    }

    /// Les `ports` qui lui conviennent, le plus proche de son but d'abord.
    fn possibles(&self, ports: &[(u32, Pos)], reste: &[u32; TERRITOIRES]) -> Vec<(u32, Pos)> {
        let loin = |p: Pos| match (self.chercher, self.installer) {
            (Some(de), _) => eloignement(p, de),
            (None, Some(zone)) => f64::from(p.distance(zone)),
            (None, None) => f64::INFINITY,
        };
        let mut v: Vec<(f64, (u32, Pos))> =
            ports.iter().filter(|(_, p)| self.convient(*p, reste)).map(|x| (loin(x.1), *x)).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v.into_iter().map(|x| x.1).collect()
    }

    /// Son étape, `a_quai` dans son port ou non.
    fn etape_a(&self, a_quai: bool) -> EtapeConvoi {
        match (self.port, self.chercher.is_some(), a_quai) {
            (None, ..) => EtapeConvoi::Attend,
            (_, true, false) => EtapeConvoi::VersRefuge,
            (_, true, true) => EtapeConvoi::Embarque,
            (_, false, false) => EtapeConvoi::VersPort,
            // Le débarquement le dit, et le reprend quand un logement se libère.
            (_, false, true) if self.etape == EtapeConvoi::SansLogement => EtapeConvoi::SansLogement,
            (_, false, true) => EtapeConvoi::Debarque,
        }
    }

    /// Colons qui peuvent passer la coupée en [`PERIODE_ECHANGE`], à `par_minute`.
    pub(super) fn passent(&mut self, par_minute: f32) -> u32 {
        let debit = par_minute * PERIODE_ECHANGE as f32 / secondes(60) as f32;
        // Quand personne ne passe, le débit ne s'accumule pas.
        self.credit = (self.credit + debit).min(debit + 1.0);
        self.credit as u32
    }
}

/// Les navires dont les colons attendent (D-04) : pas de port repris, plus un réfugié à prendre, ou aucun logement libre
/// autour du point choisi.
#[derive(SystemParam)]
pub struct EnAttente<'w, 's>(Query<'w, 's, (&'static Navire, &'static Nage, &'static ColonsABord)>);

impl EnAttente<'_, '_> {
    /// Chacun, et où il est.
    pub fn navires(&self) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let attend = |c: &Convoi| matches!(c.etape, EtapeConvoi::Attend | EtapeConvoi::SansLogement);
        let bloques = self.0.iter().filter(move |(.., x)| x.convoi.as_ref().is_some_and(attend));
        bloques.map(|(n, nage, _)| (n.numero, nage.pos))
    }
}

/// Un navire neuf, ou du scénario, qui prend des colons : ceux que le scénario y a mis.
pub(super) fn deployer(
    (catalogue, scenario): (Res<Catalogue>, Res<ScenarioEnCours>),
    nouveaux: Query<(Entity, &Navire, Has<ColonsABord>), Added<Navire>>,
    mut commands: Commands,
) {
    let en_prend = |n: &Navire| catalogue.navire(n.genre).is_some_and(|t| t.colons > 0);
    // Un navire repris d'un instantané a déjà les siens.
    for (e, n, _) in nouveaux.iter().filter(|&(_, n, deja)| !deja && en_prend(n)) {
        let initial = scenario.0.as_ref().and_then(|s| s.navires.get(usize::from(n.rang)));
        let nombre = initial.map_or(0, |x| u32::from(x.colons));
        commands.entity(e).insert(ColonsABord { nombre, convoi: None });
    }
}

/// `ChercherColons` et `Installer` lancent un convoi ; tout autre ordre donné au navire l'arrête.
pub(super) fn ordonner(mut lus: MessageReader<OrdreJoueur>, mut navires: Query<(&Navire, &mut ColonsABord)>) {
    for o in lus.read() {
        for (_, mut x) in navires.iter_mut().filter(|(n, _)| o.unites.contains(&n.numero)) {
            let voulu = match o.consigne {
                Consigne::Installer { zone } => Some(Convoi::vers(x.convoi, x.nombre, zone)),
                Consigne::ChercherColons { zone } => Some(Convoi::neuf(Some(zone), None)),
                _ => None,
            };
            if x.convoi != voulu {
                x.convoi = voulu;
            }
        }
    }
}

/// Un navire en convoi choisit son port, et le garde tant qu'il lui convient ; où il en est.
#[allow(clippy::type_complexity)]
pub(super) fn faire_route(
    (tick, catalogue, scenario, routes): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>, Res<Routes>),
    (escales, presence, partis): (Escales, Presence, Res<Partis>),
    mut navires: Query<(&Navire, &Nage, &OrdreNavire, Option<&mut ColonsABord>)>,
    mut appareiller: MessageWriter<Appareiller>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let Some(s) = catalogue.sante() else { return };
    if !navires.iter().any(|(.., x)| x.is_some_and(|x| x.convoi.is_some())) {
        return;
    }
    let reste = partis.restants(scenario.0.as_ref());
    let ports = escales.ports().filter(|&(k, p)| escales.tenue.tenu(k) && presence.repris(p, s.rayon_tenu));
    let ports: Vec<(u32, Pos)> = ports.collect();
    let flotte: Vec<(u32, Pos)> = navires.iter().map(|(n, nage, ..)| (n.numero, nage.pos)).collect();
    let mut liste: Vec<_> = navires.iter_mut().filter_map(|(n, nage, o, x)| Some((*n, nage, o, x?))).collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let mut choisis: Vec<Pos> = Vec::new();
    for (n, nage, ordre, mut x) in liste {
        let (Some(mut c), Some(genre)) = (x.convoi, catalogue.navire(n.genre)) else { continue };
        let convient = |k: u32| ports.iter().any(|&(port, p)| port == k && c.convient(p, &reste));
        let garde = c.port.filter(|&k| convient(k));
        if garde.is_none() {
            let mut pris: Vec<Pos> = flotte.iter().filter(|(k, _)| *k != n.numero).map(|(_, p)| *p).collect();
            pris.extend(&choisis);
            let relie = |p: Pos| {
                let zone = c.installe();
                zone.is_none_or(|z| routes.0.as_ref().is_none_or(|x| x.relies(p, z, ACCROCHE)))
            };
            let escale = c
                .possibles(&ports, &reste)
                .into_iter()
                .find_map(|(k, p)| relie(p).then(|| escales.mouillage(k, genre, &pris)).flatten().map(|m| (k, m)));
            c.port = escale.map(|(k, _)| k);
            if let Some((_, but)) = escale {
                let quoi = if c.chercher.is_some() { "à compléter" } else { "à installer" };
                info!(numero = n.numero, "navire : {} colons, {quoi} : il rejoint un port", x.nombre);
                choisis.push(but);
                appareiller.write(Appareiller { navire: n.numero, but });
            }
        }
        let arrete = *ordre == OrdreNavire::Tenir && nage.vitesse == 0.0;
        c.etape = c.etape_a(arrete && garde.is_some_and(|k| escales.y_est(k, nage.pos)));
        // Plus un réfugié où que ce soit : il fait avec ceux qu'il a.
        let suite = if c.chercher.is_some() && c.port.is_none() && x.nombre > 0 { c.embarques() } else { Some(c) };
        if x.convoi != suite {
            x.convoi = suite;
        }
    }
}

/// Un navire à quai en outre-mer embarque des réfugiés, au débit d'un débarquement, jusqu'à être plein : les soldats à
/// son bord ont leurs places.
pub(super) fn embarquer(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    (escales, partis): (Escales, Res<Partis>),
    a_bord: Query<(&Unite, &ABord)>,
    mut navires: Query<(&Navire, &mut ColonsABord)>,
    mut embarquent: MessageWriter<Embarquent>,
) {
    if !tick.0.is_multiple_of(PERIODE_ECHANGE) {
        return;
    }
    let Some(r) = catalogue.colons() else { return };
    let embarque = |x: &ColonsABord| x.convoi.is_some_and(|c| c.etape == EtapeConvoi::Embarque);
    let mut liste: Vec<_> = navires.iter_mut().filter(|(_, x)| embarque(x)).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(n, _)| n.numero);
    let charges = charges(&catalogue, a_bord.iter());
    let mut restants = partis.restants(scenario.0.as_ref());
    for (n, mut x) in liste {
        let (Some(mut c), Some(t)) = (x.convoi, catalogue.navire(n.genre)) else { continue };
        let Some((k, (ou, _))) = c.port.and_then(|k| Some((k, escales.escale(k)?))) else { continue };
        let territoire = usize::from(ou.tile.zone());
        let Some(reste) = restants.get_mut(territoire) else { continue };
        let soldats = charges.get(&n.numero).map_or(0, |c| c.0) as u32;
        let places = u32::from(t.colons).min(u32::from(t.passagers).saturating_sub(soldats)).saturating_sub(x.nombre);
        let montent = c.passent(r.debit * escales.part(k, t)).min(places).min(*reste);
        c.credit -= montent as f32;
        if montent > 0 {
            embarquent.write(Embarquent { territoire, nombre: montent });
            *reste -= montent;
            x.nombre += montent;
        }
        let complet = montent == places || *reste == 0 && x.nombre > 0;
        // Sans une place pour eux, il n'y a pas de suite.
        x.convoi = if complet { c.embarques().filter(|_| x.nombre > 0) } else { Some(c) };
        if complet {
            info!(numero = n.numero, "navire : {} colons à bord, il a fait le plein", x.nombre);
        }
    }
}
