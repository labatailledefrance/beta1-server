//! Dépannage (SYSTEMES, véhicules) : un dépanneur ramène un véhicule immobilisé à l'atelier de
//! maintenance, ou à la base militaire tenue, les seuls endroits où l'on répare ([`crate::vehicules::atelier`]).
//!
//! - L'ordre [`Ordre::Depanner`] ([`suivre`]) : rejoindre le véhicule, l'atteler, rouler jusqu'à
//!   l'atelier le plus proche, l'y dételer, puis tenir. Une épave ne se répare pas : attelée,
//!   le dépanneur tient, et un `Rejoindre` l'emmène où l'on veut (une route à dégager). De même
//!   quand il n'y a aucun atelier.
//! - [`Attelages`] : qui remorque qui. Le véhicule remorqué suit au bout de sa barre ([`tirer`]),
//!   sans rouler de lui-même : son ordre reste, il le reprendra dételé. Le dépanneur roule moins
//!   vite, par les seules routes et les seuls ponts qui portent le plus lourd des deux.
//! - Un **porte-char** prend le véhicule sur son plateau ([`super::plateau`]), en état de rouler ou non : il le porte
//!   où l'on veut, ou à l'atelier s'il est à réparer, par les routes de sa classe en charge. Porté, un véhicule en
//!   état tient là où on le pose, sauf ordre reçu entre-temps.
//!
//! Encore simplifié : les masses des deux véhicules ne s'ajoutent pas sur un pont, et l'attelage ne
//! se rompt pas.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{Depannage, IdItineraire, Plateau};
use beta1_common::geo::Pos;
use beta1_common::protocol::{Attelage, Consigne};

use super::plateau::{Convoi, Place};
use super::{Gabarit, Mobile, Ordre, OrdreJoueur, Trajet, Unite, praticable, trajet_fini};
use crate::app::{DT, Tick, ticks_de};
use crate::catalogue::{Catalogue, IdUnite};
use crate::constructions::{Construction, Emprise};
use crate::lieux::Tenue;
use crate::tiles::{TileActive, TilesActives};
use crate::vehicules::{Avaries, Carburant, a_l_arret, atelier};

/// Longueur de la barre de remorquage, d'un pare-chocs à l'autre (m).
const BARRE: f32 = 1.0;
/// Un dépanneur arrêté à moins de cela d'un véhicule, d'un pare-chocs à l'autre, peut l'atteler (m).
const PORTEE_ATTELAGE: f32 = 6.0;
/// Vitesse où la barre se tend quand le dépanneur roule, en plus de la sienne (m/s) : l'attelage ne
/// fait pas sauter le véhicule d'un coup jusqu'à lui.
const TENSION: f32 = 1.0;
/// Écart entre l'atelier et un dépanneur qui y arrive, en plus de sa demi-longueur (m).
const ECART_ATELIER: f32 = 2.0;
/// Écart entre la place d'arrivée à l'atelier et les véhicules déjà là, en plus des
/// demi-longueurs (m).
const ECART_VOISINS: f32 = 3.0;
/// Places autour du centre d'une base, à mi-rayon de son atelier.
const PLACES_BASE: u16 = 16;

/// Étapes d'un ordre [`Ordre::Depanner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EtapeDepannage {
    /// Il rejoint le véhicule.
    VersVehicule = 0,
    /// Il l'attelle, à l'arrêt.
    Attelage = 1,
    /// Il le remorque jusqu'à l'atelier.
    VersAtelier = 2,
}

/// Véhicule remorqué.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Remorque {
    /// Son numéro.
    pub numero: u32,
    /// Son type.
    pub genre: IdUnite,
    /// Au bout de la barre, ou sur le plateau d'un porte-char.
    pub place: Place,
}

/// Véhicules remorqués, par numéro du dépanneur : quelques-uns au plus à la fois.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct Attelages(pub BTreeMap<u32, Remorque>);

impl Attelages {
    /// Véhicule que remorque l'unité `numero`.
    pub fn remorque(&self, numero: u32) -> Option<u32> {
        self.0.get(&numero).map(|r| r.numero)
    }

    /// L'unité `numero` est remorquée.
    pub fn est_remorquee(&self, numero: u32) -> bool {
        self.0.values().any(|r| r.numero == numero)
    }

    /// Remorquage de l'unité `numero`, pour la vue.
    pub fn etat(&self, numero: u32) -> Attelage {
        if self.0.contains_key(&numero) {
            Attelage::Tracteur
        } else if self.est_remorquee(numero) {
            Attelage::Remorque
        } else {
            Attelage::Libre
        }
    }

    /// Le dépanneur `numero` lâche son véhicule : sur place, ou au bas de ses rampes, où il met un moment à descendre.
    fn lacher(&mut self, numero: u32) {
        match self.0.get_mut(&numero) {
            Some(r) if r.place != Place::Barre => r.place = Place::Descend,
            _ => {
                self.0.remove(&numero);
            }
        }
    }

    /// Classe d'itinéraire de l'unité `u` : la sienne, ou celle du véhicule qu'elle remorque s'il est
    /// plus lourd ; celle d'un porte-char en charge.
    pub fn itineraire(&self, catalogue: &Catalogue, u: &Unite) -> Option<IdItineraire> {
        if let Some(p) = plateau(catalogue, u.genre).filter(|_| self.0.contains_key(&u.numero)) {
            return Some(p.charge);
        }
        let classe = |genre| catalogue.unite(genre).map(|t| t.itineraire);
        let masse = |i| catalogue.itineraire(i).map_or(0, |c| c.masse_t);
        let sienne = classe(u.genre)?;
        let autre = self.0.get(&u.numero).and_then(|r| classe(r.genre));
        Some(autre.filter(|&a| masse(a) > masse(sienne)).unwrap_or(sienne))
    }

    /// Gabarit de l'unité `u` dans une colonne : celui qui suit un attelage compte aussi le véhicule
    /// remorqué, sauf s'il est porté. La longueur est prise de part et d'autre de son centre.
    pub fn gabarit(&self, catalogue: &Catalogue, u: &Unite) -> Option<Gabarit> {
        let sien = Gabarit::de(catalogue, u.genre)?;
        let tire = self.0.get(&u.numero).filter(|r| r.place == Place::Barre);
        let derriere = tire.and_then(|r| Gabarit::de(catalogue, r.genre));
        let longueur = derriere.map_or(sien.longueur, |g| sien.longueur + 2.0 * (BARRE + g.longueur));
        Some(Gabarit { longueur, ..sien })
    }

    /// Vitesse voulue `v` de l'unité `u`, attelage compris : nulle si on la remorque, ou si un véhicule monte sur son
    /// plateau ou en descend ; bornée si elle remorque.
    pub fn brider(&self, catalogue: &Catalogue, u: &Unite, v: [f32; 2]) -> [f32; 2] {
        if self.0.is_empty() || v == [0.0; 2] {
            return v;
        }
        let rampes = self.0.get(&u.numero).is_some_and(|r| matches!(r.place, Place::Monte | Place::Descend));
        if rampes || self.est_remorquee(u.numero) {
            return [0.0; 2];
        }
        let Some(d) = depannage(catalogue, u.genre).filter(|_| self.0.contains_key(&u.numero)) else { return v };
        let part = d.vitesse / v[0].hypot(v[1]);
        if part < 1.0 { [v[0] * part, v[1] * part] } else { v }
    }
}

/// Ce que remorque le type d'unité `genre` ; `None` : ce n'est pas un dépanneur.
pub fn depannage(catalogue: &Catalogue, genre: IdUnite) -> Option<&Depannage> {
    catalogue.unite(genre)?.vehicule.as_ref()?.depannage.as_ref()
}

/// Le plateau du type d'unité `genre` ; `None` : ce n'est pas un porte-char.
fn plateau(catalogue: &Catalogue, genre: IdUnite) -> Option<Plateau> {
    depannage(catalogue, genre)?.plateau
}

/// Ordre de l'unité `u` qui reçoit `Depanner` ou `Deteler` au tick `depuis` ; `None` : ce n'est pas un
/// dépanneur.
pub(super) fn ordre(consigne: &Consigne, catalogue: &Catalogue, u: &Unite, depuis: u64) -> Option<Ordre> {
    depannage(catalogue, u.genre)?;
    Some(match *consigne {
        Consigne::Depanner { vehicule } => {
            Ordre::Depanner { vehicule, etape: EtapeDepannage::VersVehicule, but: None, depuis }
        }
        _ => Ordre::Tenir,
    })
}

/// `Deteler` : le véhicule remorqué reste où il est ; porté, il descend du plateau.
pub(super) fn deteler(mut lus: MessageReader<OrdreJoueur>, mut attelages: ResMut<Attelages>) {
    for o in lus.read().filter(|o| o.consigne == Consigne::Deteler) {
        for n in &o.unites {
            if attelages.0.contains_key(n) {
                attelages.lacher(*n);
                info!(numero = n, "dépanneur : véhicule dételé");
            }
        }
    }
}

/// Un véhicule au sol, tel que les dépanneurs le voient.
type Vehicule = (&'static Unite, &'static Mobile, &'static Carburant);

/// Ce que les dépanneurs lisent du monde.
struct Scene<'a, 'w, 's> {
    tick: u64,
    catalogue: &'a Catalogue,
    avaries: &'a Avaries,
    constructions: &'a Query<'w, 's, &'static Construction>,
    tenue: &'a Tenue<'w>,
    vehicules: &'a Query<'w, 's, Vehicule>,
    actives: &'a TilesActives,
    terrains: &'a Query<'w, 's, &'static TileActive>,
}

impl Scene<'_, '_, '_> {
    /// Le véhicule `numero`, si le dépanneur `u` peut l'atteler : arrêté, endommagé ou à sec (un porte-char en prend
    /// aussi un en état), d'une classe qu'il remorque, et qui n'est pas déjà d'un attelage.
    fn cible(&self, u: &Unite, numero: u32, attelages: &Attelages) -> Option<(&Unite, &Mobile, Gabarit)> {
        let (v, m, carburant) = self.vehicules.iter().find(|(v, ..)| v.numero == numero)?;
        let classe = self.catalogue.unite(v.genre)?.itineraire;
        let d = depannage(self.catalogue, u.genre)?;
        let prenable = numero != u.numero
            && d.classes.binary_search(&classe).is_ok()
            && (d.plateau.is_some() || self.avaries.perte(numero) > 0 || carburant.immobile())
            && a_l_arret(m)
            && attelages.etat(numero) == Attelage::Libre;
        prenable.then_some((v, m, Gabarit::de(self.catalogue, v.genre)?))
    }

    /// Où se mettre pour atteler ce véhicule : devant lui, sinon derrière, sinon sur un flanc.
    fn abord(&self, m: &Mobile, g: Gabarit, moi: Gabarit) -> Pos {
        let (s, c) = m.cap.sin_cos();
        let long = (g.longueur + moi.longueur) / 2.0 + BARRE;
        let flanc = (g.largeur + moi.longueur) / 2.0 + BARRE;
        let places = [[long, 0.0], [-long, 0.0], [0.0, flanc], [0.0, -flanc]]
            .map(|[x, y]| m.pos.offset([x * c - y * s, x * s + y * c]));
        places.into_iter().find(|p| praticable(self.actives, self.terrains, *p)).unwrap_or(places[0])
    }

    /// Ateliers bâtis : construction, rayon où ils prennent les véhicules.
    fn ateliers(&self) -> impl Iterator<Item = (&Construction, f32)> {
        self.constructions.iter().filter(|c| c.batie()).filter_map(|c| {
            let a = self.catalogue.construction(c.genre)?.atelier?;
            Some((c, a.rayon))
        })
    }

    /// On répare en `p` : dans le rayon d'un atelier bâti, ou d'une base tenue.
    fn a_l_atelier(&self, p: Pos) -> bool {
        self.ateliers().any(|(c, rayon)| c.pos.distance(p) <= rayon)
            || atelier::dans_une_base(self.catalogue, self.tenue, p)
    }

    /// Emprise au sol d'une construction.
    fn emprise(&self, c: &Construction) -> Option<Emprise> {
        self.catalogue.construction(c.genre).map(|t| Emprise::de(t, c.pos, c.cap))
    }

    /// L'atelier le plus proche de `de`, bâti ou dans une base tenue : les places où un véhicule de demi-longueur `demi`
    /// peut s'y mettre, et celle où il va à défaut.
    fn abords(&self, de: Pos, demi: f32) -> Option<(Vec<Pos>, Pos)> {
        let distance = |p: Pos| de.distance(p);
        let bati = self
            .ateliers()
            .min_by(|(a, _), (b, _)| distance(a.pos).total_cmp(&distance(b.pos)).then(a.numero.cmp(&b.numero)));
        let base = atelier::bases(self.catalogue, self.tenue)
            .min_by(|(a, _), (b, _)| distance(*a).total_cmp(&distance(*b)))
            .filter(|(p, _)| bati.is_none_or(|(c, _)| distance(*p) < distance(c.pos)));
        if let Some((centre, rayon)) = base {
            let place = |k: u16| {
                let (s, c) = (f32::from(k) * std::f32::consts::TAU / f32::from(PLACES_BASE)).sin_cos();
                centre.offset([c * rayon / 2.0, s * rayon / 2.0])
            };
            return Some(((0..PLACES_BASE).map(place).collect(), centre));
        }
        let siege = self.emprise(bati?.0)?;
        let ecart = ECART_ATELIER + demi;
        Some((siege.places(ecart), siege.place(de, ecart)))
    }

    /// Place d'arrivée du dépanneur `u`, en `de`, à l'atelier le plus proche : sur une case praticable, à l'écart des
    /// constructions et des véhicules déjà là ; `None` : aucun atelier.
    fn place(&self, u: &Unite, de: Pos, g: Gabarit) -> Option<Pos> {
        let demi = g.longueur / 2.0;
        let (mut places, defaut) = self.abords(de, demi)?;
        let pres = |p: Pos| places.iter().any(|x| x.distance(p) < 100.0);
        let voisines: Vec<Emprise> =
            self.constructions.iter().filter(|c| pres(c.pos)).filter_map(|c| self.emprise(c)).collect();
        let voisins: Vec<(Pos, f32)> = self
            .vehicules
            .iter()
            .filter(|(v, m, _)| v.numero != u.numero && pres(m.pos))
            .filter_map(|(v, m, _)| Some((m.pos, Gabarit::de(self.catalogue, v.genre)?.longueur / 2.0)))
            .collect();
        places.retain(|&p| {
            !voisines.iter().any(|e| e.contient(p, demi))
                && !voisins.iter().any(|(v, d)| v.distance(p) < d + demi + ECART_VOISINS)
                && praticable(self.actives, self.terrains, p)
        });
        let proche = places.into_iter().min_by(|a, b| de.distance(*a).total_cmp(&de.distance(*b)));
        Some(proche.unwrap_or(defaut))
    }

    /// Ce que fait le dépanneur qui vient d'atteler le véhicule `numero` : l'emmener à l'atelier ; une épave, ou un
    /// véhicule en état de rouler sur un porte-char, il attend de savoir où.
    fn une_fois_attele(&self, numero: u32) -> Ordre {
        let a_sec = || self.vehicules.iter().any(|(v, _, c)| v.numero == numero && c.immobile());
        if self.avaries.detruit(numero) || (self.avaries.perte(numero) == 0 && !a_sec()) {
            return Ordre::Tenir;
        }
        Ordre::Depanner { vehicule: numero, etape: EtapeDepannage::VersAtelier, but: None, depuis: self.tick }
    }

    /// Suite de l'ordre `o` du dépanneur `u` ; `None` : il continue ce qu'il fait.
    fn suite(&self, o: Ordre, (u, m, trajet): (&Unite, &Mobile, &Trajet), attelages: &mut Attelages) -> Option<Ordre> {
        let Ordre::Depanner { vehicule, etape, but, depuis } = o else { return None };
        let avec = |etape, but, depuis| Some(Ordre::Depanner { vehicule, etape, but, depuis });
        let moi = Gabarit::de(self.catalogue, u.genre)?;
        if attelages.est_remorquee(u.numero) || but.is_some_and(|b| trajet.pour == Some(b) && trajet.echec) {
            return Some(Ordre::Tenir);
        }
        match (etape, but) {
            // Déjà attelé : la suite.
            (EtapeDepannage::VersVehicule, _) if attelages.remorque(u.numero) == Some(vehicule) => {
                Some(self.une_fois_attele(vehicule))
            }
            (EtapeDepannage::VersVehicule, _) => {
                let Some((_, cible, g)) = self.cible(u, vehicule, attelages) else { return Some(Ordre::Tenir) };
                // Il laisse sur place ce qu'il remorquait ; un porte-char le pose d'abord.
                attelages.lacher(u.numero);
                if attelages.0.contains_key(&u.numero) {
                    return None;
                }
                let Some(b) = but else {
                    return avec(EtapeDepannage::VersVehicule, Some(self.abord(cible, g, moi)), depuis);
                };
                let portee = (g.longueur + moi.longueur) / 2.0 + PORTEE_ATTELAGE;
                if !a_l_arret(m) {
                    None
                } else if m.pos.distance(cible.pos) <= portee {
                    avec(EtapeDepannage::Attelage, None, self.tick)
                } else {
                    trajet_fini(trajet, b).then_some(Ordre::Tenir)
                }
            }
            (EtapeDepannage::Attelage, _) => {
                let Some((v, ..)) = self.cible(u, vehicule, attelages) else { return Some(Ordre::Tenir) };
                let d = depannage(self.catalogue, u.genre)?;
                if self.tick < depuis + ticks_de(d.attelage) {
                    return None;
                }
                let place = if d.plateau.is_some() { Place::Monte } else { Place::Barre };
                attelages.0.insert(u.numero, Remorque { numero: vehicule, genre: v.genre, place });
                info!(numero = u.numero, "dépanneur : véhicule {vehicule} attelé");
                Some(self.une_fois_attele(vehicule))
            }
            // Dételé entre-temps.
            (EtapeDepannage::VersAtelier, _) if attelages.remorque(u.numero) != Some(vehicule) => Some(Ordre::Tenir),
            (EtapeDepannage::VersAtelier, None) => match self.place(u, m.pos, moi) {
                Some(p) => avec(EtapeDepannage::VersAtelier, Some(p), depuis),
                None => Some(Ordre::Tenir),
            },
            (EtapeDepannage::VersAtelier, Some(_)) if !a_l_arret(m) => None,
            (EtapeDepannage::VersAtelier, Some(b)) => {
                let remorque = self.vehicules.iter().find(|(v, ..)| v.numero == vehicule).map(|(_, m, _)| m.pos);
                if remorque.is_some_and(|p| self.a_l_atelier(p)) {
                    attelages.lacher(u.numero);
                    info!(numero = u.numero, "dépanneur : véhicule {vehicule} à l'atelier");
                    return Some(Ordre::Tenir);
                }
                trajet_fini(trajet, b).then_some(Ordre::Tenir)
            }
        }
    }
}

/// Fait avancer les ordres `Depanner`, par numéro croissant (phase Decision).
pub(super) fn suivre(
    (tick, catalogue, avaries): (Res<Tick>, Res<Catalogue>, Res<Avaries>),
    (constructions, tenue): (Query<&'static Construction>, Tenue),
    (actives, terrains): (Res<TilesActives>, Query<&'static TileActive>),
    vehicules: Query<Vehicule>,
    mut attelages: ResMut<Attelages>,
    mut unites: Query<(&Unite, &Mobile, &Trajet, &mut Ordre)>,
) {
    let mut liste: Vec<_> = unites.iter_mut().filter(|(.., o)| matches!(**o, Ordre::Depanner { .. })).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    let scene = Scene {
        tick: tick.0,
        catalogue: &catalogue,
        avaries: &avaries,
        constructions: &constructions,
        tenue: &tenue,
        vehicules: &vehicules,
        actives: &actives,
        terrains: &terrains,
    };
    // Copie, écrite si elle change : la vue ne revoit les véhicules qu'à ce moment.
    let mut nouveaux = attelages.clone();
    let mut portes = Vec::new();
    for (u, m, trajet, mut ordre) in liste {
        if let Some(suite) = scene.suite(*ordre, (u, m, trajet), &mut nouveaux)
            && *ordre != suite
        {
            if suite == Ordre::Tenir {
                info!(numero = u.numero, "dépanneur : ordre de dépannage terminé");
                portes.extend(nouveaux.0.get(&u.numero).filter(|r| r.place == Place::Monte).map(|r| r.numero));
            }
            *ordre = suite;
        }
    }
    // Un véhicule qui roulait tient là où on le posera : il ne repart pas vers son ancien but.
    for (.., mut ordre) in unites.iter_mut().filter(|(u, ..)| portes.contains(&u.numero)) {
        *ordre = Ordre::Tenir;
    }
    if *attelages != nouveaux {
        *attelages = nouveaux;
    }
}

/// Place et cap d'un véhicule remorqué de longueur `longueur`, tiré vers l'arrière `attache` de son
/// dépanneur : au bout de la barre, il le suit, le nez vers lui ; `pas` : ce qu'il avance au plus (m).
fn traine(m: &Mobile, longueur: f32, attache: Pos, pas: f32) -> (Pos, f32) {
    let v = m.pos.vector_to(attache);
    let d = v[0].hypot(v[1]);
    let tire = (d - longueur / 2.0 - BARRE).min(pas);
    if tire <= 0.0 {
        return (m.pos, m.cap);
    }
    (m.pos.offset([v[0] / d * tire, v[1] / d * tire]), v[1].atan2(v[0]))
}

/// Les véhicules remorqués ou portés suivent leur dépanneur (phase Mouvement, après [`super::avancer`]).
/// L'attelage se défait si l'un des deux n'est plus au sol, si le dépanneur est détruit, ou une fois le véhicule porté
/// descendu.
pub(super) fn tirer(
    (catalogue, avaries): (Res<Catalogue>, Res<Avaries>),
    mut attelages: ResMut<Attelages>,
    mut unites: Query<(&Unite, &mut Mobile), With<Carburant>>,
) {
    if attelages.0.is_empty() {
        return;
    }
    // Les dépanneurs qui remorquent, puis la nouvelle place de chaque remorqué.
    let tracteurs: BTreeMap<u32, (Mobile, Gabarit, Option<Plateau>)> = unites
        .iter()
        .filter(|(u, _)| attelages.0.contains_key(&u.numero) && !avaries.detruit(u.numero))
        .filter_map(|(u, m)| Some((u.numero, (*m, Gabarit::de(&catalogue, u.genre)?, plateau(&catalogue, u.genre)))))
        .collect();
    let mut tenus = attelages.0.clone();
    tenus.retain(|n, _| tracteurs.contains_key(n));
    let tireurs: BTreeMap<u32, u32> = tenus.iter().map(|(&n, r)| (r.numero, n)).collect();
    let mut suivis = Vec::with_capacity(tireurs.len());
    for (u, mut m) in &mut unites {
        let Some(n) = tireurs.get(&u.numero) else { continue };
        let Some((&(t, tracteur, plateau), r)) = tracteurs.get(n).zip(tenus.get_mut(n)) else { continue };
        let Some(g) = Gabarit::de(&catalogue, u.genre) else { continue };
        let suivi = if let Some(plateau) = plateau {
            let convoi = Convoi { porteur: t, plateau, gabarits: [tracteur, g] };
            let (suivi, place) = convoi.avancer(&m, r.place);
            if place == Place::Descend && convoi.descendu(&suivi) {
                info!(numero = n, "porte-char : véhicule {} posé", u.numero);
            } else {
                suivis.push(u.numero);
            }
            r.place = place;
            suivi
        } else {
            suivis.push(u.numero);
            let demi = tracteur.longueur / 2.0;
            let arriere = t.pos.offset([-t.cap.cos() * demi, -t.cap.sin() * demi]);
            let pas = if a_l_arret(&t) { 0.0 } else { (t.vitesse[0].hypot(t.vitesse[1]) + TENSION) * DT };
            let (pos, cap) = traine(&m, g.longueur, arriere, pas);
            Mobile { pos, cap, vitesse: t.vitesse }
        };
        if *m != suivi {
            *m = suivi;
        }
    }
    tenus.retain(|_, r| suivis.contains(&r.numero));
    if attelages.0 != tenus {
        attelages.0 = tenus;
    }
}

crate::etat::format::sauver_newtype!(Attelages);
crate::etat::format::sauver_struct!(Remorque { numero, genre, place });

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;

    #[test]
    fn un_vehicule_remorque_suit_au_bout_de_sa_barre() {
        let p = Pos { tile: TileId { ix: 1, iy: 2 }, local: [0.0, 0.0] };
        let mut m = Mobile { pos: p, cap: 0.0, vitesse: [0.0; 2] };
        // Six mètres de long : la barre est tendue quand l'attache est à quatre mètres.
        assert_eq!(traine(&m, 6.0, p.offset([3.5, 0.0]), 1.0), (p, 0.0));
        // Le dépanneur part vers le nord : le remorqué pivote et finit derrière lui.
        for k in 0..200 {
            let attache = p.offset([4.0, k as f32 * 0.2]);
            (m.pos, m.cap) = traine(&m, 6.0, attache, 1.0);
            assert!(m.pos.distance(attache) <= 4.0 + 1e-3);
        }
        assert!((m.cap - std::f32::consts::FRAC_PI_2).abs() < 0.01, "{}", m.cap);
        // Barre détendue de loin : il ne saute pas.
        let (q, _) = traine(&m, 6.0, m.pos.offset([20.0, 0.0]), 0.1);
        assert!(m.pos.distance(q) <= 0.1 + 1e-4);
    }
}
