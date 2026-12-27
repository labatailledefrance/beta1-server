//! Traversées (G-01) : un navire envoyé sur un autre territoire, ou dans un autre bassin du sien, passe par la
//! haute mer.
//!
//! Hors des tiles, il n'y a rien à simuler : ni fond, ni zombie, ni personne pour le voir. Le navire va par les
//! tiles jusqu'à une **porte**, au large de son territoire, y perd sa [`Nage`], puis suit les passages du
//! catalogue ([`Oceans`]) à sa vitesse, comme un paquet entre deux réseaux locaux. Rien ne change à chaque tick :
//! où il en est se déduit de sa route, de sa vitesse et du tick où il l'a prise, au serveur comme au client. À
//! l'heure dite, il retrouve une [`Nage`] à la porte d'entrée, et finit par les tiles.
//!
//! En haute mer, un autre ordre le déroute d'où il est, en avant ou en arrière ; `Tenir` l'y arrête. Un engin de
//! débarquement ne traverse pas : il voyage à bord d'un navire.
//!
//! Le carburant de la traversée se compte d'un coup, en prenant le large ([`Soutes`]). Un navire qui n'en a pas assez
//! ne part pas ; dérouté sans en avoir assez, il garde son cap. Un plein, au port ou à la mer, le fait partir.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::Oceans;
use beta1_common::geo::Pos;
use beta1_common::protocol::{TICKS_PER_SECOND, TraverseeVue};

use super::avaries::Coque;
use super::soutes::Soutes;
use super::{Cale, ECART_MOUILLAGE, Embarquee, Embarques, Nage, Navigation, Navire, OrdreNavire};
use crate::app::{Phase, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::navigation::{Carte, Gabarit, route::mouillage};

/// À moins de cela de sa porte (m), un navire prend le large.
const PRISE_DU_LARGE: f32 = 1_000.0;
/// Un navire sans de quoi traverser refait son compte à cette période (ticks) : 10 s.
const COMPTE: u64 = secondes(10);

/// La traversée d'un navire. Elle ne change que quand il reçoit un ordre, prend le large ou en revient.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Traversee {
    /// But pour lequel elle est décidée ; `None` : il ne va nulle part, ou s'est arrêté en haute mer.
    pub but: Option<Pos>,
    /// Porte où il va prendre le large ; `None` : il n'a pas à le prendre, ou l'a pris.
    pub porte: Option<Pos>,
    /// Passages, du dernier franchi à la porte où il entrera ; vide : pas de traversée.
    pub route: Vec<u16>,
    /// Mètres faits depuis le premier au tick `depuis`.
    pub fait: f64,
    /// Tick où il a pris cette route.
    pub depuis: u64,
    /// Tick où il entre par la dernière porte ; la traversée finie, celui où il y est entré.
    pub arrivee: u64,
}

crate::etat::format::sauver_struct!(Traversee { but, porte, route, fait, depuis, arrivee });

/// Choix des traversées (phase Decision), avant celui des routes par les tiles.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Traversees;

/// Un navire dont on décide de la traversée.
type Traversant = (
    &'static Navire,
    Option<&'static Nage>,
    &'static OrdreNavire,
    &'static mut Traversee,
    &'static mut Soutes,
    &'static Coque,
);

/// Un navire qui prend le large ou en revient.
type Franchissant = (Entity, &'static Navire, Option<&'static Nage>, &'static mut Traversee, &'static mut Soutes);

/// Les navires revenus de haute mer.
#[derive(SystemParam)]
pub struct Arrives<'w, 's> {
    navires: Query<'w, 's, (&'static Navire, &'static Nage, &'static Traversee)>,
}

impl Arrives<'_, '_> {
    /// Ceux qui le sont depuis moins de `duree` ticks : leur numéro, où ils sont.
    pub fn recents(&self, tick: u64, duree: u64) -> impl Iterator<Item = (u32, Pos)> + '_ {
        let finie = move |x: &Traversee| x.route.is_empty() && x.arrivee > 0 && tick < x.arrivee + duree;
        self.navires.iter().filter(move |(.., x)| finie(x)).map(|(n, x, _)| (n.numero, x.pos))
    }
}

/// Ajoute les traversées au plugin des navires.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_composant::<Navire, Traversee>("navires.traversee");
    app.add_systems(FixedUpdate, choisir.in_set(Phase::Decision).in_set(Traversees)).add_systems(
        FixedUpdate,
        franchir_les_portes.in_set(Phase::Mouvement).in_set(Navigation).after(super::marche::naviguer),
    );
}

impl Traversee {
    /// Le navire est en haute mer : il n'a pas de [`Nage`].
    pub fn au_large(&self) -> bool {
        self.porte.is_none() && !self.route.is_empty()
    }

    /// Où il en est : les passages qui lui restent, du dernier franchi à la porte d'entrée, et les mètres faits
    /// depuis le premier.
    fn avancee(&self, oceans: &Oceans, vitesse: f32, tick: u64) -> (&[u16], f64) {
        if !self.au_large() || self.but.is_none() {
            return (&self.route, self.fait);
        }
        let secondes = tick.saturating_sub(self.depuis) as f64 / f64::from(TICKS_PER_SECOND);
        let (k, fait) = oceans.apres(&self.route, self.fait, vitesse, secondes);
        let derniere = self.route.len().saturating_sub(2);
        if k <= derniere {
            return (&self.route[k..], fait);
        }
        // Au bout, à l'heure près : encore dans la dernière jambe, à sa fin.
        let jambe = self.route.last().and_then(|&fin| oceans.jambe(self.route[derniere], fin));
        (&self.route[derniere..], jambe.map_or(0.0, |j| j.longueur))
    }

    /// Mètres de haute mer qu'il lui reste à faire, dont le carburant est déjà brûlé.
    fn payes(&self, oceans: &Oceans, vitesse: f32, tick: u64) -> f64 {
        if !self.au_large() || self.but.is_none() {
            return 0.0;
        }
        let (reste, fait) = self.avancee(oceans, vitesse, tick);
        oceans.longueur(reste, fait)
    }

    /// Mètres à faire de `de` jusqu'au bout, sa route par la haute mer comprise ; 0 : il n'y passe pas.
    fn metres(&self, oceans: &Oceans, de: Pos) -> f64 {
        let entree = self.route.last().and_then(|&k| oceans.position(k));
        let (Some(porte), Some(entree), Some(but)) = (self.porte, entree, self.but) else { return 0.0 };
        f64::from(de.distance(porte)) + oceans.longueur(&self.route, 0.0) + f64::from(entree.distance(but))
    }

    /// Sur cette route, `fait` mètres après son premier passage, à partir du tick `tick`.
    fn en_route(self, oceans: &Oceans, vitesse: f32, tick: u64) -> Traversee {
        let duree = oceans.duree(&self.route, self.fait, vitesse) * f64::from(TICKS_PER_SECOND);
        Traversee { depuis: tick, arrivee: tick + duree.ceil() as u64, ..self }
    }

    /// Décide de la traversée d'un navire à flot en `de`, qui va à `but` : par la porte de son bassin d'où la
    /// route est la plus courte.
    fn partir(oceans: &Oceans, vitesse: f32, de: Pos, but: Option<Pos>, arrivee: u64) -> Traversee {
        let route = but.filter(|&b| oceans.separes(de, b)).and_then(|b| {
            let sorties: Vec<(u16, f64)> =
                oceans.sorties(de).into_iter().map(|(k, d)| (k, f64::from(d / vitesse))).collect();
            let route = oceans.route(&sorties, oceans.entree(b)?, vitesse)?;
            Some((oceans.position(*route.first()?)?, route))
        });
        let (porte, route) = route.map_or((None, Vec::new()), |(p, r)| (Some(p), r));
        Traversee { but, porte, route, arrivee, ..Traversee::default() }
    }

    /// Un autre ordre en haute mer : il repart d'où il est, vers le passage devant lui ou celui d'où il vient ;
    /// sans but, il s'arrête sur place.
    fn derouter(&self, oceans: &Oceans, vitesse: f32, but: Option<Pos>, tick: u64) -> Traversee {
        let (reste, fait) = self.avancee(oceans, vitesse, tick);
        let &[derriere, devant, ..] = reste else { return self.clone() };
        let ici = Traversee { but, porte: None, route: vec![derriere, devant], fait, depuis: tick, arrivee: 0 };
        let Some(jambe) = oceans.jambe(derriere, devant) else { return self.clone() };
        let Some(entree) = but.and_then(|b| oceans.entree(b)) else { return Traversee { but: None, ..ici } };
        let allure = f64::from(jambe.allure(vitesse));
        let a_faire = (jambe.longueur - fait).max(0.0);
        let departs = [(derriere, fait / allure), (devant, a_faire / allure)];
        let Some(suite) = oceans.route(&departs, entree, vitesse) else { return Traversee { but: None, ..ici } };
        // Il tourne le dos au passage dont il s'éloigne.
        let (dos, fait) = if suite.first() == Some(&devant) { (derriere, fait) } else { (devant, a_faire) };
        let route = std::iter::once(dos).chain(suite).collect();
        Traversee { route, fait, ..ici }.en_route(oceans, vitesse, tick)
    }
}

/// Où l'ordre d'un navire l'envoie, loin peut-être.
fn but_lointain(o: &OrdreNavire) -> Option<Pos> {
    match *o {
        OrdreNavire::Rejoindre { but } => Some(but),
        OrdreNavire::Patrouiller { circuit, depart } => Some(circuit.point(depart)),
        OrdreNavire::Tenir
        | OrdreNavire::Debarquer
        | OrdreNavire::MettreATerre { .. }
        | OrdreNavire::Navette(_)
        | OrdreNavire::Feu(_) => None,
    }
}

/// Décide de la traversée d'un navire dont le but a changé, ou qui attend de quoi la faire.
fn choisir((tick, catalogue): (Res<Tick>, Res<Catalogue>), mut navires: Query<Traversant, Without<Embarquee>>) {
    let Some(oceans) = catalogue.oceans() else { return };
    for (n, nage, ordre, mut traversee, mut soutes, coque) in &mut navires {
        let but = but_lointain(ordre);
        // Avarié, il ne prend pas le large, même en route vers sa porte.
        let retenu = coque.avariee() && nage.is_some();
        // En haute mer, il a gardé son ancien but : seul le compte dit quand le refaire.
        let change =
            (traversee.but != but || retenu && traversee.porte.is_some()) && !(soutes.attend && nage.is_none());
        if !change && !(soutes.attend && tick.0.is_multiple_of(COMPTE)) {
            continue;
        }
        let Some(t) = catalogue.navire(n.genre).filter(|t| !t.embarcation) else { continue };
        let moteurs = t.propulsion.as_ref();
        let (neuve, a_bruler, de_plus) = match nage {
            Some(x) => {
                let neuve = Traversee::partir(oceans, t.vitesse, x.pos, but, traversee.arrivee);
                let metres = neuve.metres(oceans, x.pos);
                (neuve, 0.0, metres)
            }
            None if traversee.au_large() => {
                let neuve = traversee.derouter(oceans, t.vitesse, but, tick.0);
                let de_plus = neuve.payes(oceans, t.vitesse, tick.0) - traversee.payes(oceans, t.vitesse, tick.0);
                (neuve, de_plus, de_plus)
            }
            None => continue,
        };
        let attend = !soutes.suffisent(moteurs, de_plus) || retenu && !neuve.route.is_empty();
        if attend && !soutes.attend {
            let manque = if retenu { "avarié, il ne traverse pas" } else { "pas assez de carburant pour traverser" };
            info!(numero = n.numero, "navire : {manque} ({:.0} km)", de_plus / 1000.0);
        }
        if soutes.attend != attend {
            soutes.attend = attend;
        }
        if attend {
            // À flot, il attend où il est ; en haute mer, il garde son cap.
            if nage.is_some() {
                traversee.set_if_neq(Traversee { but, arrivee: neuve.arrivee, ..Traversee::default() });
            }
            continue;
        }
        if a_bruler != 0.0 {
            soutes.bruler(moteurs, a_bruler);
        }
        if !neuve.route.is_empty() {
            info!(numero = n.numero, "navire : par la haute mer, {} passages", neuve.route.len());
        }
        *traversee = neuve;
    }
}

/// Un navire à sa porte prend le large ; un navire au bout de sa route entre dans les tiles, au mouillage libre le
/// plus proche de sa porte : ceux qui arrivent ensemble ne se superposent pas.
fn franchir_les_portes(
    (tick, catalogue, carte): (Res<Tick>, Res<Catalogue>, Res<Carte>),
    mut navires: Query<Franchissant, Without<Embarquee>>,
    mut commands: Commands,
) {
    let Some(oceans) = catalogue.oceans() else { return };
    if navires.iter().all(|(_, _, _, x, _)| x.route.is_empty()) {
        return;
    }
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(_, n, ..)| n.numero);
    let mut pris: Vec<Pos> = liste.iter().filter_map(|(_, _, nage, ..)| nage.map(|x| x.pos)).collect();
    for (entite, n, nage, traversee, soutes) in &mut liste {
        let Some(t) = catalogue.navire(n.genre) else { continue };
        if let Some(x) = nage {
            if traversee.porte.is_some_and(|p| x.pos.distance(p) <= PRISE_DU_LARGE) {
                let route = Traversee { porte: None, fait: 0.0, ..Traversee::clone(traversee) };
                soutes.bruler(t.propulsion.as_ref(), oceans.longueur(&route.route, 0.0));
                **traversee = route.en_route(oceans, t.vitesse, tick.0);
                commands.entity(*entite).remove::<Nage>();
                info!(numero = n.numero, "navire : il prend le large jusqu'au tick {}", traversee.arrivee);
            }
            continue;
        }
        let (Some(but), Some(&derniere)) = (traversee.but, traversee.route.last()) else { continue };
        let Some(porte) = oceans.position(derniere).filter(|_| tick.0 >= traversee.arrivee) else { continue };
        let ecart = f64::from(t.longueur * ECART_MOUILLAGE);
        let pos = mouillage(&carte.0, Gabarit::de(t), porte, &pris, ecart).unwrap_or(porte);
        pris.push(pos);
        let v = pos.vector_to(but);
        commands.entity(*entite).insert(Nage::a_l_arret(pos, v[1].atan2(v[0])));
        **traversee = Traversee { but: Some(but), arrivee: tick.0, ..Traversee::default() };
        info!(numero = n.numero, "navire : au large de ({}, {}), traversée finie", pos.tile.ix, pos.tile.iy);
    }
}

/// Une traversée telle que le client la voit au tick `tick` ; `a_bord` : (unités, embarcations, colons) à son
/// bord. `None` : ce navire ne traverse pas.
pub fn traversee_vue(
    catalogue: &Catalogue,
    (n, traversee, cale): (&Navire, &Traversee, &Cale),
    a_bord: Embarques,
    tick: u64,
) -> Option<TraverseeVue> {
    let (oceans, t) = (catalogue.oceans()?, catalogue.navire(n.genre)?);
    let (reste, fait) = traversee.avancee(oceans, t.vitesse, tick);
    let etapes = oceans.etapes(reste, fait, t.vitesse);
    (!etapes.is_empty()).then(|| TraverseeVue {
        numero: n.numero,
        genre: n.genre.0,
        rang: n.rang,
        au_large: traversee.au_large(),
        but: traversee.but,
        unites: a_bord.unites.min(usize::from(u16::MAX)) as u16,
        embarcations: a_bord.embarcations.min(255) as u8,
        tonnes: cale.tonnes(catalogue),
        colons: a_bord.colons,
        convoi: a_bord.convoi,
        etapes,
    })
}
