//! Tir des unités (D-02, P-25, P-26).
//!
//! L'unité choisit seule sa cible, sans micro-management : parmi les six
//! zombies les plus proches à portée (un zombie qui erre seulement de près,
//! pour ne pas réveiller la horde), le premier que le bâti ne cache pas. Elle
//! tire en rafales, avec pauses, chargeur et rechargement de son arme ; au
//! premier contact après un silence, un temps de réaction. Chaque coup abat
//! le zombie avec une probabilité qui baisse avec la distance, moindre en
//! mouvement. Le hasard est un hachage de (graine, unité, arme, tick, coup) : le
//! résultat ne dépend ni des threads ni de l'ordre d'itération.
//!
//! Un coup qui abat écrit [`Abattu`] ; le plugin des zombies retire le zombie
//! (il est seul à écrire leurs listes).
//!
//! **Armes de bord** : une unité a jusqu'à quatre armes, chacune avec son état
//! ([`EtatArme`]) et ses munitions, qui tirent chacune pour leur compte. Une arme
//! en tourelle (canon, coaxiale) ne tire que dans l'axe de la tourelle, à
//! [`TOLERANCE_TOURELLE`] près ; la tourelle tourne vers la cible de la première
//! arme en tourelle qui en cherche une, à la vitesse du véhicule, comme une boucle
//! d'asservissement. Un tourelleau ou une arme individuelle tire tout autour.
//!
//! **Obus explosifs** (`rayon_effet` > 0) : l'obus éclate au point d'impact (sur la
//! cible s'il touche, à côté sinon) et tue chaque zombie du rayon avec une
//! probabilité qui baisse de 1 au centre à 0 au bord. Sécurité de tir : pas de
//! cible à moins de deux rayons d'un fantassin ami, ni d'un rayon et demi du tireur.
//!
//! **Tir sur un groupe** (`groupe_min` > 1 : lance-roquettes, missile antichar) : l'arme ne
//! tire que sur une cible qui a au moins ce nombre de zombies dans le rayon d'effet de sa
//! munition ; un zombie seul ne vaut pas une roquette.
//!
//! **Munitions incendiaires** (lance-flammes, grenade incendiaire) : au lieu d'abattre, le coup
//! enflamme le zombie touché, ou ceux du rayon d'effet ([`Enflamme`] : le plugin des zombies le
//! met en feu ; il avance encore, propage l'incendie, puis meurt), et allume la végétation au
//! point d'impact ([`crate::incendies::Allumage`]). Elle ne vise pas un zombie déjà en feu.
//!
//! **Tir indirect** (artillerie, mission de feu, D-02) : une arme à tir indirect ne
//! cherche pas de cible ; sur ordre ([`super::Ordre::MissionDeFeu`]), l'unité se met en
//! batterie là où elle est, puis tire à sa cadence ses coups dans le disque désigné, au
//! hasard. Chaque obus part comme une bombe ([`crate::frappes::Largage`], balistique) : son
//! tick et son point d'impact sont fixés au départ du coup. Le départ fait son bruit, à la
//! pièce ; l'impact le sien, comme une explosion.
//!
//! **Armes de bord d'un aéronef** (mitrailleuses de sabord du NH90) : elles tirent comme
//! celles d'une unité, en vol comme posé, sans ordre. Chacune a son secteur, fixe par rapport
//! au nez : un hélicoptère en patrouille tire du bord qu'il présente. En vol, la distance
//! compte la hauteur, le bâti ne cache rien, et l'arme tire aussi de loin sur les zombies qui
//! errent : le rotor les a déjà réveillés.
//!
//! **Réapprovisionnement** (D-05) : une fois par seconde, une unité armée à l'arrêt
//! demande aux dépôts les munitions qui manquent à chaque arme pour refaire sa
//! dotation, au plus [`REAPPRO`] de la dotation par seconde ; un dépôt à portée, ou
//! un véhicule logistique à l'arrêt près d'elle, la sert ([`crate::logistique`]).

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::PhaseVol;
use beta1_common::rng::{hash3, uniform};

use super::{Intention, Mobile, Unite};
use crate::aeronefs::{Aeronef, Vol};
use crate::app::{ScenarioEnCours, Tick};
use crate::catalogue::{Catalogue, IdArme, MAX_MUNITIONS_ARME, TypeArme};
use crate::routes::grille::Grille;
use crate::tiles::terrain::P_BATI;
use crate::tiles::{TileActive, TilesActives};
use crate::zombies::{DT, Etat, Zombies};

/// Zombies candidats au plus, les plus proches, pour la ligne de vue.
const CANDIDATS: usize = 6;
/// Coups au plus par tick et par arme.
const COUPS_PAR_TICK: u32 = 4;
/// Silence après lequel le contact suivant demande un temps de réaction (ticks).
const SILENCE: u64 = 80;
/// Pas d'échantillonnage de la ligne de vue (m).
const PAS_VUE: f32 = 1.5;
/// Écart d'angle (rad) en deçà duquel une arme en tourelle est pointée : 3°.
pub const TOLERANCE_TOURELLE: f32 = 0.052;
/// Sécurité de tir d'un obus : distance aux fantassins amis, en rayons d'effet.
const SECURITE_AMIS: f32 = 2.0;
/// Sécurité de tir d'un obus : distance au tireur, en rayons d'effet.
const SECURITE_TIREUR: f32 = 1.5;
/// Part de la dotation refaite au plus par seconde au réapprovisionnement : 10 s pour une dotation.
pub const REAPPRO: f32 = 0.1;
/// Période du réapprovisionnement (ticks) : 1 s.
const PERIODE_REAPPRO: u64 = 20;
/// Sous cette vitesse lissée, une unité est à l'arrêt (m/s).
const ARRET: f32 = 0.2;
/// Hauteur au-dessus de laquelle un aéronef tire par-dessus le bâti (m).
const AU_DESSUS: f32 = 30.0;
/// Coups au plus par seconde et par occupant, au combat à l'intérieur d'un bâtiment.
const COUPS_DEDANS: u32 = 5;
/// Distance de tir à l'intérieur d'un bâtiment (m) : à bout portant.
const DISTANCE_DEDANS: f32 = 3.0;

/// État du tir d'une unité armée : une entrée par arme de son type, dans l'ordre du
/// catalogue, et le cap de sa tourelle (rad, repère de la carte) si elle en a une.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct Feu {
    /// Armes.
    pub armes: Vec<EtatArme>,
    /// Cap de la tourelle (rad).
    pub tourelle: f32,
}

impl Feu {
    /// Armes approvisionnées de leurs dotations ; tourelle dans l'axe `cap`.
    pub fn new(dotations: impl IntoIterator<Item = [u32; MAX_MUNITIONS_ARME]>, cap: f32) -> Feu {
        Feu { armes: dotations.into_iter().map(EtatArme::new).collect(), tourelle: cap }
    }
    /// Coups tirés depuis le déploiement, toutes armes.
    pub fn total(&self) -> u64 {
        self.armes.iter().map(|a| a.total).sum()
    }
    /// Munitions portées, toutes armes.
    pub fn munitions(&self) -> u64 {
        self.armes.iter().map(|a| u64::from(a.restant())).sum()
    }
    /// Tick du dernier coup ou contact, toutes armes.
    pub fn dernier(&self) -> u64 {
        self.armes.iter().map(|a| a.dernier).max().unwrap_or(0)
    }
}

/// État du tir d'une arme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EtatArme {
    /// Secondes avant le prochain coup possible (≤ 0 : prêt).
    pub attente: f32,
    /// Coups restants de la rafale en cours.
    pub rafale: u16,
    /// Coups tirés depuis le dernier rechargement.
    pub tires: u16,
    /// Munitions portées, par munition de l'arme (dans son ordre).
    pub munitions: [u32; MAX_MUNITIONS_ARME],
    /// Cible de la rafale en cours : (tile, identifiant du zombie).
    pub cible: Option<(TileId, u32)>,
    /// Tick du dernier coup, ou du dernier contact.
    pub dernier: u64,
    /// Coups tirés depuis le déploiement.
    pub total: u64,
}

impl EtatArme {
    /// Arme approvisionnée de `munitions` coups, par munition.
    pub fn new(munitions: [u32; MAX_MUNITIONS_ARME]) -> EtatArme {
        EtatArme { attente: 0.0, rafale: 0, tires: 0, munitions, cible: None, dernier: 0, total: 0 }
    }
    /// Coups portés, toutes munitions.
    pub fn restant(&self) -> u32 {
        self.munitions.iter().sum()
    }
    /// Munition qu'elle tire : la première de l'ordre de préférence qu'elle a.
    pub fn chargee(&self) -> Option<usize> {
        self.munitions.iter().position(|&m| m > 0)
    }
}

/// Un coup a abattu un zombie (phase Combat).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Abattu {
    /// Tile du zombie.
    pub tile: TileId,
    /// Identifiant du zombie.
    pub zombie: u32,
    /// Numéro du tireur (son expérience, A-18).
    pub tireur: u32,
}

/// Un coup incendiaire a enflammé un zombie (phase Combat) : le plugin des zombies le met en feu.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enflamme {
    /// Tile du zombie.
    pub tile: TileId,
    /// Identifiant du zombie.
    pub zombie: u32,
    /// Numéro du tireur.
    pub tireur: u32,
}

/// Un coup tiré (phase Combat) : pour les clients, et le bruit qui attire les zombies.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct TirEffectue {
    /// Tireur.
    pub de: Pos,
    /// Portée du bruit (m).
    pub bruit: f32,
    /// Point visé (point d'impact d'un obus).
    pub vers: Pos,
    /// Le coup a abattu au moins un zombie.
    pub abat: bool,
    /// Arme.
    pub arme: IdArme,
    /// Munition tirée (indice dans les munitions de l'arme).
    pub munition: u8,
    /// Hauteur du tireur au-dessus du sol (m) : un aéronef en vol ; 0 pour une unité.
    pub hauteur: f32,
}

/// Tirs des unités : le plugin des zombies retire les abattus après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tirs;

/// Aléa uniforme dans [a, b[ pour l'unité `numero`, au tick `t`, tirage `sel`.
fn entre(graine: u64, numero: u32, t: u64, sel: u64, [a, b]: [f32; 2]) -> f32 {
    a + (b - a) * uniform(hash3(graine ^ sel.rotate_left(40), u64::from(numero), t))
}

fn vue_libre(g: &Grille, a: Pos, b: Pos) -> bool {
    g.ligne_libre(a, b, PAS_VUE, P_BATI)
}

/// Écart d'angle de `a` à `b`, dans ]-π, π].
fn ecart_angle(a: f32, b: f32) -> f32 {
    let d = (b - a).rem_euclid(std::f32::consts::TAU);
    if d > std::f32::consts::PI { d - std::f32::consts::TAU } else { d }
}

/// Cap de `de` vers `vers` (rad).
fn cap_vers(de: Pos, vers: Pos) -> f32 {
    let v = de.vector_to(vers);
    v[1].atan2(v[0])
}

/// Pas des points allumés dans le rayon d'un coup incendiaire (m) : une case de feu.
const PAS_FEU: f32 = 2.0;

/// Un zombie trouvé par [`IndexZombies::autour`].
#[derive(Debug, Clone, Copy)]
struct Proche {
    /// Distance (m).
    d: f32,
    tile: TileId,
    id: u32,
    pos: Pos,
    /// Il erre.
    errance: bool,
    /// Il est en feu.
    en_feu: bool,
}

/// Côté d'une case de l'index des zombies (m).
const CASE_INDEX: f32 = 50.0;
/// Cases de l'index par côté de tile.
const CASES_INDEX: usize = (1000.0 / CASE_INDEX) as usize;

/// Zombies des tiles actives rangés par cases de 50 m, construit tile par tile
/// à la première recherche qui la touche, pour ce tick : une recherche ne lit
/// que les cases à portée, au lieu de tous les zombies des tiles voisines
/// (comme un index de base de données plutôt qu'un parcours de table).
#[derive(Default)]
struct IndexZombies {
    /// Par tile : rangs dans la liste des zombies, par case (j × 20 + i).
    tiles: std::collections::HashMap<TileId, Vec<Vec<u32>>>,
}

impl IndexZombies {
    fn cases(&mut self, t: TileId, z: &Zombies) -> &Vec<Vec<u32>> {
        self.tiles.entry(t).or_insert_with(|| {
            let mut cases = vec![Vec::new(); CASES_INDEX * CASES_INDEX];
            for (rang, zombie) in z.liste.iter().enumerate() {
                let c = |v: f32| (((v + 500.0) / CASE_INDEX) as usize).min(CASES_INDEX - 1);
                cases[c(zombie.local[1]) * CASES_INDEX + c(zombie.local[0])].push(rang as u32);
            }
            cases
        })
    }

    /// Zombies à moins de `rayon` de `p`.
    fn autour(&mut self, p: Pos, rayon: f32, actives: &TilesActives, zombies: &Query<&Zombies>) -> Vec<Proche> {
        let n = (rayon / 1000.0).ceil() as i32 + 1;
        let mut v = Vec::new();
        for dx in -n..=n {
            for dy in -n..=n {
                let t = TileId { ix: p.tile.ix + dx, iy: p.tile.iy + dy };
                let Some(z) = actives.0.get(&t).and_then(|&e| zombies.get(e).ok()) else { continue };
                // Point dans le repère de la tile : cases qui touchent le carré du rayon.
                let c = Pos { tile: t, local: [0.0; 2] }.vector_to(p);
                if c[0].abs() > 500.0 + rayon || c[1].abs() > 500.0 + rayon {
                    continue;
                }
                let borne =
                    |v: f32| (((v + 500.0) / CASE_INDEX).floor() as i32).clamp(0, CASES_INDEX as i32 - 1) as usize;
                let (i0, i1) = (borne(c[0] - rayon), borne(c[0] + rayon));
                let (j0, j1) = (borne(c[1] - rayon), borne(c[1] + rayon));
                let cases = self.cases(t, z);
                for j in j0..=j1 {
                    for i in i0..=i1 {
                        for &rang in &cases[j * CASES_INDEX + i] {
                            let zombie = &z.liste[rang as usize];
                            let q = Pos { tile: t, local: zombie.local };
                            let d = p.distance(q);
                            if d < rayon {
                                v.push(Proche {
                                    d,
                                    tile: t,
                                    id: zombie.id,
                                    pos: q,
                                    errance: zombie.etat == Etat::Errance,
                                    en_feu: zombie.brule > 0,
                                });
                            }
                        }
                    }
                }
            }
        }
        v
    }
}

/// Un obus peut-il viser `q` sans danger pour les fantassins amis ni le tireur en `p` ?
fn sans_danger(r: f32, p: Pos, q: Pos, amis: &[Pos]) -> bool {
    r <= 0.0 || (p.distance(q) >= SECURITE_TIREUR * r && amis.iter().all(|a| a.distance(q) >= SECURITE_AMIS * r))
}

/// Ce que partagent les recherches de cible d'un tick.
struct Monde<'a, 'w, 's, 'z> {
    actives: &'a TilesActives,
    zombies: &'a Query<'w, 's, &'z Zombies>,
    grille: &'a Grille,
    abattus: &'a [(TileId, u32)],
    /// Fantassins amis (pas les véhicules, que les éclats ne percent pas).
    amis: &'a [Pos],
    /// Rayon d'effet de la munition chargée (m).
    rayon: f32,
    /// La munition chargée est incendiaire : elle ne vise ni un zombie en feu ni un enflammé de ce tick.
    incendiaire: bool,
    /// Zombies enflammés à ce tick.
    enflammes: &'a [(TileId, u32)],
    /// Hauteur du tireur (m) : au-dessus de [`AU_DESSUS`], il tire par-dessus le bâti.
    hauteur: f32,
    /// Secteur de l'arme : milieu (rad, repère de la carte) et demi-ouverture ; `None` : partout.
    secteur: Option<(f32, f32)>,
}

impl Monde<'_, '_, '_, '_> {
    /// Distance du tireur à un point du sol à `d` m de lui à l'horizontale.
    fn distance(&self, d: f32) -> f32 {
        if self.hauteur > 0.0 { d.hypot(self.hauteur) } else { d }
    }
    /// Il le voit : rien du bâti entre eux, ou il tire d'assez haut.
    fn voit(&self, p: Pos, q: Pos) -> bool {
        self.hauteur > AU_DESSUS || vue_libre(self.grille, p, q)
    }
    /// Dans le secteur de l'arme.
    fn dans_le_secteur(&self, p: Pos, q: Pos) -> bool {
        self.secteur.is_none_or(|(axe, demi)| ecart_angle(axe, cap_vers(p, q)).abs() <= demi)
    }
}

/// Cible pour une unité en `p` : (tile, identifiant, position, distance).
fn chercher(p: Pos, arme: &TypeArme, m: &Monde, index: &mut IndexZombies) -> Option<(TileId, u32, Pos, f32)> {
    let mut cand: Vec<(f32, TileId, u32, Pos)> = index
        .autour(p, arme.portee, m.actives, m.zombies)
        .into_iter()
        .map(|z| Proche { d: m.distance(z.d), ..z })
        .filter(|z| {
            let lim = if z.errance && m.hauteur <= 0.0 { arme.portee_errants } else { arme.portee };
            z.d < lim
                && m.dans_le_secteur(p, z.pos)
                && !m.abattus.contains(&(z.tile, z.id))
                && !(m.incendiaire && (z.en_feu || m.enflammes.contains(&(z.tile, z.id))))
                && sans_danger(m.rayon, p, z.pos, m.amis)
        })
        .map(|z| (z.d, z.tile, z.id, z.pos))
        .collect();
    let ordre = |a: &(f32, TileId, u32, Pos), b: &(f32, TileId, u32, Pos)| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2));
    if cand.len() > CANDIDATS {
        cand.select_nth_unstable_by(CANDIDATS - 1, ordre);
        cand.truncate(CANDIDATS);
    }
    cand.sort_by(ordre);
    // Tir sur un groupe : assez de zombies dans le rayon d'effet autour de la cible.
    let groupe = arme.groupe_min > 1 && m.rayon > 0.0;
    for (d, t, id, q) in cand {
        if !m.voit(p, q) {
            continue;
        }
        if groupe {
            let n = index
                .autour(q, m.rayon, m.actives, m.zombies)
                .iter()
                .filter(|z| !m.abattus.contains(&(z.tile, z.id)))
                .count();
            if n < usize::from(arme.groupe_min) {
                continue;
            }
        }
        return Some((t, id, q, d));
    }
    None
}

/// Points où un coup incendiaire allume la végétation : le point d'impact, et ceux d'une grille
/// de [`PAS_FEU`] dans son rayon d'effet.
fn points_feu(impact: Pos, rayon: f32) -> Vec<Pos> {
    let n = (rayon / PAS_FEU).floor() as i32;
    let mut v = Vec::new();
    for j in -n..=n {
        for i in -n..=n {
            let o = [i as f32 * PAS_FEU, j as f32 * PAS_FEU];
            if o[0].hypot(o[1]) <= rayon {
                v.push(impact.offset(o));
            }
        }
    }
    v
}

/// Position de la cible de la rafale en cours, si elle est encore là, à portée et visible.
fn suivre(p: Pos, cible: (TileId, u32), arme: &TypeArme, m: &Monde) -> Option<(TileId, u32, Pos, f32)> {
    let (t, id) = cible;
    let z = m.actives.0.get(&t).and_then(|&e| m.zombies.get(e).ok())?;
    let q = Pos { tile: t, local: z.liste.iter().find(|z| z.id == id)?.local };
    let d = m.distance(p.distance(q));
    let bonne = d < arme.portee && m.dans_le_secteur(p, q) && m.voit(p, q) && sans_danger(m.rayon, p, q, m.amis);
    bonne.then_some((t, id, q, d))
}

/// Ce qui tire : une unité, ou un aéronef armé.
struct Tireur<'a> {
    numero: u32,
    pos: Pos,
    /// Hauteur au-dessus du sol (m).
    hauteur: f32,
    en_mouvement: bool,
    /// Multiplie sa chance de toucher.
    precision: f32,
    vitesse_tourelle: f32,
    /// Ses armes : dotation, et secteur (milieu dans le repère de la carte, demi-ouverture).
    armes: Vec<(crate::catalogue::Dotation, Option<(f32, f32)>)>,
    feu: Mut<'a, Feu>,
}

/// Tirs de ce tick, unités et aéronefs armés par numéro croissant, armes dans l'ordre du
/// catalogue.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn tirer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    actives: Res<TilesActives>,
    terrains: Query<&TileActive>,
    zombies: Query<&Zombies>,
    mut unites: Query<(&Unite, &Mobile, &Intention, &mut Feu, Option<&crate::sante::Sante>), Without<Aeronef>>,
    mut aeronefs: Query<(&Aeronef, &Vol, &mut Feu), Without<Unite>>,
    toutes: Query<(&Unite, &Mobile)>,
    mut abattus_ecrits: MessageWriter<Abattu>,
    mut tirs: MessageWriter<TirEffectue>,
    (mut enflammes_ecrits, mut allumages): (MessageWriter<Enflamme>, MessageWriter<crate::incendies::Allumage>),
) {
    let t = tick.0;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    // Fantassins amis, armés ou non : la sécurité de tir des obus.
    let amis: Vec<Pos> = toutes
        .iter()
        .filter(|(u, _)| catalogue.unite(u.genre).is_some_and(|ty| ty.vehicule.is_none()))
        .map(|(_, m)| m.pos)
        .collect();
    // Inapte ou en débandade : il ne tire pas (A-18) ; sinon, sa précision (expérience, chef,
    // blessure, maladie) multiplie sa chance de toucher.
    let au_sol = unites.iter_mut().filter(|(.., sante)| sante.is_none_or(|s| s.peut_tirer())).filter_map(
        |(u, m, intention, feu, sante)| {
            let ty = catalogue.unite(u.genre)?;
            Some(Tireur {
                numero: u.numero,
                pos: m.pos,
                hauteur: 0.0,
                en_mouvement: intention.vitesse != [0.0; 2],
                precision: sante.map_or(1.0, |s| s.precision),
                vitesse_tourelle: ty.vehicule.as_ref().map_or(0.0, |v| v.vitesse_tourelle),
                armes: ty.armes.iter().map(|d| (*d, None)).collect(),
                feu,
            })
        },
    );
    let mut liste: Vec<Tireur> = au_sol.collect();
    liste.extend(aeronefs.iter_mut().filter_map(|(a, v, feu)| {
        let ty = catalogue.aeronef(a.genre)?;
        Some(Tireur {
            numero: a.numero,
            pos: v.pos,
            hauteur: v.hauteur,
            en_mouvement: v.vitesse != [0.0; 2],
            precision: 1.0,
            vitesse_tourelle: 0.0,
            armes: ty.armes.iter().map(|x| (x.dotation, Some((v.cap + x.axe, x.ouverture)))).collect(),
            feu,
        })
    }));
    liste.sort_unstable_by_key(|t| t.numero);
    let mut grille: Option<Grille> = None;
    let mut index = IndexZombies::default();
    let mut abattus: Vec<(TileId, u32)> = Vec::new();
    let mut enflammes: Vec<(TileId, u32)> = Vec::new();
    for Tireur { numero, pos, hauteur, en_mouvement, precision, vitesse_tourelle, armes, feu } in liste {
        let mut f = feu.clone();
        // Cap voulu pour la tourelle, donné par la première arme en tourelle qui cherche.
        let mut voulu: Option<f32> = None;
        for (k, &(dot, secteur)) in armes.iter().enumerate() {
            let (Some(arme), Some(e)) = (catalogue.arme(dot.arme), f.armes.get_mut(k)) else { continue };
            // Artillerie : sur ordre seulement ([`tirer_indirect`]).
            if arme.indirect.is_some() {
                continue;
            }
            // Le temps hors combat ne s'accumule pas.
            e.attente = (e.attente - DT).max(-DT);
            // Tirages propres à l'arme : (unité, arme) mêlés.
            let n = numero ^ (k as u32) << 24;
            let mut coups = 0;
            while let Some(mi) = e.chargee().filter(|_| e.attente <= 0.0 && coups < COUPS_PAR_TICK) {
                coups += 1;
                let Some(munition) = arme.munitions.get(mi).copied() else { break };
                let rayon = munition.rayon_effet;
                let g = grille.get_or_insert_with(|| {
                    Grille::new(
                        actives
                            .0
                            .iter()
                            .filter_map(|(id, &x)| terrains.get(x).ok().map(|x| (*id, x.terrain.clone())))
                            .collect(),
                    )
                });
                let monde = Monde {
                    actives: &actives,
                    zombies: &zombies,
                    grille: g,
                    abattus: &abattus,
                    amis: &amis,
                    rayon,
                    incendiaire: munition.incendiaire,
                    enflammes: &enflammes,
                    hauteur,
                    secteur,
                };
                let suite = e.rafale > 0;
                let vise = e
                    .cible
                    .filter(|c| suite && !abattus.contains(c))
                    .and_then(|c| suivre(pos, c, arme, &monde))
                    .or_else(|| chercher(pos, arme, &monde, &mut index));
                let Some((tile, id, q, d)) = vise else {
                    // Rien à portée : nouvelle recherche dans un instant, propre à chacun.
                    e.rafale = 0;
                    e.cible = None;
                    e.attente = entre(graine, n, t, 1, [0.2, 0.7]);
                    break;
                };
                let cap = cap_vers(pos, q);
                if arme.tourelle && voulu.is_none() {
                    voulu = Some(cap);
                }
                // Premier contact après un silence : temps de réaction.
                if e.dernier == 0 || t - e.dernier > SILENCE {
                    e.dernier = t.max(1);
                    e.cible = Some((tile, id));
                    e.attente = entre(graine, n, t, 2, arme.reaction);
                    break;
                }
                if e.rafale == 0 {
                    let x = entre(graine, n, t, 3 ^ e.total << 8, [0.0, 1.0]);
                    let (a, b) = (arme.rafale[0], arme.rafale[1]);
                    e.rafale = a + ((x * f32::from(b - a + 1)) as u16).min(b - a);
                }
                e.cible = Some((tile, id));
                // En tourelle : pas avant d'être pointée (la tourelle tourne en fin de tick).
                if arme.tourelle && ecart_angle(f.tourelle, cap).abs() > TOLERANCE_TOURELLE {
                    break;
                }
                let touche = entre(graine, n, t, 4 ^ e.total << 8, [0.0, 1.0])
                    < (arme.probabilite(mi, d, en_mouvement) * precision).min(1.0);
                e.munitions[mi] -= 1;
                e.tires += 1;
                e.total += 1;
                e.rafale -= 1;
                e.dernier = t.max(1);
                e.attente += if e.tires >= arme.chargeur {
                    e.tires = 0;
                    e.rafale = 0;
                    arme.rechargement * entre(graine, n, t, 5 ^ e.total << 8, [0.85, 1.25])
                } else if e.rafale > 0 {
                    arme.intervalle
                } else {
                    entre(graine, n, t, 6 ^ e.total << 8, arme.pause)
                };
                let (impact, tues) = if rayon > 0.0 {
                    // Obus : il éclate sur la cible s'il touche, à côté sinon.
                    let impact = if touche {
                        q
                    } else {
                        let a = entre(graine, n, t, 7 ^ e.total << 8, [0.0, std::f32::consts::TAU]);
                        let r = entre(graine, n, t, 8 ^ e.total << 8, [1.0, 2.0 * rayon + 5.0]);
                        q.offset([r * a.cos(), r * a.sin()])
                    };
                    let mut pris = index.autour(impact, rayon, &actives, &zombies);
                    pris.sort_by(|a, b| a.d.total_cmp(&b.d).then(a.id.cmp(&b.id)));
                    let tues: Vec<(TileId, u32)> = pris
                        .into_iter()
                        .filter(|z| {
                            !abattus.contains(&(z.tile, z.id))
                                && entre(graine, n ^ z.id, t, 9 ^ e.total << 8, [0.0, 1.0]) < 1.0 - z.d / rayon
                        })
                        .map(|z| (z.tile, z.id))
                        .collect();
                    (impact, tues)
                } else {
                    (q, if touche { vec![(tile, id)] } else { Vec::new() })
                };
                tirs.write(TirEffectue {
                    de: pos,
                    bruit: arme.portee_bruit,
                    vers: impact,
                    abat: !tues.is_empty(),
                    arme: dot.arme,
                    munition: mi as u8,
                    hauteur,
                });
                if munition.incendiaire {
                    // Ceux qu'il touche prennent feu ; la végétation brûle où le coup tombe.
                    for (tz, iz) in tues {
                        enflammes.push((tz, iz));
                        enflammes_ecrits.write(Enflamme { tile: tz, zombie: iz, tireur: numero });
                    }
                    allumages.write_batch(
                        points_feu(impact, rayon).into_iter().map(|pos| crate::incendies::Allumage { pos }),
                    );
                } else {
                    for (tz, iz) in tues {
                        abattus.push((tz, iz));
                        abattus_ecrits.write(Abattu { tile: tz, zombie: iz, tireur: numero });
                    }
                }
                if abattus.contains(&(tile, id)) || enflammes.contains(&(tile, id)) {
                    e.cible = None;
                    e.rafale = 0;
                }
            }
        }
        // La tourelle tourne vers la cible, à sa vitesse.
        if let Some(c) = voulu
            && vitesse_tourelle > 0.0
        {
            let d = ecart_angle(f.tourelle, c);
            let pas = vitesse_tourelle * DT;
            f.tourelle = (f.tourelle + d.clamp(-pas, pas)).rem_euclid(std::f32::consts::TAU);
        }
        if *feu != f {
            let mut feu = feu;
            *feu = f;
        }
    }
}

crate::sauvegarde::format::sauver_struct!(Feu { armes, tourelle });
crate::sauvegarde::format::sauver_struct!(EtatArme { attente, rafale, tires, munitions, cible, dernier, total });

/// Une fois par seconde, les unités armées à l'arrêt demandent les munitions qui manquent à leurs armes.
pub fn demander_munitions(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    unites: Query<(&Unite, &Mobile, &Feu)>,
    aeronefs: Query<(&Aeronef, &Vol, &Feu)>,
    mut demandes: MessageWriter<crate::logistique::Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE_REAPPRO) {
        return;
    }
    let au_sol = unites.iter().filter(|(_, m, _)| m.vitesse[0].hypot(m.vitesse[1]) < ARRET).filter_map(|(u, m, f)| {
        let armes: Vec<_> = catalogue.unite(u.genre)?.armes.clone();
        Some((u.numero, m.pos, armes, f))
    });
    let poses = aeronefs.iter().filter(|(_, v, _)| v.phase == PhaseVol::Pose).filter_map(|(a, v, f)| {
        let armes: Vec<_> = catalogue.aeronef(a.genre)?.armes.iter().map(|x| x.dotation).collect();
        Some((a.numero, v.pos, armes, f))
    });
    let mut liste: Vec<_> = au_sol.chain(poses).collect();
    liste.sort_unstable_by_key(|x| x.0);
    for (numero, pos, armes, f) in liste {
        for (d, e) in armes.iter().zip(&f.armes) {
            let Some(a) = catalogue.arme(d.arme) else { continue };
            for ((x, &dotation), &porte) in a.munitions.iter().zip(&d.coups).zip(&e.munitions) {
                if porte >= dotation {
                    continue;
                }
                let manque = (dotation - porte).min((dotation as f32 * REAPPRO).ceil().max(1.0) as u32);
                demandes.write(crate::logistique::Demande {
                    demandeur: numero,
                    chantier: false,
                    portee: 0.0,
                    pos,
                    ressource: x.ressource,
                    quantite: manque as f32,
                });
            }
        }
    }
}

/// Range dans les armes les munitions livrées, dans l'ordre des armes, jusqu'à leur dotation
/// (en coups entiers : les demandes le sont).
pub fn recevoir_munitions(
    catalogue: Res<Catalogue>,
    mut livraisons: MessageReader<crate::logistique::Livraison>,
    mut armes: Query<(Option<&Unite>, Option<&Aeronef>, &mut Feu)>,
) {
    let mut recues = crate::logistique::livrees(livraisons.read());
    if recues.is_empty() {
        return;
    }
    for (u, a, mut f) in &mut armes {
        let (numero, dotations): (u32, Vec<_>) = match (u, a) {
            (Some(u), _) => (u.numero, catalogue.unite(u.genre).map(|t| t.armes.clone()).unwrap_or_default()),
            (None, Some(a)) => {
                let t = catalogue.aeronef(a.genre);
                (a.numero, t.map(|t| t.armes.iter().map(|x| x.dotation).collect()).unwrap_or_default())
            }
            (None, None) => continue,
        };
        for (k, d) in dotations.iter().enumerate() {
            let Some(a) = catalogue.arme(d.arme) else { continue };
            for (j, x) in a.munitions.iter().enumerate() {
                let Some(q) = recues.get_mut(&(numero, x.ressource)) else { continue };
                let Some(e) = f.armes.get(k) else { continue };
                let pris = (q.floor() as u32).min(d.coups[j].saturating_sub(e.munitions[j]));
                if pris > 0 {
                    f.armes[k].munitions[j] += pris;
                    *q -= pris as f32;
                }
            }
        }
    }
}

/// Combat à l'intérieur des bâtiments (B-02), auto-résolu une fois par seconde, avant les
/// morsures : chaque occupant apte, par numéro croissant, tire avec sa première arme sans
/// éclatement ni feu qui a des munitions, au plus une seconde de tir ([`COUPS_DEDANS`] coups),
/// chaque coup abattant un zombie entré avec la probabilité de l'arme à bout portant. Les
/// munitions sont les siennes ; sans munitions, il ne se bat plus. Ses tirs font le même
/// bruit qu'au dehors, devant la porte.
#[allow(clippy::type_complexity)]
pub fn tirer_dedans(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    dedans: Res<crate::zombies::batiments::ZombiesDedans>,
    mut unites: Query<(&Unite, &Mobile, &super::Dedans, &mut Feu, Option<&crate::sante::Sante>)>,
    mut abattus: MessageWriter<crate::zombies::batiments::AbattuDedans>,
    mut tirs: MessageWriter<TirEffectue>,
) {
    if !tick.0.is_multiple_of(crate::zombies::batiments::PERIODE) || dedans.0.is_empty() {
        return;
    }
    let t = tick.0;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut restants: std::collections::BTreeMap<(TileId, u64), u32> =
        dedans.0.iter().map(|(k, v)| (*k, v.len() as u32)).collect();
    let mut liste: Vec<_> = unites.iter_mut().collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    for (u, m, d, mut feu, sante) in liste {
        let Some(reste) = restants.get_mut(&(d.tile, d.batiment)).filter(|r| **r > 0) else { continue };
        if sante.is_some_and(|s| !s.peut_tirer()) {
            continue;
        }
        let precision = sante.map_or(1.0, |s| s.precision);
        let Some(ty) = catalogue.unite(u.genre) else { continue };
        for (k, dot) in ty.armes.iter().enumerate() {
            let Some(arme) = catalogue.arme(dot.arme) else { continue };
            let Some(mi) = feu.armes.get(k).and_then(EtatArme::chargee) else { continue };
            if arme.indirect.is_some() || arme.munitions.get(mi).is_none_or(|x| x.rayon_effet > 0.0 || x.incendiaire) {
                continue;
            }
            let n = u.numero ^ (k as u32) << 24;
            let coups = ((1.0 / arme.intervalle.max(0.05)) as u32).clamp(1, COUPS_DEDANS);
            let p = (arme.probabilite(mi, DISTANCE_DEDANS, false) * precision).min(1.0);
            let e = &mut feu.armes[k];
            let mut abat = false;
            for c in 0..coups {
                if *reste == 0 || e.munitions[mi] == 0 {
                    break;
                }
                e.munitions[mi] -= 1;
                e.total += 1;
                e.dernier = t.max(1);
                if entre(graine, n, t, 10 ^ u64::from(c) << 8 ^ e.total << 16, [0.0, 1.0]) < p {
                    *reste -= 1;
                    abat = true;
                    abattus.write(crate::zombies::batiments::AbattuDedans {
                        tile: d.tile,
                        batiment: d.batiment,
                        tireur: u.numero,
                    });
                }
            }
            tirs.write(TirEffectue {
                de: m.pos,
                bruit: arme.portee_bruit,
                vers: m.pos,
                abat,
                arme: dot.arme,
                munition: mi as u8,
                hauteur: 0.0,
            });
            break;
        }
    }
}

/// Point d'impact visé du coup `coup` d'une mission de feu : au hasard, uniforme dans le
/// disque de centre `centre` et de rayon `rayon`, tiré de (graine, unité, coup).
pub fn point_vise(graine: u64, numero: u32, coup: u64, centre: Pos, rayon: f32) -> Pos {
    let h = hash3(graine, u64::from(numero), coup ^ 0x0b05);
    let angle = uniform(h) * std::f32::consts::TAU;
    let r = rayon * uniform(hash3(h, 1, 0)).sqrt();
    centre.offset([r * angle.cos(), r * angle.sin()])
}

/// L'arme à tir indirect d'un type d'unité, sa première : (rang dans ses armes, arme).
pub fn arme_indirecte(catalogue: &Catalogue, genre: crate::catalogue::IdUnite) -> Option<(usize, &TypeArme)> {
    let ty = catalogue.unite(genre)?;
    ty.armes
        .iter()
        .enumerate()
        .find_map(|(k, d)| catalogue.arme(d.arme).filter(|a| a.indirect.is_some()).map(|a| (k, a)))
}

/// Missions de feu (artillerie) : unités par numéro croissant. Mise en batterie depuis
/// l'ordre, puis un coup à chaque fois que l'arme est prête, jusqu'au compte ; sans
/// munitions ou le compte fait, l'unité tient.
#[allow(clippy::type_complexity)]
pub fn tirer_indirect(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    scenario: Res<ScenarioEnCours>,
    mut unites: Query<(&Unite, &Mobile, &mut super::Ordre, &mut Feu, Option<&crate::sante::Sante>)>,
    mut largages: MessageWriter<crate::frappes::Largage>,
    mut tirs: MessageWriter<TirEffectue>,
) {
    let t = tick.0;
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let mut liste: Vec<_> =
        unites.iter_mut().filter(|(_, _, o, ..)| matches!(**o, super::Ordre::MissionDeFeu { .. })).collect();
    liste.sort_unstable_by_key(|(u, ..)| u.numero);
    for (u, m, mut ordre, mut feu, sante) in liste {
        let super::Ordre::MissionDeFeu { centre, rayon, coups, depuis } = *ordre else { continue };
        let Some((k, arme)) = arme_indirecte(&catalogue, u.genre) else { continue };
        let Some(indirect) = arme.indirect else { continue };
        let Some(dot) = catalogue.unite(u.genre).and_then(|ty| ty.armes.get(k)) else { continue };
        if sante.is_some_and(|s| !s.peut_tirer()) {
            continue;
        }
        let Some(e) = feu.armes.get(k).copied() else { continue };
        // Plus rien à tirer : la mission s'arrête, il tient.
        let Some(mi) = e.chargee().filter(|_| coups > 0) else {
            *ordre = super::Ordre::Tenir;
            continue;
        };
        // En batterie : à l'arrêt, la mise en batterie faite.
        let en_batterie = t.saturating_sub(depuis) as f32 * DT >= indirect.mise_en_batterie;
        let arret = m.vitesse[0].hypot(m.vitesse[1]) < ARRET;
        let attente = (e.attente - DT).max(-DT);
        if !en_batterie || !arret || attente > 0.0 {
            if feu.armes[k].attente != attente {
                feu.armes[k].attente = attente;
            }
            continue;
        }
        let Some(obus) = arme.munitions.get(mi).and_then(|x| x.obus) else { continue };
        let vise = point_vise(graine, u.numero, e.total, centre, rayon);
        let n = u.numero ^ (k as u32) << 24;
        let e = &mut feu.armes[k];
        e.munitions[mi] -= 1;
        e.total += 1;
        e.dernier = t.max(1);
        e.attente = attente
            + if e.total.is_multiple_of(u64::from(arme.chargeur)) {
                arme.rechargement * entre(graine, n, t, 5 ^ e.total << 8, [0.85, 1.25])
            } else {
                arme.intervalle
            };
        largages.write(crate::frappes::Largage {
            aeronef: u.numero,
            bombe: obus,
            de: m.pos,
            hauteur: 0.0,
            vise,
            rang: (e.total & 0xFFFF) as u16,
            balistique: true,
        });
        // Départ du coup : bruit à la pièce ; le tir vu va de la pièce vers sa cible, à 100 m.
        let v = m.pos.vector_to(vise);
        let d = v[0].hypot(v[1]).max(1.0);
        tirs.write(TirEffectue {
            de: m.pos,
            bruit: arme.portee_bruit,
            vers: m.pos.offset([v[0] / d * 100.0, v[1] / d * 100.0]),
            abat: false,
            arme: dot.arme,
            munition: mi as u8,
            hauteur: 0.0,
        });
        let reste = coups - 1;
        *ordre = if reste == 0 {
            super::Ordre::Tenir
        } else {
            super::Ordre::MissionDeFeu { centre, rayon, coups: reste, depuis }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_vises_dans_le_disque() {
        let c = Pos { tile: TileId { ix: 140, iy: 6828 }, local: [0.0, 0.0] };
        let mut loin = 0;
        for coup in 0..2000 {
            let p = point_vise(7, 12, coup, c, 300.0);
            let d = p.distance(c);
            assert!(d <= 300.01, "{d}");
            if d > 150.0 {
                loin += 1;
            }
        }
        // Uniforme dans le disque : les trois quarts hors du demi-rayon.
        assert!((1350..1650).contains(&loin), "{loin}");
        assert_eq!(point_vise(7, 12, 5, c, 300.0), point_vise(7, 12, 5, c, 300.0));
        assert_ne!(point_vise(7, 12, 5, c, 300.0), point_vise(7, 13, 5, c, 300.0));
    }

    #[test]
    fn ecart_d_angle_le_plus_court() {
        assert!((ecart_angle(0.1, 6.2) - (6.2 - 0.1 - std::f32::consts::TAU)).abs() < 1e-5);
        assert!((ecart_angle(6.2, 0.1) - (0.1 + std::f32::consts::TAU - 6.2)).abs() < 1e-5);
        assert!((ecart_angle(1.0, 2.0) - 1.0).abs() < 1e-6);
    }
}
