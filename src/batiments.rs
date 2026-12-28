//! Bâtiments (B-02, A-06 ; P-27) : leurs dégâts et leur feu, par tile.
//!
//! Les bâtiments viennent de la BD TOPO (section des bâtiments des tiles), dans l'ordre de leur
//! section, celui du client. Leur état ([`Degats`]) part aux clients par tile.
//!
//! **Dégâts** : chaque bâtiment a une **barre de vie** ; le souffle de toute explosion lui en enlève
//! une part selon la surpression de crête et les seuils de sa classe ([`souffle`]), et ces pertes
//! se cumulent ; l'état visible la suit : vitres soufflées dès un quart perdu, toit arraché et
//! façade éventrée à la moitié, effondrement à la fin.
//!
//! **Feu** : un bâtiment est intact, **en feu** pendant une durée propre à sa classe, puis
//! **brûlé** : il n'en reste qu'une carcasse (toit et planchers partis, murs noircis), ou un
//! effondrement pour le bois, les constructions légères et les hangars. Ce qui l'allume :
//! - l'**éclair** d'une explosion, à travers ses fenêtres (rideaux, mobilier), selon la fluence à
//!   son centre et sa classe, et le **souffle** (bâtiment éventré ou effondré : chauffage, gaz,
//!   court-circuits), précalculés avec l'explosion ([`souffle`]) ;
//! - un **bâtiment voisin** en feu, d'autant plus vite qu'il est proche ;
//! - la **végétation** qui brûle contre lui ;
//! - une **arme incendiaire** : une bombe, précalculée comme son souffle, ou les flammes qui l'atteignent ([`foyers`]).
//!
//! Un bâtiment en feu allume la végétation autour de lui. Les décisions sont tirées du bâtiment,
//! de la tile et du tick : rien ne dépend de l'ordre des threads.
//!
//! Le feu connaît les bâtiments des tiles lues par le précalcul d'une explosion (la zone du souffle)
//! et de celles où brûle la végétation ([`lecture`]).
//!
//! Un bâtiment brûlé ou effondré est **perdu** ([`BatimentPerdu`]) : les autres domaines y font
//! mourir ceux qui y sont restés. On n'entre plus dans un bâtiment en feu ou perdu ([`habitable`]).
//! Effondré, il laisse des gravats ([`effondrement`]). Un mod ou le scénario peut en endommager d'avance
//! ([`depart`]). Celui d'une mairie se rebâtit ([`BatimentRebati`]).
//!
//! Seuils, durées et chances viennent du catalogue ([`ReglesBatiments`]) : sans elles, ni souffle ni feu.

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::ReglesBatiments;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{BATIMENT_EFFONDRE, BATIMENT_EVENTRE};
use beta1_common::rng::{hash3, uniform};

use crate::app::{DT, Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::incendies::{self, Allumage, FeuDeTile, Flammes, Incendies};
use crate::tiles::terrain::case;

mod depart;
mod effondrement;
mod foyers;
mod lecture;
pub mod souffle;

pub use foyers::mur_en_feu;

/// Intact.
pub const INTACT: u8 = 0;
/// En feu.
pub const EN_FEU: u8 = 1;
/// Brûlé.
pub const BRULE: u8 = 2;

/// Classe des constructions légères (la première de [`beta1_common::catalogue::CLASSES_BATIMENTS`]).
const LEGER: u8 = 0;
/// Période des propagations (ticks) : 30 s, celle des chances du catalogue ([`ReglesBatiments`]).
const PERIODE: u64 = crate::app::secondes(30);
/// Est-ce au tick `t` que le feu se propage depuis les bâtiments de `tile` ? Une fois par [`PERIODE`], chaque tile à son
/// tour : une explosion nucléaire en allume plus de mille, qui feraient ensemble un tick de plusieurs centaines de ms.
fn a_son_tour(t: u64, tile: TileId) -> bool {
    (t + hash3(0x746f_7572, tile.ix as u64, tile.iy as u64) % PERIODE).is_multiple_of(PERIODE)
}

/// Côté des paniers du voisinage (m) : la plus grande portée de la contagion au catalogue.
const PANIER: f32 = 50.0;
const PANIERS: usize = 20;

/// Bâtiments d'une tile, ce que le feu en connaît (ordre de la section de la tile).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BatimentsTile {
    /// Identifiant BD TOPO de chacun.
    pub ids: Vec<u64>,
    /// Centre (m, repère de la tile).
    pub centres: Vec<[f32; 2]>,
    /// Rayon de l'emprise (m, disque de même aire).
    pub rayons: Vec<f32>,
    /// Classe face au souffle et au feu.
    pub classes: Vec<u8>,
    /// Bâtiments de chaque panier de 50 m (20 × 20, ligne 0 au sud).
    paniers: Vec<Vec<u32>>,
}

impl BatimentsTile {
    /// Depuis les bâtiments lus (ids, centres, rayons, classes).
    pub fn new(ids: Vec<u64>, centres: Vec<[f32; 2]>, rayons: Vec<f32>, classes: Vec<u8>) -> BatimentsTile {
        let mut paniers = vec![Vec::new(); PANIERS * PANIERS];
        for (i, c) in centres.iter().enumerate() {
            paniers[panier(*c)].push(i as u32);
        }
        BatimentsTile { ids, centres, rayons, classes, paniers }
    }
}

fn panier(c: [f32; 2]) -> usize {
    let q = |x: f32| (((x + 500.0) / PANIER) as i32).clamp(0, PANIERS as i32 - 1) as usize;
    q(c[1]) * PANIERS + q(c[0])
}

/// Bâtiments connus du feu et agenda de leurs allumages et extinctions.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct FeuxBatiments {
    /// Bâtiments des tiles lues, partagés avec les tâches de fond.
    pub tiles: BTreeMap<TileId, Arc<BatimentsTile>>,
    /// Tiles dont les bâtiments sont en lecture ([`lecture`]) : tick de leur mise en service.
    lectures: BTreeMap<TileId, u64>,
    /// Par tick : (tile, bâtiment, s'éteint).
    agenda: BTreeMap<u64, Vec<(TileId, u32, bool)>>,
    /// Bâtiments mouillés, et ceux qu'on éteint : (tile, bâtiment).
    eau: BTreeMap<(TileId, u32), foyers::Eau>,
    /// Flammes sur une tile dont les bâtiments sont en lecture.
    flammes: Vec<Flammes>,
    /// Bâtiments en feu, brûlés.
    pub en_feu: u64,
    pub brules: u64,
}

impl FeuxBatiments {
    /// Programme l'allumage (ou l'extinction) du bâtiment `i` de la tile `t` au tick `quand`.
    pub fn programmer(&mut self, quand: u64, t: TileId, i: u32, eteindre: bool) {
        self.agenda.entry(quand).or_default().push((t, i, eteindre));
    }

    /// Bâtiments de la tile `t`, s'ils sont connus.
    fn de(&self, t: TileId) -> Option<&BatimentsTile> {
        self.tiles.get(&t).map(Arc::as_ref)
    }

    /// Bâtiments connus autour de `p`, à [`PANIER`] m au moins : (tile, ses bâtiments, rang).
    fn autour(&self, p: Pos) -> impl Iterator<Item = (TileId, &BatimentsTile, usize)> {
        (-1..=1).flat_map(|dj| (-1..=1).map(move |di| (di, dj))).flat_map(move |(di, dj)| {
            let q = p.offset([di as f32 * PANIER, dj as f32 * PANIER]).normalized();
            let tile = self.de(q.tile).map(|b| (b, &b.paniers[panier(q.local)]));
            tile.into_iter().flat_map(move |(b, rangs)| rangs.iter().map(move |&j| (q.tile, b, j as usize)))
        })
    }
}

/// Un bâtiment vient d'être perdu : brûlé, ou effondré. Ceux qui y sont restés y meurent ; s'il
/// s'effondre, ceux qui sont dehors contre ses murs peuvent être blessés (A-18).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct BatimentPerdu {
    /// Tile qui le possède.
    pub tile: TileId,
    /// Son identifiant.
    pub batiment: u64,
    /// Son centre.
    pub centre: Pos,
    /// Rayon de son emprise (m, disque de même aire).
    pub rayon: f32,
    /// Il s'est effondré ; sinon, il n'en reste que les murs.
    pub effondre: bool,
}

impl BatimentPerdu {
    /// Le bâtiment de rang `i` de la tile `tile`.
    fn de(tile: TileId, b: &BatimentsTile, i: usize, effondre: bool) -> BatimentPerdu {
        let centre = Pos { tile, local: b.centres[i] };
        BatimentPerdu { tile, batiment: b.ids[i], centre, rayon: b.rayons[i], effondre }
    }
}

/// Un bâtiment perdu a été rebâti : au tick suivant, il est intact.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatimentRebati {
    /// Tile qui le possède.
    pub tile: TileId,
    /// Son identifiant.
    pub batiment: u64,
}

/// Le bâtiment le plus proche de `p` parmi ceux que le feu connaît : ses murs à [`PANIER`] m au plus, et ni
/// abri ni cabane.
pub fn le_plus_proche(feux: &FeuxBatiments, p: Pos) -> Option<(TileId, u64)> {
    let ecarts = |t: TileId, b: &BatimentsTile, j: usize| {
        let d = p.distance(Pos { tile: t, local: b.centres[j] });
        [(d - b.rayons[j]).max(0.0), d]
    };
    feux.autour(p)
        .filter(|(_, b, j)| b.classes[*j] != LEGER)
        .map(|(t, b, j)| (ecarts(t, b, j), (t, b.ids[j])))
        .filter(|x| x.0[0] <= PANIER)
        .min_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.0[1].total_cmp(&b.0[1])).then(a.1.cmp(&b.1)))
        .map(|x| x.1)
}

/// On peut entrer, ou rester, dans le bâtiment `id` de la tile `t` : ni en feu, ni brûlé, ni
/// effondré.
pub fn habitable(feux: &FeuxBatiments, degats: &Degats, t: TileId, id: u64) -> bool {
    let Some((b, e)) = feux.tiles.get(&t).zip(degats.tiles.get(&t)) else { return true };
    b.ids
        .iter()
        .position(|x| *x == id)
        .is_none_or(|i| degats.feu(t, i) == INTACT && e.etats.get(i).is_none_or(|x| *x < BATIMENT_EFFONDRE))
}

/// Bâtiments en feu de la tile `t`.
pub fn brulent(feux: &FeuxBatiments, degats: &Degats, t: TileId) -> impl Iterator<Item = u64> {
    let connus = feux.tiles.get(&t).zip(degats.tiles.get(&t)).into_iter();
    connus.flat_map(|(b, e)| b.ids.iter().zip(&e.feux)).filter(|(_, f)| **f == EN_FEU).map(|(id, _)| *id)
}

/// Un bâtiment brûle à moins de `d` m ([`PANIER`] au plus) de `p`, compté depuis ses murs.
pub fn feu_proche(feux: &FeuxBatiments, degats: &Degats, p: Pos, d: f32) -> bool {
    feux.en_feu > 0
        && feux.autour(p).any(|(t, b, j)| {
            degats.feu(t, j) == EN_FEU && p.distance(Pos { tile: t, local: b.centres[j] }) - b.rayons[j] < d
        })
}

/// Tirage dans [0, 1[ pour un bâtiment, un tick et un usage.
fn tirage(graine: u64, id: u64, tick: u64, k: u64) -> f32 {
    uniform(hash3(graine ^ k, id, tick))
}

/// Dégâts et feu des bâtiments d'une tile (ordre de la section des bâtiments).
#[derive(Debug, Clone, PartialEq)]
pub struct EtatBatiments {
    /// Tick du dernier changement.
    pub version: u64,
    /// Barre de vie perdue, sur 255 (pertes cumulées des explosions, B-02).
    pub pertes: Vec<u8>,
    /// État visible, d'après la barre de vie et le feu (`beta1_common::protocol::BATIMENT_*`).
    pub etats: Vec<u8>,
    /// Feu ([`INTACT`], [`EN_FEU`], [`BRULE`]).
    pub feux: Vec<u8>,
}

/// Dégâts et feu des bâtiments (P-27), par tile.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Degats {
    /// Par tile.
    pub tiles: BTreeMap<TileId, EtatBatiments>,
    /// Tick du dernier changement, toutes tiles (l'instantané du réseau le suit).
    pub version: u64,
}

impl Degats {
    /// État des `n` bâtiments de la tile `t`, créé intact au besoin.
    pub fn tile(&mut self, t: TileId, n: usize) -> &mut EtatBatiments {
        self.tiles.entry(t).or_insert_with(|| EtatBatiments {
            version: 0,
            pertes: vec![0; n],
            etats: vec![0; n],
            feux: vec![0; n],
        })
    }

    /// Feu du bâtiment de rang `i` de la tile `t` ([`INTACT`] s'il n'a rien subi).
    fn feu(&self, t: TileId, i: usize) -> u8 {
        self.tiles.get(&t).and_then(|e| e.feux.get(i)).copied().unwrap_or(INTACT)
    }
}

/// Le feu des bâtiments à ce tick (phase Combat) : les [`BatimentPerdu`] se lisent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct FeuDesBatiments;

/// Les gravats des effondrements ferment leurs cases (phase Nettoyage) : qui en ferme ou en rouvre d'autres
/// à cette phase se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Effondrements;

/// Plugin des bâtiments.
pub struct BatimentsPlugin;

impl Plugin for BatimentsPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Degats>("batiments.degats").inscrire_ressource::<FeuxBatiments>("batiments.feux");
        app.inscrire_ressource::<effondrement::Chutes>("batiments.chutes")
            .inscrire_messages::<BatimentRebati>("batiments.rebatis");
        app.init_resource::<Degats>()
            .init_resource::<FeuxBatiments>()
            .init_resource::<souffle::Precalculs>()
            .init_resource::<lecture::Lectures>()
            .init_resource::<effondrement::Chutes>()
            .init_resource::<effondrement::Calculs>()
            .add_message::<BatimentPerdu>()
            .add_systems(FixedUpdate, souffle::lancer.in_set(crate::explosions::Annonces))
            .add_systems(FixedUpdate, souffle::appliquer.in_set(crate::explosions::Effets))
            .add_systems(
                FixedUpdate,
                (
                    depart::endommager.run_if(depart::monde_neuf),
                    relever,
                    lecture::connaitre,
                    foyers::enflammer,
                    foyers::arroser,
                    bruler,
                    foyers::embraser,
                )
                    .chain()
                    .in_set(Phase::Combat)
                    .in_set(FeuDesBatiments)
                    .after(crate::explosions::Effets)
                    .after(crate::unites::combat::Tirs)
                    .before(incendies::objets::Embrasement::Constructions)
                    .before(incendies::Propagation),
            )
            .add_systems(FixedUpdate, effondrement::tomber.in_set(Phase::Nettoyage).in_set(Effondrements));
    }
}

/// Les bâtiments rebâtis au tick d'avant sont intacts.
fn relever(
    tick: Res<Tick>,
    mut lus: MessageReader<BatimentRebati>,
    mut feux: ResMut<FeuxBatiments>,
    mut degats: ResMut<Degats>,
) {
    for r in lus.read() {
        let Some(k) = feux.tiles.get(&r.tile).and_then(|b| b.ids.iter().position(|id| *id == r.batiment)) else {
            continue;
        };
        let Some(e) = degats.tiles.get_mut(&r.tile).filter(|e| k < e.etats.len()) else { continue };
        feux.brules -= u64::from(e.feux[k] == BRULE);
        (e.pertes[k], e.etats[k], e.feux[k], e.version) = (0, 0, INTACT, tick.0);
        degats.version = tick.0;
    }
}

/// Allumages et extinctions de ce tick ; toutes les 30 s, chaque tile à son tour ([`a_son_tour`]), le feu passe d'un
/// bâtiment à ses voisins, à la végétation autour, et de la végétation aux bâtiments.
fn bruler(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    scenario: Res<ScenarioEnCours>,
    incendies: Res<Incendies>,
    mut feux: ResMut<FeuxBatiments>,
    mut degats: ResMut<Degats>,
    (mut allumages, mut perdus): (MessageWriter<Allumage>, MessageWriter<BatimentPerdu>),
) {
    let Some(regles) = catalogue.batiments() else { return };
    let t = tick.0;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine) ^ 0x6665_7562_6174;
    let feux = &mut *feux;
    if echeances((t, graine, regles), feux, &mut degats, &mut perdus) {
        degats.version = t;
    }
    let mut nouveaux: Vec<(TileId, u32)> = Vec::new();
    for (&tile, b) in feux.tiles.iter().filter(|(tile, _)| a_son_tour(t, **tile)) {
        gagner((t, graine, regles), (&*feux, &*degats, &*incendies), (tile, b), &mut allumages, &mut nouveaux);
    }
    nouveaux.retain(|&(tile, i)| !feux.mouille(tile, i, t));
    nouveaux.sort_unstable();
    nouveaux.dedup();
    for (tile, i) in nouveaux {
        feux.programmer(t + 1, tile, i, false);
    }
    if t.is_multiple_of(PERIODE) {
        foyers::secher(t, feux, &degats);
    }
    // Journal : chaque minute.
    if t.is_multiple_of(crate::app::secondes(60)) && feux.en_feu + feux.brules > 0 {
        let programmes: usize = feux.agenda.values().map(Vec::len).sum();
        debug!("bâtiments, tick {t} : {} en feu, {} brûlés, {programmes} programmés", feux.en_feu, feux.brules);
    }
}

/// Ce que le feu gagne depuis la tile `tile` : la végétation et les voisins de ses bâtiments en feu, et ses bâtiments
/// intacts que lèche sa végétation ; les bâtiments s'ajoutent à `nouveaux`.
fn gagner(
    (t, graine, regles): (u64, u64, &ReglesBatiments),
    (feux, degats, incendies): (&FeuxBatiments, &Degats, &Incendies),
    (tile, b): (TileId, &BatimentsTile),
    allumages: &mut MessageWriter<Allumage>,
    nouveaux: &mut Vec<(TileId, u32)>,
) {
    for i in (0..b.ids.len()).filter(|&i| degats.feu(tile, i) == EN_FEU) {
        aux_voisins((t, graine, regles), (feux, degats), (tile, b, i), allumages, nouveaux);
    }
    let Some(veg) = incendies.tuile(tile).filter(|v| v.nb_en_feu > 0 || !v.objets.is_empty()) else { return };
    let expose = |&i: &usize| degats.feu(tile, i) == INTACT && regles.classes[usize::from(b.classes[i])].feu > 0.0;
    for i in (0..b.ids.len()).filter(expose) {
        if leche(incendies, veg, Pos { tile, local: b.centres[i] }, b.rayons[i])
            && tirage(graine, b.ids[i], t, 3) < regles.vegetation
        {
            nouveaux.push((tile, i as u32));
        }
    }
}

/// Allumages et extinctions programmés jusqu'au tick `t` ; rend si l'état d'un bâtiment a changé.
fn echeances(
    (t, graine, regles): (u64, u64, &ReglesBatiments),
    feux: &mut FeuxBatiments,
    degats: &mut Degats,
    perdus: &mut MessageWriter<BatimentPerdu>,
) -> bool {
    let mut change = false;
    let echus: Vec<u64> = feux.agenda.range(..=t).map(|(k, _)| *k).collect();
    let dus: Vec<_> = echus.into_iter().flat_map(|k| feux.agenda.remove(&k).unwrap_or_default()).collect();
    for (tile, i, eteindre) in dus {
        let Some(b) = feux.tiles.get(&tile) else { continue };
        let e = degats.tile(tile, b.ids.len());
        let k = i as usize;
        let Some(f) = e.feux.get_mut(k) else { continue };
        let classe = &regles.classes[usize::from(b.classes[k])];
        if !eteindre && *f == INTACT && classe.feu > 0.0 {
            *f = EN_FEU;
            let duree = 60.0 * classe.feu * (0.7 + 0.6 * tirage(graine, b.ids[k], 0, 1));
            feux.agenda.entry(t + (duree / DT) as u64).or_default().push((tile, i, true));
            feux.en_feu += 1;
        } else if eteindre && *f == EN_FEU {
            *f = BRULE;
            let (reste, perdu) = if classe.effondre { (BATIMENT_EFFONDRE, u8::MAX) } else { (BATIMENT_EVENTRE, 128) };
            let effondre = reste == BATIMENT_EFFONDRE && e.etats[k] < BATIMENT_EFFONDRE;
            e.etats[k] = e.etats[k].max(reste);
            e.pertes[k] = e.pertes[k].max(perdu);
            perdus.write(BatimentPerdu::de(tile, b, k, effondre));
            feux.en_feu -= 1;
            feux.brules += 1;
        } else {
            continue;
        }
        e.version = t;
        change = true;
    }
    change
}

/// Le bâtiment en feu de rang `i` allume la végétation contre ses murs, et des voisins : ceux-ci
/// s'ajoutent à `nouveaux`.
fn aux_voisins(
    (t, graine, regles): (u64, u64, &ReglesBatiments),
    (feux, degats): (&FeuxBatiments, &Degats),
    (tile, b, i): (TileId, &BatimentsTile, usize),
    allumages: &mut MessageWriter<Allumage>,
    nouveaux: &mut Vec<(TileId, u32)>,
) {
    let (p, r) = (Pos { tile, local: b.centres[i] }, b.rayons[i]);
    // Vers la végétation : quatre points sur un cercle à 3 m des murs.
    for k in 0..4u64 {
        let a = std::f32::consts::TAU * tirage(graine, b.ids[i], t, 10 + k);
        allumages.write(Allumage { pos: p.offset([(r + 3.0) * a.cos(), (r + 3.0) * a.sin()]) });
    }
    for (voisine, v, j) in feux.autour(p) {
        if (voisine, j) == (tile, i) || degats.feu(voisine, j) != INTACT {
            continue;
        }
        let d = p.distance(Pos { tile: voisine, local: v.centres[j] });
        if d > regles.portee_contagion {
            continue;
        }
        let ecart = (d - r - v.rayons[j]).max(0.0);
        let chance = regles.contagion * (-ecart / regles.ecart_contagion).exp();
        if tirage(graine, v.ids[j] ^ b.ids[i], t, 2) < chance {
            nouveaux.push((voisine, j as u32));
        }
    }
}

/// La végétation ou un objet brûle contre les murs d'un bâtiment (centre `c`, rayon `r`) de la tile dont `veg`
/// est le feu : seize points sur un cercle à 2 m des murs.
fn leche(incendies: &Incendies, veg: &FeuDeTile, c: Pos, r: f32) -> bool {
    incendies.objet_proche(c, r + 2.0)
        || (0..16).any(|k| {
            let a = std::f32::consts::TAU * k as f32 / 16.0;
            let p = c.offset([(r + 2.0) * a.cos(), (r + 2.0) * a.sin()]).normalized();
            let feu = if p.tile == c.tile { Some(veg) } else { incendies.tuile(p.tile) };
            feu.zip(case(p.local)).is_some_and(|(v, k)| v.en_feu.contient(k as u32))
        })
}

// Instantané : les bâtiments connus (voisinage recalculé), l'agenda, les compteurs, les dégâts.
impl crate::etat::format::Sauver for BatimentsTile {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        self.ids.ecrire(w);
        self.centres.ecrire(w);
        self.rayons.ecrire(w);
        self.classes.ecrire(w);
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        let (ids, centres, rayons, classes) = (Vec::lire(r)?, Vec::lire(r)?, Vec::lire(r)?, Vec::lire(r)?);
        Ok(BatimentsTile::new(ids, centres, rayons, classes))
    }
}
crate::etat::format::sauver_struct!(FeuxBatiments { tiles, lectures, agenda, eau, flammes, en_feu, brules });
crate::etat::format::sauver_struct!(BatimentRebati { tile, batiment });
crate::etat::format::sauver_struct!(EtatBatiments { version, pertes, etats, feux });
crate::etat::format::sauver_struct!(Degats { tiles, version });
