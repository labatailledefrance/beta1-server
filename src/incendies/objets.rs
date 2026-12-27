//! **Objets en feu** (A-06) : constructions et dépôts, ni végétation ni bâtiments.
//!
//! Chaque domaine tient le feu des siens ([`Foyers`], par [`Contact`]) et l'annonce une fois par seconde
//! ([`ObjetEnFeu`]) ; le feu les relève ([`relever`]), et tout le monde les voit alors comme une flamme : les unités
//! s'en écartent, les lances les arrosent, ils fument.
//!
//! - **Prise** : des flammes à moins de [`CONTACT`] m, végétation ou autre objet, l'allument avec la chance `prise` du
//!   catalogue à chaque seconde, s'il n'est pas mouillé.
//! - **Contagion** : il allume la végétation autour de lui.
//! - **L'eau** l'éteint quand il en a reçu assez pour sa surface, comme un bâtiment (`eau_batiment`).

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::{PI, TAU};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::ReglesFeu;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::MAX_OBJETS_EN_FEU;
use beta1_common::rng::{hash3, uniform};

use super::eau::Arrosage;
use super::{Incendies, evenement};
use crate::app::{ScenarioEnCours, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::tiles::autour;
use crate::tiles::terrain::{CASE, case, centre_de_case};

/// Période où un objet prend feu et brûle (ticks) : 1 s.
pub const PERIODE: u64 = secondes(1);
/// La même, en minutes.
pub const MINUTES: f32 = 1.0 / 60.0;
/// Période où il allume la végétation autour de lui (ticks) : 10 s.
const CONTAGION: u64 = secondes(10);
/// Distance des flammes qui touchent un objet, depuis son bord (m).
const CONTACT: f32 = 3.0;
/// Tirage de la prise du feu.
const TIRAGE: u64 = 0x6f62_6a65_7473;

/// Un objet brûle, une fois par seconde tant qu'il brûle.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct ObjetEnFeu {
    /// Son centre.
    pub pos: Pos,
    /// Rayon de ses flammes (m).
    pub rayon: f32,
}

/// Les objets prennent feu et brûlent, un domaine après l'autre (phase Combat, avant [`super::Propagation`]).
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Embrasement {
    /// Constructions.
    Constructions,
    /// Dépôts.
    Depots,
}

/// Barre de vie perdue (sur 255), `avant` l'étant déjà, après une seconde au contact de flammes qui détruisent en
/// `minutes` un véhicule ou un aéronef comme l'unité `numero`, au tick `tick`.
pub fn ronger(avant: u8, minutes: f32, (numero, tick): (u32, u64)) -> u8 {
    // La part d'une seconde n'est pas entière : l'arrondi se tire au sort.
    let alea = uniform(hash3(u64::from(numero), 0x666c_616d_6d65, tick));
    avant.saturating_add((f32::from(u8::MAX) * MINUTES / minutes + alea) as u8)
}

/// Un objet qui peut brûler.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Objet {
    /// Son numéro, dans son domaine.
    pub numero: u32,
    /// Son centre.
    pub pos: Pos,
    /// Son rayon (m).
    pub rayon: f32,
}

/// Objets d'un domaine qui brûlent : leur numéro, et l'eau qu'ils ont reçue (L). `None` : éteint depuis moins d'une
/// seconde, le temps que ses propres flammes disparaissent et ne le rallument pas.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Foyers(BTreeMap<u32, Option<f32>>);

crate::etat::format::sauver_newtype!(Foyers);

impl Foyers {
    /// L'objet `numero` brûle.
    pub fn contient(&self, numero: u32) -> bool {
        self.0.get(&numero).is_some_and(Option::is_some)
    }

    /// Le feu et l'eau de ce tick sur tous les `objets` du domaine.
    fn avancer(&mut self, objets: &[Objet], eaux: &[Arrosage], feu: &Feu) {
        let connus: BTreeSet<u32> = objets.iter().map(|o| o.numero).collect();
        self.0.retain(|n, _| connus.contains(n));
        for o in objets {
            let touche = |a: &&Arrosage| a.pos.distance(o.pos) <= a.extinction.rayon + o.rayon;
            match self.0.get_mut(&o.numero) {
                Some(Some(recue)) => {
                    *recue += eaux.iter().filter(touche).map(|a| a.litres).sum::<f32>();
                    if *recue >= feu.regles.eau_batiment * PI * o.rayon * o.rayon {
                        info!(numero = o.numero, "objet éteint au tick {}", feu.tick);
                        self.0.insert(o.numero, None);
                    }
                }
                Some(None) if feu.seconde() => {
                    self.0.remove(&o.numero);
                }
                None if feu.prend(o) => {
                    info!(numero = o.numero, "objet en feu au tick {}", feu.tick);
                    self.0.insert(o.numero, Some(0.0));
                }
                _ => {}
            }
        }
    }
}

/// Ce qui décide si un objet prend feu.
struct Feu<'a> {
    incendies: &'a Incendies,
    regles: &'a ReglesFeu,
    tick: u64,
    /// Graine du domaine.
    graine: u64,
}

impl Feu<'_> {
    fn seconde(&self) -> bool {
        self.tick.is_multiple_of(PERIODE)
    }

    fn prend(&self, o: &Objet) -> bool {
        self.seconde()
            && self.incendies.proche(o.pos, o.rayon + CONTACT)
            && !self.incendies.mouillee(o.pos, self.tick)
            && uniform(hash3(self.graine ^ TIRAGE, u64::from(o.numero), self.tick)) < self.regles.prise
    }
}

/// Le feu tel qu'un domaine le suit pour ses objets.
#[derive(SystemParam)]
pub struct Contact<'w, 's> {
    tick: Res<'w, Tick>,
    scenario: Res<'w, ScenarioEnCours>,
    catalogue: Res<'w, Catalogue>,
    incendies: Res<'w, Incendies>,
    eaux: MessageReader<'w, 's, Arrosage>,
}

impl Contact<'_, '_> {
    /// Fait prendre et éteint, à ce tick, les `objets` d'un domaine (tous ceux qui peuvent brûler) ; rend vrai une fois
    /// par seconde s'il y en a qui brûlent : le moment d'en compter les dégâts et de les annoncer.
    pub fn suivre(&mut self, foyers: &mut Foyers, domaine: Embrasement, objets: impl FnOnce() -> Vec<Objet>) -> bool {
        let eaux: Vec<Arrosage> = self.eaux.read().copied().collect();
        let tick = self.tick.0;
        let seconde = tick.is_multiple_of(PERIODE);
        let Some(regles) = self.catalogue.feu() else { return false };
        let rien = foyers.0.is_empty() && (!seconde || self.incendies.aucun());
        if rien || !seconde && eaux.is_empty() {
            return false;
        }
        let graine = self.scenario.0.as_ref().map_or(0, |s| s.graine) ^ domaine as u64;
        foyers.avancer(&objets(), &eaux, &Feu { incendies: &self.incendies, regles, tick, graine });
        seconde && foyers.0.values().any(Option::is_some)
    }
}

impl Incendies {
    /// Rien ne brûle : ni végétation, ni objet. Les bâtiments sont à part ([`crate::batiments`]).
    pub fn aucun(&self) -> bool {
        self.tuiles.iter().all(|f| f.nb_en_feu == 0 && f.objets.is_empty())
    }

    /// La case de `p` est mouillée au tick `t`.
    fn mouillee(&self, p: Pos, t: u64) -> bool {
        let p = p.normalized();
        let k = case(p.local).map(|k| k as u32);
        k.zip(self.tuile(p.tile)).is_some_and(|(k, f)| f.mouillees.seche(k, t).is_some())
    }

    /// Objets en feu des tiles autour de celle de `p` : leur centre et leur rayon.
    fn objets_autour(&self, p: Pos) -> impl Iterator<Item = (Pos, f32)> + '_ {
        let tiles = autour(p.normalized().tile).filter_map(|t| Some((t, self.tuile(t)?)));
        tiles.flat_map(|(t, f)| f.objets.iter().map(move |(&k, &r)| (centre_de_case(t, k as usize), f32::from(r))))
    }

    /// Les flammes d'un objet sont à moins de `d` m de `p`.
    pub fn objet_proche(&self, p: Pos, d: f32) -> bool {
        self.objets_autour(p).any(|(c, r)| c.distance(p) < d + r)
    }

    /// L'objet en feu le plus proche de `p`, parmi ceux à `rayon` m au plus de `centre`.
    pub(super) fn objet_le_plus_proche(&self, p: Pos, centre: Pos, rayon: f32) -> Option<Pos> {
        let a_portee = self.objets_autour(centre).map(|x| x.0).filter(|c| c.distance(centre) <= rayon);
        a_portee.min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
    }

    /// Les objets de la tile d'indice `i` allument la végétation contre eux : huit points, à une case de leur bord.
    fn contaminer(&mut self, i: u32) {
        let f = &self.tuiles[i as usize];
        let (t, objets) = (f.id, f.objets.clone());
        for (k, r) in objets {
            let c = centre_de_case(t, k as usize);
            for n in 0..8 {
                let (s, co) = (TAU * n as f32 / 8.0).sin_cos();
                let d = f32::from(r) + CASE;
                let p = c.offset([d * co, d * s]).normalized();
                let Some(k) = case(p.local) else { continue };
                let i = self.indice(p.tile);
                self.immediats.push(evenement(false, i, k as u32));
            }
        }
    }
}

/// Relève les objets qui brûlent, une fois par seconde ; toutes les 10 s, ils allument la végétation autour d'eux.
pub(super) fn relever(tick: Res<Tick>, mut lus: MessageReader<ObjetEnFeu>, mut incendies: ResMut<Incendies>) {
    let annonces: Vec<ObjetEnFeu> = lus.read().copied().collect();
    if !tick.0.is_multiple_of(PERIODE) || annonces.is_empty() && incendies.tuiles.iter().all(|f| f.objets.is_empty()) {
        return;
    }
    let mut par_tile: BTreeMap<TileId, BTreeMap<u32, u8>> = BTreeMap::new();
    for o in annonces {
        let p = o.pos.normalized();
        let Some(k) = case(p.local) else { continue };
        let r = par_tile.entry(p.tile).or_default().entry(k as u32).or_default();
        *r = (*r).max(o.rayon.ceil().clamp(1.0, 255.0) as u8);
    }
    let eteintes = incendies.iter().filter(|(_, f)| !f.objets.is_empty()).map(|(t, _)| t);
    let tiles: BTreeSet<TileId> = eteintes.chain(par_tile.keys().copied()).collect();
    for t in tiles {
        let mut objets = par_tile.remove(&t).unwrap_or_default();
        while objets.len() > MAX_OBJETS_EN_FEU {
            objets.pop_last();
        }
        let i = incendies.indice(t);
        let f = &mut incendies.tuiles[i as usize];
        if f.objets != objets {
            (f.objets, f.version) = (objets, tick.0);
        }
        if tick.0.is_multiple_of(CONTAGION) {
            incendies.contaminer(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::catalogue::Extinction;

    const T: TileId = TileId { ix: 10, iy: 20 };
    const REGLES: ReglesFeu = ReglesFeu {
        eau_batiment: 10.0,
        densite: 0.3,
        surface: 500_000.0,
        aspiration: 0.0,
        vent_max: 0.0,
        pente: 0.0,
        fumee: 0.0,
        prise: 1.0,
        vehicule: 6.0,
    };

    fn en(x: f32) -> Pos {
        Pos { tile: T, local: [x, 0.0] }
    }

    #[test]
    fn un_objet_prend_au_contact_puis_l_eau_l_eteint() {
        let mut incendies = Incendies::default();
        let i = incendies.indice(T);
        incendies.tuiles[i as usize].objets.insert(case([0.0, 0.0]).unwrap() as u32, 4);
        assert!(!incendies.aucun());
        let objets = [Objet { numero: 1, pos: en(9.0), rayon: 3.0 }, Objet { numero: 2, pos: en(20.0), rayon: 3.0 }];
        let mut foyers = Foyers::default();
        let feu = |tick| Feu { incendies: &incendies, regles: &REGLES, tick, graine: 1 };
        // Il faut une seconde entière, et des flammes contre lui.
        foyers.avancer(&objets, &[], &feu(PERIODE + 1));
        assert!(!foyers.contient(1));
        foyers.avancer(&objets, &[], &feu(PERIODE));
        assert!(foyers.contient(1) && !foyers.contient(2));
        // 28 m² à 10 L par m².
        let extinction = Extinction { rayon: 2.0, duree: 600.0, retardant: false };
        let eau = |litres| [Arrosage { pos: en(9.0), litres, extinction }];
        foyers.avancer(&objets, &eau(200.0), &feu(PERIODE + 1));
        assert!(foyers.contient(1));
        foyers.avancer(&objets, &eau(100.0), &feu(PERIODE + 2));
        assert!(!foyers.contient(1));
        // Il attend une seconde pleine avant de pouvoir reprendre.
        foyers.avancer(&objets, &[], &feu(2 * PERIODE));
        assert!(!foyers.contient(1));
        foyers.avancer(&objets, &[], &feu(3 * PERIODE));
        assert!(foyers.contient(1));
        // Un objet qui n'est plus là ne brûle plus.
        foyers.avancer(&objets[1..], &[], &feu(3 * PERIODE + 1));
        assert_eq!(foyers, Foyers::default());
    }

    #[test]
    fn les_flammes_d_un_objet_comptent_comme_les_autres() {
        let mut incendies = Incendies::default();
        let i = incendies.indice(T);
        incendies.tuiles[i as usize].objets.insert(case([400.0, 0.0]).unwrap() as u32, 4);
        assert!(incendies.proche(en(408.0), 6.0) && !incendies.proche(en(420.0), 6.0));
        let vue = incendies.plus_proche(en(300.0), en(380.0), 50.0).unwrap();
        assert!(vue.distance(en(401.0)) < 2.0);
        assert_eq!(incendies.plus_proche(en(300.0), en(300.0), 50.0), None);
        incendies.contaminer(i);
        assert_eq!(incendies.immediats.len(), 8);
    }
}
