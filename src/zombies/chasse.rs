//! Chasse : perception des humains, relais de l'alerte, poursuite, contact
//! (ZOMBIES.md, P-02, P-26).
//!
//! - **Perception** (phase Perception, en parallèle par tile) : chaque zombie
//!   regarde à sa période (1 s en errance, 0,25 s en chasse, étalée par
//!   identifiant) : sans stimulus, il perçoit au ralenti (A-03). Il voit un humain
//!   à moins de sa portée (selon le bâti de la tile, la nuit et la météo, A-01,
//!   A-11 ; éclairé par un projecteur, il se voit comme de jour), dans son cône en errance (tout autour en chasse, ou s'il le sent de
//!   près), si ni le relief ni le bâti ne coupent la ligne de vue. Il le chasse : but = position
//!   vue, mémoire de
//!   la proie. Il cherche les plus proches dans un arbre k-d (`regard`) ; loin de tous, il
//!   ne regarde pas ([`super::veille`]).
//! - **Relais** : un chasseur à l'alerte fraîche la passe à ses voisins
//!   proches, qui chassent le même but. Comme une rumeur de proche en proche :
//!   la foule converge sans que chacun ait vu la proie. D'une tile à l'autre aussi :
//!   un relayeur près du bord relaie aux voisins de l'autre côté.
//! - **Bruit** : un tir s'entend jusqu'à la portée du bruit de l'arme
//!   (catalogue). Un zombie qui ne chasse pas et l'entend, à sa période de
//!   perception, est attiré : il court vers le tireur pendant la durée
//!   d'attirance, sans relayer d'alerte ; s'il y voit un humain, il le
//!   chasse. Les bruits restent entendus le temps d'une période d'errance.
//!   Un projecteur allumé attire de même, tant qu'il éclaire.
//! - **Fumée** (A-16) : elle attire de même. Le vent la porte : plus loin sous le vent, moins loin
//!   contre lui ; le brouillard, la pluie et la neige la cachent.
//! - **Poursuite** (phase Mouvement) : droit vers le but, à la vitesse de
//!   course, en glissant le long des obstacles ; fin de la mémoire, ou but
//!   atteint sans alerte fraîche : retour à l'errance. Les obstacles se
//!   contournent par des champs de distance ([`super::champs`], P-03).
//! - **Contact** (phase Combat) : un zombie à moins de son rayon de contact
//!   mord ([`Morsure`]) ; l'humain mordu devient zombie après le délai de
//!   zombification ([`Zombification`], relevé en phase Nettoyage). Un véhicule ouvert
//!   à l'arrêt laisse mordre ses occupants : une fois par seconde, chaque zombie contre
//!   sa caisse en mord un. Un engin échoué ou un navire à quai aussi ([`super::embarcations`]).

use std::cell::OnceCell;
use std::collections::BTreeMap;

use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;

use beta1_common::emprise::Emprise;
use beta1_common::fumee::maille;
use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::tile::sections::GRID;
use beta1_common::vue::Conditions;

use super::embarcations::{Abordable, Embarcations};
use super::regard::{Cone, Humains, Regard};
use super::veille::Eveil;
use super::{Etat, Peuplee, ProchainZombie, SUR_PLACE, Zombie, Zombies, par_tile, peuplees};
use crate::app::Tick;
use crate::catalogue::{Catalogue, IdZombie, TypeZombie};
use crate::colons::{ColonZombifie, Colonies};
use crate::incendies::fumee::Voiles;
use crate::lumieres::{Lumieres, eclairees};
use crate::meteo::{Ciel, Horloge, Meteo};
use crate::paquets::{en_parallele, parcourir};
use crate::routes::grille::Grille;
use crate::tiles::terrain;
use crate::tiles::{TileActive, TilesActives};
use crate::unites::{AuSol, Mobile, Postee, Unite};

/// Humains candidats au plus, les plus proches, pour la ligne de vue.
const CANDIDATS: usize = 4;
/// Pas d'échantillonnage de la ligne de vue (m).
const PAS_VUE: f32 = 1.5;
/// Une alerte n'est relayée qu'à un voisin dont l'alerte est plus vieille d'au moins cela (ticks).
const ECART_RELAIS: u64 = crate::app::fraction(1, 5);
/// Distance sous laquelle le but est atteint (m).
const BUT_ATTEINT: f32 = 0.5;
/// Deux tirs à moins de cela l'un de l'autre font un seul bruit (m).
const FUSION_BRUITS: f32 = 10.0;

/// Ce qui attire les zombies : un bruit, ou une fumée.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bruit {
    /// D'où il vient : ils y vont.
    pub de: Pos,
    /// Jusqu'où on l'entend, sans vent (m).
    pub portee: f32,
    /// Tick où il s'est produit.
    pub tick: u64,
    /// Une fumée : ce que le vent ajoute à sa portée, dans le sens où il souffle, en part d'elle (1 au
    /// plus : deux fois plus loin sous le vent, rien contre lui). Nul pour un bruit.
    pub derive: [f32; 2],
}

impl Bruit {
    /// Bruit entendu à `portee` m tout autour.
    pub fn new(de: Pos, portee: f32, tick: u64) -> Bruit {
        Bruit { de, portee, tick, derive: [0.0; 2] }
    }

    /// Distance où il porte le plus loin (m).
    pub fn etendue(&self) -> f32 {
        self.portee * (1.0 + self.derive[0].hypot(self.derive[1]))
    }

    /// Part de la tile `t` jusqu'où il porte, de 0 à 1.
    pub fn couverture(&self, t: TileId) -> f32 {
        let centre = self.de.vector_to(Pos { tile: t, local: [0.0; 2] });
        let porte = |l: [f32; 2]| self.porte([centre[0] + l[0], centre[1] + l[1]]);
        let coins = [[-500.0, -500.0], [500.0, -500.0], [-500.0, 500.0], [500.0, 500.0]];
        if coins.into_iter().all(porte) { 1.0 } else { super::feu::part_de_tile(&porte) }
    }

    /// Il porte jusqu'à qui en est à `v` (m, de lui à l'autre).
    fn porte(&self, v: [f32; 2]) -> bool {
        let d2 = v[0] * v[0] + v[1] * v[1];
        if self.derive == [0.0; 2] {
            return d2 < self.portee * self.portee;
        }
        d2 < self.portee * (d2.sqrt() + self.derive[0] * v[0] + self.derive[1] * v[1])
    }
}

/// Dérive d'une fumée ([`Bruit::derive`]) sous un vent de `vent` (m/s), entière à partir de `plein` m/s.
fn derive(vent: [f32; 2], plein: f32) -> [f32; 2] {
    let v = vent[0].hypot(vent[1]);
    vent.map(|x| x / v.max(plein))
}

/// Bruits récents (phase Combat), par tick puis ordre des tirs.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct Bruits(pub Vec<Bruit>);

/// Note les bruits des tirs, des rotors, des moteurs et des explosions de ce tick, les projecteurs allumés et
/// les fumées (vus de loin, ils attirent de même) ; oublie ceux
/// qu'aucun zombie n'entendra plus.
#[allow(clippy::too_many_arguments)]
pub fn entendre(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    (horloge, meteo, lumieres): (Res<Horloge>, Res<Meteo>, Res<Lumieres>),
    mut tirs: MessageReader<crate::unites::TirEffectue>,
    mut rotors: MessageReader<crate::aeronefs::BruitRotor>,
    mut moteurs: MessageReader<crate::vehicules::BruitMoteur>,
    mut explosions: MessageReader<crate::explosions::Eclair>,
    mut fumees: MessageReader<crate::incendies::Fumee>,
    mut bruits: ResMut<Bruits>,
) {
    let t = tick.0;
    let duree = catalogue.zombies().iter().map(|z| u64::from(z.perception_errance)).max().unwrap_or(1).max(1);
    let fumee = catalogue.zombies().iter().map(|z| z.rayon_fumee).fold(0.0, f32::max);
    let vent_plein = catalogue.zombies().iter().map(|z| z.vent_fumee).fold(f32::INFINITY, f32::min);
    let ciel = Ciel::new(t, &horloge, &meteo);
    let b = &mut bruits.0;
    b.retain(|x| t - x.tick < duree);
    let sources = tirs
        .read()
        .map(|x| (x.de, x.bruit))
        .chain(rotors.read().map(|x| (x.de, x.portee)))
        .chain(moteurs.read().map(|x| (x.de, x.portee)))
        .chain(explosions.read().map(|x| (x.0.pos, x.0.charge.bruit)))
        .chain(lumieres.attirances(t))
        .map(|(de, portee)| Bruit::new(de, portee, t));
    let fumees = fumees.read().map(|x| {
        let portee = ciel.conditions(x.de.tile).distance(x.portee.unwrap_or(fumee), None);
        Bruit { derive: derive(ciel.meteo(x.de).vent_ms(), vent_plein), ..Bruit::new(x.de, portee, t) }
    });
    for x in sources.chain(fumees) {
        // Une rafale au même endroit : un seul bruit, le plus fort.
        let meme = |y: &&mut Bruit| y.tick == t && y.derive == x.derive && y.de.distance(x.de) < FUSION_BRUITS;
        match b.iter_mut().find(meme) {
            Some(y) => y.portee = y.portee.max(x.portee),
            None if x.portee > 0.0 => b.push(x),
            None => {}
        }
    }
}

/// Un zombie a mordu une unité (phase Combat).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Morsure {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Type du zombie qui a mordu : son délai de zombification.
    pub genre: IdZombie,
}

/// Une unité mordue est devenue zombie (phase Nettoyage).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Zombification {
    /// Où.
    pub pos: Pos,
    /// Type de zombie.
    pub genre: IdZombie,
}

/// Contacts des zombies : les plugins qui lisent les morsures se rangent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Contacts;

/// Un humain qu'un zombie peut voir : son numéro, où il est, à quelle hauteur (0 : au sol), et s'il est éclairé (A-11).
type Humain = (u32, Pos, f32, bool);

/// Ce qu'on lit d'une unité pour savoir d'où elle se voit.
type Visible = (&'static Unite, &'static Mobile, Option<&'static Postee>);

/// La tile `t` et celles qui sont à moins de `portee` m d'elle, de côté.
fn voisines(t: TileId, portee: f32) -> impl Iterator<Item = TileId> {
    let n = (portee / TILE_SIZE).ceil() as i32;
    (-n..=n).flat_map(move |dy| (-n..=n).map(move |dx| TileId { ix: t.ix + dx, iy: t.iy + dy }))
}

/// Un humain, et où il est depuis le centre d'une tile (m).
type VuDe = (Humain, [f32; 2]);

/// Les humains d'un tick, rangés par tile : une tile ne lit que les siens et ceux de ses voisines, au lieu de toute l'armée.
struct Presents(HashMap<TileId, Vec<Humain>>);

impl Presents {
    /// Humains au sol, postés en haut d'une tour (vus au-dessus de son centre), ou à bord d'un navire qu'on peut aborder
    /// (vus là où l'on y monte, une fois pour tous), dans ces tiles seulement : ailleurs, aucun zombie ne les cherche.
    fn dans(
        utiles: &HashSet<TileId>,
        unites: &Query<Visible>,
        abordables: &[Abordable],
        lumieres: &Lumieres,
    ) -> Presents {
        let vu = |numero: u32, pos: Pos, hauteur: f32| {
            let tile = pos.normalized().tile;
            utiles.contains(&tile).then(|| (tile, (numero, pos, hauteur, lumieres.eclaire(pos))))
        };
        // [`Presents::autour`] range par numéro ceux qu'il rend.
        let a_terre = parcourir(unites, |(u, m, p)| {
            let (pos, hauteur) = p.map_or((m.pos, 0.0), |p| (p.tour, p.hauteur));
            vu(u.numero, pos, hauteur)
        });
        let mut par_tile: HashMap<TileId, Vec<Humain>> = HashMap::default();
        let a_bord = abordables.iter().filter_map(|x| vu(x.numero, x.entree, 0.0));
        for (tile, x) in a_terre.into_iter().chain(a_bord) {
            par_tile.entry(tile).or_default().push(x);
        }
        Presents(par_tile)
    }

    /// Ceux qui sont dans la tile `t` ou à moins de `portee` m d'elle (de côté), par numéro.
    fn autour(&self, t: TileId, portee: f32) -> Vec<VuDe> {
        let centre = Pos { tile: t, local: [0.0; 2] };
        let bord = TILE_SIZE / 2.0 + portee;
        let vu = |&x: &Humain| {
            let v = centre.vector_to(x.1);
            (v[0].abs() < bord && v[1].abs() < bord).then_some((x, v))
        };
        let mut proches: Vec<VuDe> =
            voisines(t, portee).filter_map(|v| self.0.get(&v)).flatten().filter_map(vu).collect();
        proches.sort_unstable_by_key(|x| x.0.0);
        proches
    }
}

/// Terrains des tiles actives (ligne de vue d'une tile à l'autre).
fn grille(actives: &TilesActives, tiles: &Query<(&TileActive, &mut Zombies)>) -> Grille {
    Grille::active(actives, |e| tiles.get(e).ok().map(|(a, _)| a.terrain.clone()))
}

/// Un zombie en `moi` voit l'humain qui est en `p`, à `hauteur` m du sol : ni le relief ni le bâti ne le cachent. C'est la
/// ligne de vue de l'humain, prise dans l'autre sens : qui voit est vu.
fn voit(g: &Grille, moi: Pos, (p, hauteur): (Pos, f32)) -> bool {
    g.vue((p, hauteur), moi, PAS_VUE)
}

/// Perception, en parallèle par tile ; chaque zombie ne s'écrit que lui-même.
pub fn percevoir(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    (horloge, meteo, lumieres, voiles): (Res<Horloge>, Res<Meteo>, Res<Lumieres>, Res<Voiles>),
    actives: Res<TilesActives>,
    bruits: Res<Bruits>,
    (unites, embarcations, colonies): (Query<Visible>, Embarcations, Res<Colonies>),
    mut tiles: Query<(&TileActive, &mut Zombies)>,
) {
    let abordables = embarcations.abordables();
    if unites.is_empty() && abordables.is_empty() && bruits.0.is_empty() && colonies.est_vide() {
        tiles.iter_mut().for_each(|(_, mut z)| z.eveil = Eveil::default());
        return;
    }
    let g = grille(&actives, &tiles);
    let portee = catalogue.zombies().iter().map(|z| z.portee_vue).fold(0.0f32, f32::max);
    // Dans une tile vide, qui entre à ce tick veille : on n'y a cherché personne.
    let peuplees = peuplees(&mut tiles, |z| z.eveil = Eveil::PARTOUT);
    let presents = {
        let _m = crate::mesure!("percevoir:ranger");
        let utiles = peuplees.iter().flat_map(|(tile, _)| voisines(tile.id, portee)).collect();
        Presents::dans(&utiles, &unites, &abordables, &lumieres)
    };
    let t = tick.0;
    let ciel = Ciel::new(t, &horloge, &meteo);
    par_tile(peuplees, |tile, z| {
        let _m = crate::mesure!("percevoir:tile");
        let centre = Pos { tile: tile.id, local: [0.0; 2] };
        // Humains assez près de la tile pour être vus, et leur vecteur depuis le centre. Les colons sont
        // derrière la porte de leur logement, sans numéro : les unités passent avant.
        let mut proches = presents.autour(tile.id, portee);
        proches.extend(colonies.portes_autour(tile.id).filter_map(|(_, p)| {
            let v = centre.vector_to(p);
            (v[0].abs() < 500.0 + portee && v[1].abs() < 500.0 + portee)
                .then(|| ((u32::MAX, p, 0.0, lumieres.eclaire(p)), v))
        }));
        // Bruits qui atteignent la tile, et leur vecteur depuis le centre.
        let sons: Vec<(&Bruit, [f32; 2])> = bruits
            .0
            .iter()
            .filter_map(|x| {
                let (v, r) = (centre.vector_to(x.de), 500.0 + x.etendue());
                (v[0].abs() < r && v[1].abs() < r).then_some((x, v))
            })
            .collect();
        // Loin de tous, veille profonde : selon la vue de jour et par temps clair, celle qui porte le plus loin (A-11).
        let bati = tile.terrain.part_bati;
        let vue_de_base = catalogue.zombies().iter().map(|x| x.vue_en(bati)).fold(0.0f32, f32::max);
        z.eveil = Eveil::autour(proches.iter().map(|x| x.1), vue_de_base);
        if z.eveil.nul() && sons.is_empty() {
            return;
        }
        // Portée de la vue de chaque type dans cette tile : sa part de bâti (A-01), la nuit, la météo (A-11) ; dans le
        // noir, puis sur qui est éclairé. Sous la fumée d'un incendie, chaque maille a les siennes (A-06).
        let vue = ciel.conditions(tile.id);
        let portees = |c: Conditions| {
            [c, eclairees(c)].map(|c| -> Vec<f32> {
                catalogue.zombies().iter().map(|x| c.distance(x.vue_en(bati), Some(x.vue_de_nuit))).collect()
            })
        };
        let au_clair = portees(vue);
        let voile = voiles.tile(tile.id).map(|v| v.map(|fumee| portees(vue.enfumees(fumee))));
        // Rangés au premier zombie qui cherche quelqu'un des yeux.
        let arbre = OnceCell::new();
        let ranger = || Humains::new(proches.iter().map(|&((.., eclaire), v)| (v, eclaire)));
        let mut candidats: Vec<(f32, u32)> = Vec::new();
        for zombie in z.liste.iter_mut() {
            let tz = &catalogue.zombies()[zombie.genre.0 as usize];
            let periode =
                u64::from(if zombie.etat == Etat::Errance { tz.perception_errance } else { tz.perception_chasse });
            if !(u64::from(zombie.id) + t).is_multiple_of(periode.max(1)) {
                continue;
            }
            let moi = Pos { tile: tile.id, local: zombie.local };
            candidats.clear();
            if z.eveil.en(zombie.local) {
                let portees = voile.as_ref().map_or(&au_clair, |v| &v[maille(moi)]);
                // Cône en errance, sauf s'il le sent de près.
                let cone = (zombie.etat == Etat::Errance).then(|| Cone {
                    vers: [zombie.cap.cos(), zombie.cap.sin()],
                    cos: tz.cos_demi_cone,
                    odorat: tz.rayon_odorat,
                });
                let portees = [0, 1].map(|k: usize| portees[k][zombie.genre.0 as usize]);
                let regard = Regard { de: zombie.local, portees, cone };
                arbre.get_or_init(ranger).plus_proches(&regard, CANDIDATS, &mut candidats);
            }
            // Le plus proche que ni le relief ni le bâti ne cachent.
            let mut vus = candidats.iter().map(|&(_, rang)| proches[rang as usize].0);
            if let Some((_, p, ..)) = vus.find(|&(_, p, hauteur, _)| voit(&g, moi, (p, hauteur))) {
                zombie.etat = Etat::Chasse;
                z.en_quete = true;
                zombie.but = p;
                zombie.alerte = t;
                zombie.fin = t + u64::from(tz.memoire_proie);
                continue;
            }
            if zombie.etat == Etat::Chasse {
                continue;
            }
            // Le dernier bruit entendu (le plus récent, puis le dernier tir) l'attire.
            let entendu = sons.iter().rev().find(|(x, v)| x.porte([zombie.local[0] - v[0], zombie.local[1] - v[1]]));
            if let Some((x, _)) = entendu {
                zombie.etat = Etat::Attire;
                z.en_quete = true;
                zombie.but = x.de;
                zombie.fin = zombie.fin.max(t + u64::from(tz.duree_attirance));
            }
        }
    });
}

/// Un relayeur vu d'une tile : (position dans le repère de la tile, alerte, but, rayon de relais).
type Relayeur = ([f32; 2], u64, Pos, f32);

/// Relais de l'alerte, dans chaque tile, en parallèle : calculé sur l'état d'avant le relais,
/// puis appliqué (l'alerte la plus fraîche l'emporte). Un relayeur près du bord de sa tile
/// relaie aussi aux voisins de l'autre côté : la vague ne s'arrête pas à la frontière.
pub fn relayer(tick: Res<Tick>, catalogue: Res<Catalogue>, mut tiles: Query<(&TileActive, &mut Zombies)>) {
    let t = tick.0;
    let relayeur = |zombie: &Zombie| {
        if zombie.etat != Etat::Chasse || !(u64::from(zombie.id) + t).is_multiple_of(2) {
            return None;
        }
        let tz = &catalogue.zombies()[zombie.genre.0 as usize];
        let fraiche = t.saturating_sub(zombie.alerte) <= u64::from(tz.fraicheur_alerte);
        fraiche.then_some((zombie.local, zombie.alerte, zombie.but, tz.rayon_relais))
    };
    let nombre = |x: &(Peuplee, Vec<Relayeur>)| x.0.1.liste.len();
    let mut tiles: Vec<(Peuplee, Vec<Relayeur>)> =
        peuplees(&mut tiles, |_| ()).into_iter().map(|x| (x, Vec::new())).collect();
    // Où personne ne chasse, personne ne relaie.
    let a_lire = |x: &(Peuplee, Vec<Relayeur>)| if x.0.1.en_quete { nombre(x) } else { 0 };
    en_parallele(&mut tiles, SUR_PLACE, a_lire, |((_, z), siens)| {
        let quelqu_un = z.en_quete().next().is_some();
        z.en_quete = quelqu_un;
        siens.extend(z.en_quete().filter_map(relayeur));
    });
    // Relayeurs des bords, vus depuis chaque tile voisine qu'ils atteignent (tiles dans l'ordre).
    let mut bords: BTreeMap<TileId, Vec<Relayeur>> = BTreeMap::new();
    tiles.sort_unstable_by_key(|((tile, _), _)| tile.id);
    for ((tile, _), siens) in &tiles {
        for &([x, y], alerte, but, r) in siens {
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (-1, 1), (1, -1), (1, 1)] {
                // Dans le repère de la voisine, le relayeur est à 1 km de là.
                let ici = [x - 1000.0 * dx as f32, y - 1000.0 * dy as f32];
                if ici[0].abs() < 500.0 + r && ici[1].abs() < 500.0 + r {
                    let v = TileId { ix: tile.id.ix + dx, iy: tile.id.iy + dy };
                    bords.entry(v).or_default().push((ici, alerte, but, r));
                }
            }
        }
    }
    // Presque partout, personne ne relaie : rien à y faire.
    tiles.retain(|((tile, _), siens)| !siens.is_empty() || bords.contains_key(&tile.id));
    en_parallele(&mut tiles, SUR_PLACE, nombre, |((tile, z), internes)| {
        let externes = bords.get(&tile.id).map_or(&[][..], Vec::as_slice);
        // Index des zombies par case de 2 m : (case, rang), trié.
        let mut index: Vec<(u32, u32)> = z
            .liste
            .iter()
            .enumerate()
            .filter_map(|(r, zombie)| terrain::case(zombie.local).map(|k| (k as u32, r as u32)))
            .collect();
        index.sort_unstable();
        let g = GRID as i32;
        let demi = GRID as f32 * terrain::CASE / 2.0;
        // (rang du voisin, alerte, but)
        let mut relais: Vec<(u32, u64, Pos)> = Vec::new();
        for &(p, alerte, but, rayon) in internes.iter().chain(externes) {
            // Case (éventuellement hors de la tile) du relayeur, puis les cases à portée, dans la tile.
            let i0 = ((p[0] + demi) / terrain::CASE).floor() as i32;
            let j0 = ((p[1] + demi) / terrain::CASE).floor() as i32;
            let r = (rayon / terrain::CASE).ceil() as i32;
            let (i_min, i_max) = ((i0 - r).max(0), (i0 + r).min(g - 1));
            if i_min > i_max {
                continue;
            }
            for j in (j0 - r).max(0)..=(j0 + r).min(g - 1) {
                // Les cases d'une rangée se suivent dans l'index : une recherche pour toutes.
                let (premiere, derniere) = ((j * g + i_min) as u32, (j * g + i_max) as u32);
                let d = index.partition_point(|x| x.0 < premiere);
                for &(_, rang) in index[d..].iter().take_while(|x| x.0 <= derniere) {
                    let v = &z.liste[rang as usize];
                    let dx = [v.local[0] - p[0], v.local[1] - p[1]];
                    let proche = dx[0] * dx[0] + dx[1] * dx[1] < rayon * rayon;
                    if proche && v.alerte + ECART_RELAIS < alerte {
                        relais.push((rang, alerte, but));
                    }
                }
            }
        }
        z.en_quete |= !relais.is_empty();
        for (rang, alerte, but) in relais {
            let v = &mut z.liste[rang as usize];
            if v.alerte < alerte {
                let tz = &catalogue.zombies()[v.genre.0 as usize];
                (v.etat, v.alerte, v.but, v.fin) = (Etat::Chasse, alerte, but, t + u64::from(tz.memoire_proie));
            }
        }
    });
}

/// Direction (unitaire ; nulle : il attend) du but d'un zombie en chasse, et sa distance (m). Rend `None` quand il retourne à
/// l'errance.
pub(super) fn vers_le_but(z: &mut Zombie, tz: &TypeZombie, tile: TileId, tick: u64) -> Option<([f32; 2], f32)> {
    if tick > z.fin {
        z.etat = Etat::Errance;
        return None;
    }
    let v = Pos { tile, local: z.local }.vector_to(z.but);
    let d = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if d < BUT_ATTEINT {
        // Arrivé sans avoir revu la proie : il ne sait plus où aller.
        if tick.saturating_sub(z.alerte) > u64::from(tz.fraicheur_alerte) {
            z.etat = Etat::Errance;
            return None;
        }
        return Some(([0.0; 2], d));
    }
    Some(([v[0] / d, v[1] / d], d))
}

/// Types des zombies à portée de morsure d'une proie qui tient dans `rayon` m autour de `centre` ; `distance` : d'un point
/// à elle. Sa tile d'abord, puis les voisines.
fn au_contact<'a>(
    (catalogue, actives, tiles): (&'a Catalogue, &'a TilesActives, &'a Query<&Zombies>),
    (centre, rayon): (Pos, f32),
    distance: impl Fn(Pos) -> f32 + 'a,
) -> impl Iterator<Item = IdZombie> + 'a {
    let portee = rayon + catalogue.zombies().iter().map(|z| z.rayon_contact).fold(0.0f32, f32::max);
    let mut voisines = vec![centre.tile];
    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (-1, 1), (1, -1), (1, 1)] {
        let t = TileId { ix: centre.tile.ix + dx, iy: centre.tile.iy + dy };
        let c = Pos { tile: t, local: [0.0; 2] }.vector_to(centre);
        if c[0].abs() < 500.0 + portee && c[1].abs() < 500.0 + portee {
            voisines.push(t);
        }
    }
    let peuplees = voisines.into_iter().filter_map(move |t| Some((t, tiles.get(*actives.0.get(&t)?).ok()?)));
    peuplees.flat_map(|(tile, z)| z.liste.iter().map(move |z| (Pos { tile, local: z.local }, z.genre))).filter_map(
        move |(p, genre)| (distance(p) < catalogue.zombies()[usize::from(genre.0)].rayon_contact).then_some(genre),
    )
}

/// Aucun zombie de la tile n'est à moins de `portee` m de `local`, d'après les cases qu'ils occupent. Au bord, il peut en
/// venir de la voisine : on ne sait pas.
fn personne_autour(z: &Zombies, local: [f32; 2], portee: f32) -> bool {
    let case = |x: f32| (x + TILE_SIZE / 2.0) / terrain::CASE;
    let ([i0, j0], [i1, j1]) = (local.map(|x| case(x - portee)), local.map(|x| case(x + portee)));
    if i0 < 0.0 || j0 < 0.0 || i1 >= GRID as f32 || j1 >= GRID as f32 {
        return false;
    }
    (j0 as usize..=j1 as usize)
        .all(|j| z.occupation[j * GRID + i0 as usize..=j * GRID + i1 as usize].iter().all(|&n| n == 0))
}

/// Contacts, dans l'ordre des numéros : pour chaque unité à pied, le premier zombie à portée de morsure ; une fois par
/// seconde, pour chaque véhicule ouvert, puis chaque navire qu'on peut aborder (G-02), tous ceux qui sont contre (SYSTEMES.md) :
/// aux unités de voir s'il roule, et qui est mordu à bord.
pub fn contacts(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    actives: Res<TilesActives>,
    (unites, embarcations): (Query<(&Unite, &Mobile), AuSol>, Embarcations),
    tiles: Query<&Zombies>,
    mut morsures: MessageWriter<Morsure>,
) {
    let seconde = tick.0.is_multiple_of(super::batiments::PERIODE);
    let monde = (&*catalogue, &*actives, &tiles);
    let portee = catalogue.zombies().iter().map(|z| z.rayon_contact).fold(0.0f32, f32::max);
    let tranquille = |p: Pos, rayon: f32| {
        let z = actives.0.get(&p.tile).and_then(|&e| tiles.get(e).ok());
        z.is_some_and(|z| personne_autour(z, p.local, rayon + portee))
    };
    // Les humains entrés dans un bâtiment ne sont pas mordus devant la porte : les zombies y
    // entrent ([`super::batiments`]) ; ceux d'une tour de guet non plus, tant qu'elle tient.
    let exposee = |(u, m): &(&Unite, &Mobile)| {
        let v = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref());
        v.is_none_or(|v| seconde && v.ouvert.is_some()) && !tranquille(m.pos, v.map_or(0.0, |v| v.longueur))
    };
    let mut liste: Vec<(&Unite, &Mobile)> = parcourir(&unites, |x| exposee(&x).then_some(x));
    liste.sort_unstable_by_key(|x| x.0.numero);
    for (u, m) in liste {
        let morsure = |genre| Morsure { unite: u.numero, genre };
        let Some(v) = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref()) else {
            morsures.write_batch(au_contact(monde, (m.pos, 0.0), |p| p.distance(m.pos)).next().map(morsure));
            continue;
        };
        let cap = beta1_common::protocol::cap_octet(m.cap);
        let caisse = Emprise::new(m.pos, cap, v.longueur, v.largeur);
        morsures.write_batch(au_contact(monde, (m.pos, v.longueur), |p| caisse.distance(p)).map(morsure));
    }
    if seconde {
        for Abordable { numero, prise, .. } in embarcations.abordables() {
            let contre = au_contact(monde, (prise.centre, prise.demi[0] + prise.demi[1]), |p| prise.distance(p));
            morsures.write_batch(contre.map(|genre| Morsure { unite: numero, genre }));
        }
    }
}

/// Les humains zombifiés, unités puis colons, se relèvent, en chasse, là où ils sont tombés.
pub fn relever(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    (mut unites, mut colons): (MessageReader<Zombification>, MessageReader<ColonZombifie>),
    mut prochain: ResMut<ProchainZombie>,
    mut tiles: Query<(&TileActive, &mut Zombies)>,
) {
    let colons = colons.read().map(|x| Zombification { pos: x.pos, genre: x.genre });
    for z in unites.read().copied().chain(colons) {
        let Some((_, mut zs)) = actives.0.get(&z.pos.tile).and_then(|&e| tiles.get_mut(e).ok()) else { continue };
        let Some(k) = terrain::case(z.pos.local) else { continue };
        let tz = &catalogue.zombies()[z.genre.0 as usize];
        let id = prochain.0;
        prochain.0 = prochain.0.wrapping_add(1);
        zs.occupation[k] = zs.occupation[k].saturating_add(1);
        let mut nouveau = Zombie::new(id, z.genre, z.pos.local, 0.0);
        (nouveau.etat, nouveau.but, nouveau.alerte, nouveau.fin) =
            (Etat::Chasse, z.pos, tick.0, tick.0 + u64::from(tz.memoire_proie));
        zs.ajouter(nouveau);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::tiles::terrain::{P_PIETON, P_ZOMBIE, Terrain};

    /// L'indicateur d'une tile ne cache jamais qui n'erre pas : ni un nouveau venu, ni celui d'un instantané.
    #[test]
    fn qui_n_erre_pas_se_retrouve_toujours() {
        let zombie = |id, etat| Zombie { etat, ..Zombie::new(id, IdZombie(0), [0.0; 2], 0.0) };
        let en_quete = |z: &Zombies| z.en_quete().map(|x| x.id).collect::<Vec<_>>();
        let mut z = Zombies::repris(vec![zombie(1, Etat::Errance), zombie(2, Etat::Chasse)], 0, None);
        assert_eq!(en_quete(&z), [2]);
        z.liste.pop();
        z.en_quete = false;
        z.ajouter(zombie(3, Etat::Errance));
        assert!(en_quete(&z).is_empty() && !z.en_quete);
        z.ajouter(zombie(4, Etat::Chasse));
        z.ajouter(zombie(5, Etat::Attire));
        assert_eq!(en_quete(&z), [4, 5]);
    }

    #[test]
    fn le_vent_porte_la_fumee() {
        let de = Pos { tile: TileId { ix: 0, iy: 0 }, local: [0.0; 2] };
        let fumee = |vent| Bruit { derive: derive(vent, 12.0), ..Bruit::new(de, 1000.0, 0) };
        let calme = fumee([0.0, 0.0]);
        assert_eq!(calme, Bruit::new(de, 1000.0, 0), "sans vent, un bruit");
        assert!(calme.porte([-999.0, 0.0]) && !calme.porte([0.0, 1001.0]));
        // Vent d'ouest à la moitié du plein : une fois et demie à l'est, la moitié à l'ouest.
        let brise = fumee([6.0, 0.0]);
        assert!(brise.porte([1499.0, 0.0]) && !brise.porte([1501.0, 0.0]));
        assert!(brise.porte([-499.0, 0.0]) && !brise.porte([-501.0, 0.0]));
        assert!(brise.porte([0.0, 999.0]) && !brise.porte([0.0, 1001.0]), "en travers, comme sans vent");
        // Au-delà du plein, le vent n'ajoute plus rien.
        let tempete = fumee([0.0, -40.0]);
        assert_eq!(tempete.etendue(), 2000.0);
        assert!(tempete.porte([0.0, -1999.0]) && !tempete.porte([0.0, 1.0]));
        assert_eq!(derive([5.0, 5.0], f32::INFINITY), [0.0; 2], "sans type de zombie");
    }

    #[test]
    fn part_de_tile_a_portee() {
        let b = Bruit::new(Pos { tile: TileId { ix: 10, iy: 10 }, local: [0.0; 2] }, 2000.0, 0);
        let a = |dx| b.couverture(TileId { ix: 10 + dx, iy: 10 });
        assert_eq!((a(0), a(1), a(3)), (1.0, 1.0, 0.0));
        assert!((0.4..0.6).contains(&a(2)), "{}", a(2));
        assert_eq!(a(-2), a(2));
    }

    #[test]
    fn le_bati_coupe_la_vue() {
        let t = TileId { ix: 146, iy: 6837 };
        let mut te = Terrain::mer(t);
        for j in 0..GRID {
            for i in 0..GRID {
                te.passage[j * GRID + i] = if i == 250 && j > 200 { terrain::P_BATI } else { P_PIETON | P_ZOMBIE };
            }
        }
        let g = Grille::new([(t, Arc::new(te))].into_iter().collect());
        let p = |x: f32, y: f32| Pos { tile: t, local: [x, y] };
        // Mur nord-sud en x ≈ 1, au nord de y ≈ -99.
        assert!(!voit(&g, p(-50.0, 100.0), (p(50.0, 100.0), 0.0)));
        assert!(voit(&g, p(-50.0, -200.0), (p(50.0, -200.0), 0.0)));
        assert!(voit(&g, p(-50.0, 100.0), (p(-10.0, 300.0), 0.0)));
    }
}

/// Retire les zombies abattus, dans l'ordre des messages ; abattus comptés.
pub fn abattre(
    actives: Res<TilesActives>,
    mut lus: MessageReader<crate::unites::combat::Abattu>,
    mut tiles: Query<&mut Zombies>,
    mut compte: ResMut<Abattus>,
    mut tombes: MessageWriter<crate::corps::Tombe>,
) {
    for a in lus.read() {
        let Some(mut z) = actives.0.get(&a.tile).and_then(|&e| tiles.get_mut(e).ok()) else { continue };
        let Some(rang) = z.liste.iter().position(|x| x.id == a.zombie) else { continue };
        let zombie = z.liste.remove(rang);
        if let Some(k) = terrain::case(zombie.local) {
            z.occupation[k] = z.occupation[k].saturating_sub(1);
        }
        tombes.write(crate::corps::Tombe { pos: Pos { tile: a.tile, local: zombie.local }, nombre: 1 });
        compte.0 += 1;
    }
}

/// Zombies abattus depuis le démarrage.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Abattus(pub u64);
