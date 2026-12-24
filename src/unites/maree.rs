//! **Réflexe de marée** (A-11, D-02) et unités que la mer surprend sur l'estran.
//!
//! - Une unité qui tient sa position sur une grève que la mer va couvrir remonte seule au sec, au plus
//!   près, au-dessus de la prochaine pleine mer. L'avance qu'elle prend est au catalogue
//!   (`avance_maree`) : on peut attendre un engin de débarquement au bord de l'eau jusque-là.
//! - Un banc que la mer encercle ne laisse nulle part où aller : l'unité est **cernée** ; une alerte
//!   le dit pendant qu'il est encore temps de venir la chercher.
//! - La mer la rattrape : un véhicule **noie** son moteur là où l'eau passe son gué ; une personne perd
//!   pied, tient un moment, puis se noie.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::marees::{Arguments, Marees};

use super::trajet::Trajet;
use super::{Dedans, Deplacement, Mobile, Ordre, Unite, ecart, ecarter, traitement, trajet_fini};
use crate::app::{Phase, Tick, secondes};
use crate::catalogue::{Catalogue, IdUnite};
use crate::etat::Inscrire;
use crate::meteo::Horloge;
use crate::sante::{Deces, Sante};
use crate::tiles::terrain::{P_EAU, P_PIETON, Terrain, case};
use crate::tiles::{Donnees, PERIODE_MAREE, TileActive, TilesActives};
use crate::vehicules::Noye;

/// Période de la noyade (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Pas entre deux regards sur la marée à venir (ticks) : 5 min, où la mer monte de 25 cm au plus fort.
const PAS_MAREE: u64 = secondes(300);
/// Temps où tombe à coup sûr la prochaine pleine mer (ms) : un peu plus d'une marée.
const UNE_MAREE: i64 = 13 * 3_600_000;
/// Marge au-dessus de la prochaine pleine mer (cm).
const MARGE: i32 = 20;
/// Pas de la recherche d'une place au sec (m), et son rayon (en pas) : 1 km.
const PAS: f32 = 4.0;
const RAYON: i32 = 250;
/// Côté des carrés dont toutes les unités partagent un même refuge (m) : une troupe entière surprise
/// sur une grève ne cherche qu'une fois où aller.
const VOISINAGE: f32 = 50.0;

/// Unités que la mer a surprises, par numéro.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Surprises {
    /// La mer va couvrir leur place, et rien au sec n'est à leur portée.
    pub cernees: BTreeSet<u32>,
    /// Personnes qui ont perdu pied, et depuis quel tick.
    pub noyades: BTreeMap<u32, u64>,
}

impl Surprises {
    /// L'unité `numero` est cernée, ou a perdu pied.
    pub fn touchent(&self, numero: u32) -> bool {
        self.cernees.contains(&numero) || self.noyades.contains_key(&numero)
    }
}

crate::etat::format::sauver_struct!(Surprises { cernees, noyades });

/// La mer rattrape les unités (phase Mouvement) : [`Noye`] et [`Deces`] s'en déduisent.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Submersion;

pub(super) fn brancher(app: &mut App) {
    app.inscrire_ressource::<Surprises>("unites.maree")
        .init_resource::<Surprises>()
        .add_systems(FixedUpdate, fuir.in_set(Phase::Decision).after(ecarter).before(traitement::traiter))
        .add_systems(FixedUpdate, noyer.in_set(Phase::Mouvement).in_set(Submersion).after(Deplacement));
}

/// La côte : le terrain des tiles actives, et la marée qui vient.
struct Cote<'a> {
    marees: &'a Marees,
    horloge: &'a Horloge,
    terrains: BTreeMap<TileId, &'a Terrain>,
    /// Décalages des places cherchées autour d'un point (en pas), des plus proches aux plus lointains.
    autour: Vec<(i32, i32)>,
}

impl Cote<'_> {
    /// Plus haute mer (cm, système du relief) sur la tile `t` entre `tick` et `avance` ticks plus tard.
    fn plus_haute(&self, t: TileId, tick: u64, avance: u64) -> Option<i32> {
        let a = |dt: u64| hauteur(self.marees, self.horloge, tick + dt, t);
        (0..=avance / PAS_MAREE).map(|k| k * PAS_MAREE).chain([avance]).filter_map(a).max()
    }

    /// Hauteur (cm) que la prochaine pleine mer n'atteint pas sur la tile `t`, marge comprise.
    fn hors_d_eau(&self, t: TileId, tick: u64) -> i32 {
        let ms = self.horloge.heure(tick);
        let pleines = self.marees.extremes(t, ms, ms + UNE_MAREE).into_iter().filter(|e| e.2);
        pleines.map(|e| (e.1 * 100.0).ceil() as i32 + MARGE).max().unwrap_or(i32::MAX)
    }

    /// Altitude (cm) de l'estran en `p` ; `None` hors de l'estran.
    fn estran(&self, p: Pos) -> Option<i32> {
        self.terrains.get(&p.tile)?.altitude_estran(case(p.local)?)
    }

    /// On marche en `p`, et la mer n'y vient pas tant qu'elle reste sous `hauteur` (cm).
    fn au_sec(&self, p: Pos, hauteur: i32) -> bool {
        let Some((t, k)) = self.terrains.get(&p.tile).zip(case(p.local)) else { return false };
        let x = t.passage.get(k).copied().unwrap_or(0);
        x & P_PIETON != 0 && x & P_EAU == 0 && t.altitude_estran(k).is_none_or(|a| a >= hauteur)
    }

    /// La place la plus proche de `centre`, à [`RAYON`] pas au plus, qui convient, et son rang parmi
    /// celles qu'on regarde ; les `passees` premières sont déjà vues.
    fn place(&self, centre: Pos, passees: usize, convient: impl Fn(Pos) -> bool) -> Option<(usize, Pos)> {
        let en = |&(i, j): &(i32, i32)| centre.offset([i as f32 * PAS, j as f32 * PAS]).normalized();
        self.autour.iter().map(en).enumerate().skip(passees).find(|(_, p)| convient(*p))
    }

    /// Où se mettre au sec depuis `p`.
    fn refuge(&self, p: Pos, tick: u64) -> Refuge {
        let hauteur = self.hors_d_eau(p.tile, tick);
        let centre = self.place(p, 0, |q| self.au_sec(q, hauteur)).map(|x| x.1);
        Refuge { hauteur, centre, vues: BTreeMap::new() }
    }
}

/// Un refuge au-dessus de la prochaine pleine mer, que se partagent les unités d'un voisinage.
struct Refuge {
    /// Hauteur que la mer n'atteint pas (cm).
    hauteur: i32,
    /// Sa place la plus proche de la mer ; `None` : rien au sec à portée.
    centre: Option<Pos>,
    /// Places déjà vues autour du centre, par écart entre unités (cm) : prises ou refusées, elles le
    /// restent.
    vues: BTreeMap<u32, usize>,
}

impl Refuge {
    /// Une place libre à `ecart` m au moins de celles déjà données.
    fn place(&mut self, cote: &Cote, ecart: f32, donnees: &BTreeMap<u32, Pos>) -> Option<Pos> {
        let vues = self.vues.entry((ecart * 100.0) as u32).or_default();
        let libre = |p: Pos| cote.au_sec(p, self.hauteur) && donnees.values().all(|q| q.distance(p) >= ecart);
        let trouvee = cote.place(self.centre?, *vues, libre);
        *vues = trouvee.map_or(cote.autour.len(), |x| x.0 + 1);
        trouvee.map(|x| x.1)
    }
}

/// Hauteur de la mer (cm, système du relief) sur la tile `t` au tick `tick`, si elle est côtière.
fn hauteur(marees: &Marees, horloge: &Horloge, tick: u64, t: TileId) -> Option<i32> {
    marees.hauteur(t, &Arguments::new(horloge.heure(tick))).map(|h| (h * 100.0).round() as i32)
}

/// Une unité que la mer va rattraper.
struct Menacee {
    pos: Pos,
    genre: IdUnite,
    /// Le but qu'elle n'a pas pu atteindre, faute de chemin.
    sans_chemin: Option<Pos>,
}

/// Les unités qui tiennent une place que la mer couvrira d'ici `avance` ticks, par groupe et par
/// numéro. En route, au travail ou en débandade, elles ont autre chose à faire.
fn menacees(tick: u64, avance: u64, cote: &Cote, unites: &Query<Etats, Without<Dedans>>) -> Groupes {
    let mut mers: BTreeMap<TileId, Option<i32>> = BTreeMap::new();
    let mut groupes = Groupes::new();
    for (u, m, trajet, ordre, sante) in unites {
        let (tient, sans_chemin) = match *ordre {
            Ordre::Tenir => (true, None),
            Ordre::Rejoindre { but } => (trajet_fini(trajet, but), trajet.echec.then_some(but)),
            _ => (false, None),
        };
        if !tient || sante.is_some_and(|s| s.debandade.is_some()) {
            continue;
        }
        let Some(altitude) = cote.estran(m.pos) else { continue };
        let mer = *mers.entry(m.pos.tile).or_insert_with(|| cote.plus_haute(m.pos.tile, tick, avance));
        if mer.is_some_and(|h| altitude < h) {
            let x = Menacee { pos: m.pos, genre: u.genre, sans_chemin };
            groupes.entry(u.formation).or_default().insert(u.numero, x);
        }
    }
    groupes
}

/// Unités menacées, par groupe puis par numéro.
type Groupes = BTreeMap<u32, BTreeMap<u32, Menacee>>;

/// Ce que le réflexe lit d'une unité.
type Etats = (&'static Unite, &'static Mobile, &'static Trajet, &'static mut Ordre, Option<&'static Sante>);

/// Réflexe de marée, chaque minute de marée : les unités qui tiennent une place que la mer couvrira
/// d'ici `avance_maree` vont au sec, chacune à sa place autour de celle qu'on trouve depuis la première
/// de son groupe. Rien au sec à portée, ou aucun chemin pour y aller : elles sont cernées.
fn fuir(
    (tick, horloge, catalogue, donnees): (Res<Tick>, Res<Horloge>, Res<Catalogue>, Res<Donnees>),
    terrains: Query<&TileActive>,
    mut unites: Query<Etats, Without<Dedans>>,
    mut surprises: ResMut<Surprises>,
) {
    if !tick.0.is_multiple_of(PERIODE_MAREE) {
        return;
    }
    let avance = catalogue.sante().map_or(0.0, |r| r.avance_maree);
    let Some(marees) = donnees.0.as_deref().and_then(|p| p.marees.as_ref()).filter(|_| avance > 0.0) else { return };
    let terrains = terrains.iter().map(|t| (t.id, t.terrain.as_ref())).collect();
    let mut cote = Cote { marees, horloge: &horloge, terrains, autour: Vec::new() };
    let groupes = menacees(tick.0, secondes(avance as u64), &cote, &unites);
    if !groupes.is_empty() {
        cote.autour = beta1_common::formation::cases(beta1_common::formation::NORD, RAYON);
    }
    let mut cernees: BTreeSet<u32> = BTreeSet::new();
    let mut places: BTreeMap<u32, Pos> = BTreeMap::new();
    let mut refuges: BTreeMap<(TileId, [i32; 2]), Refuge> = BTreeMap::new();
    for membres in groupes.values() {
        let Some((_, premiere)) = membres.first_key_value() else { continue };
        let p = premiere.pos;
        let voisinage = (p.tile, p.local.map(|x| (x / VOISINAGE).floor() as i32));
        let refuge = refuges.entry(voisinage).or_insert_with(|| cote.refuge(p, tick.0));
        for (&n, x) in membres {
            // La même place qu'à la minute d'avant, et toujours aucun chemin : elle n'ira nulle part.
            match refuge.place(&cote, ecart(&catalogue, x.genre), &places) {
                Some(p) if x.sans_chemin.is_none_or(|b| b.distance(p) >= PAS) => {
                    places.insert(n, p);
                }
                _ => {
                    cernees.insert(n);
                }
            }
        }
    }
    if !places.is_empty() {
        info!("la mer monte : {} unités remontent au sec", places.len());
    }
    for (u, _, _, mut ordre, _) in &mut unites {
        if let Some(&but) = places.get(&u.numero) {
            *ordre = Ordre::Rejoindre { but };
        }
    }
    if surprises.cernees != cernees {
        surprises.cernees = cernees;
    }
}

/// Une fois par seconde, la mer sur les unités de l'estran couvert : un véhicule noie son moteur là où
/// l'eau passe son gué ; une personne perd pied là où elle passe `profondeur_noyade`, et se noie si elle
/// n'en est pas sortie après `delai_noyade`.
fn noyer(
    (tick, horloge, catalogue, donnees): (Res<Tick>, Res<Horloge>, Res<Catalogue>, Res<Donnees>),
    (actives, terrains): (Res<TilesActives>, Query<&TileActive>),
    unites: Query<(&Unite, &Mobile), Without<Dedans>>,
    mut surprises: ResMut<Surprises>,
    (mut noyes, mut deces): (MessageWriter<Noye>, MessageWriter<Deces>),
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let Some(marees) = donnees.0.as_deref().and_then(|p| p.marees.as_ref()) else { return };
    let Some(regles) = catalogue.sante() else { return };
    let mut mers: BTreeMap<TileId, Option<i32>> = BTreeMap::new();
    let mut dans_l_eau: Vec<(u32, IdUnite, f32)> = Vec::new();
    for (u, m) in &unites {
        let Some(t) = actives.0.get(&m.pos.tile).and_then(|&e| terrains.get(e).ok()) else { continue };
        let Some(fond) = fond_couvert(&t.terrain, m.pos.local) else { continue };
        let mer = *mers.entry(m.pos.tile).or_insert_with(|| hauteur(marees, &horloge, tick.0, m.pos.tile));
        if let Some(h) = mer {
            dans_l_eau.push((u.numero, u.genre, (h - fond) as f32 / 100.0));
        }
    }
    dans_l_eau.sort_unstable_by_key(|x| x.0);
    let mut noyades: BTreeMap<u32, u64> = BTreeMap::new();
    for (unite, genre, eau) in dans_l_eau {
        match catalogue.unite(genre).and_then(|t| t.vehicule.as_ref()) {
            Some(v) if eau > v.gue => {
                noyes.write(Noye { unite });
            }
            None if eau > regles.profondeur_noyade => {
                let depuis = surprises.noyades.get(&unite).copied().unwrap_or(tick.0);
                if tick.0 - depuis >= secondes(regles.delai_noyade as u64) {
                    info!("unité {unite} : noyée par la marée");
                    deces.write(Deces { unite });
                } else {
                    noyades.insert(unite, depuis);
                }
            }
            _ => {}
        }
    }
    if surprises.noyades != noyades {
        surprises.noyades = noyades;
    }
}

/// Altitude (cm) de la case de l'estran en `local`, si la marée la couvre : on n'y marche plus (un pont
/// reste au sec).
fn fond_couvert(terrain: &Terrain, local: [f32; 2]) -> Option<i32> {
    let k = case(local).filter(|_| terrain.couvertes > 0)?;
    let x = *terrain.passage.get(k)?;
    (x & P_PIETON == 0 && x & P_EAU != 0).then(|| terrain.altitude_estran(k)).flatten()
}
