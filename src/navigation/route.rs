//! Recherche d'une route maritime sur la [`CarteMarine`].
//!
//! Un **A\*** à deux échelles : près des côtes, de maille en maille (50 m) ; au large, de tile
//! en tile (1 km), comme un routeur qui détaille son propre réseau et résume le reste. Serrer
//! la côte ou un haut-fond coûte plus cher que s'en écarter : la route prend le milieu d'un
//! chenal, mais passe quand même s'il n'y a que lui. Les points sont ensuite **tendus** : tant
//! que la ligne droite ne coûte pas plus cher, les points intermédiaires disparaissent.
//!
//! Le calcul ne lit que la carte et sa demande : même résultat sur toute machine et tout
//! thread ; à coût égal, le plus petit nœud passe devant.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};

use beta1_common::catalogue::TypeNavire;
use beta1_common::geo::{Pos, TileId};

use super::carte::{COTE, CarteMarine, DECOUVRE, LARGE, MAILLE, Nature, PROFONDE, TERRE, sonde_pour};

/// Eau sous la quille qu'un navire garde à la plus basse mer (m).
const SOUS_LA_QUILLE: f32 = 0.5;
/// Coût d'un mètre à moins de [`Gabarit::ecart`] mailles d'un danger, ou sur un fond où un engin
/// de débarquement peut toucher.
const SERRE: f64 = 4.0;
/// Coût d'un mètre à moins de [`PRES`] mailles d'un danger (500 m), puis de [`LARGE`] (1,5 km) :
/// un navire prend du large s'il a la place. Nos fonds ne sont connus que près des côtes ; là
/// où il y a des cailloux, il y en a d'autres qu'on ne connaît pas.
const COTOYER: f64 = 3.0;
const APPROCHER: f64 = 1.7;
const PRES: u8 = 10;
/// Nœuds développés au plus : au-delà, pas de route (un autre océan, une autre zone).
const NOEUDS_MAX: usize = 600_000;
/// Mailles parcourues au plus pour savoir si un point donne sur la pleine mer.
const BASSIN_MAX: usize = 4_000;
/// Distance d'un point demandé à terre à la mer où l'on va, au plus (mailles) : 15 km.
const LOIN_DE_LA_MER: i64 = 300;
/// Pas de la mesure d'une ligne droite près des côtes (m).
const PAS: f64 = 20.0;
/// Près du départ, ce qui n'est pas navigable ne compte pas (m) : un navire échoué se dégage.
const DEGAGEMENT: f64 = 400.0;

/// Ce qu'il faut d'eau et de place à un navire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gabarit {
    /// Sonde où il passe à toute heure.
    sonde: u8,
    /// Mailles d'écart aux dangers qu'il ne serre que faute de mieux : la moitié de sa longueur ;
    /// 0 pour un engin de débarquement, fait pour la côte.
    ecart: u8,
    /// Engin de débarquement : il passe aussi, en dernier recours, là où la mer se retire.
    engin: bool,
}

impl Gabarit {
    /// Gabarit d'un type de navire.
    pub fn de(t: &TypeNavire) -> Gabarit {
        if t.embarcation {
            return Gabarit { sonde: sonde_pour(t.tirant_eau), ecart: 0, engin: true };
        }
        let ecart = (f64::from(t.longueur) / 2.0 / MAILLE).ceil().clamp(1.0, 4.0) as u8;
        Gabarit { sonde: sonde_pour(t.tirant_eau + SOUS_LA_QUILLE), ecart, engin: false }
    }

    /// Sonde où il passe à toute heure.
    pub fn sonde(&self) -> u8 {
        self.sonde
    }

    fn passe(&self, sonde: u8) -> bool {
        sonde >= self.sonde || self.engin && sonde >= DECOUVRE
    }
}

/// Maille, en coordonnées continues d'une tile à l'autre.
type Maille = (i64, i64);

fn maille_de(p: Pos) -> Maille {
    let p = p.normalized();
    let c = |t: i32, x: f32| {
        i64::from(t) * COTE as i64 + ((f64::from(x) + 500.0) / MAILLE).floor().clamp(0.0, (COTE - 1) as f64) as i64
    };
    (c(p.tile.ix, p.local[0]), c(p.tile.iy, p.local[1]))
}

fn tile_de((x, y): Maille) -> (TileId, usize) {
    let c = COTE as i64;
    let t = TileId { ix: x.div_euclid(c) as i32, iy: y.div_euclid(c) as i32 };
    (t, (y.rem_euclid(c) * c + x.rem_euclid(c)) as usize)
}

/// Coordonnées (m) du milieu d'une maille, dans le repère continu des tiles.
fn milieu((x, y): Maille) -> [f64; 2] {
    [(x as f64 + 0.5) * MAILLE, (y as f64 + 0.5) * MAILLE]
}

fn metres(p: Pos) -> [f64; 2] {
    let c = |t: i32, x: f32| f64::from(t) * 1000.0 + 500.0 + f64::from(x);
    [c(p.tile.ix, p.local[0]), c(p.tile.iy, p.local[1])]
}

fn position(m: [f64; 2]) -> Pos {
    let t = m.map(|x| (x / 1000.0).floor());
    let tile = TileId { ix: t[0] as i32, iy: t[1] as i32 };
    Pos { tile, local: [(m[0] - t[0] * 1000.0 - 500.0) as f32, (m[1] - t[1] * 1000.0 - 500.0) as f32] }
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Nœud du graphe : une tile du large, ou une maille côtière.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Noeud {
    Large(i32, i32),
    Maille(i64, i64),
}

impl Noeud {
    fn milieu(self) -> [f64; 2] {
        match self {
            Noeud::Large(x, y) => [f64::from(x) * 1000.0 + 500.0, f64::from(y) * 1000.0 + 500.0],
            Noeud::Maille(x, y) => milieu((x, y)),
        }
    }
}

/// Hachage multiplicatif (celui de rustc) : des clés entières, sans attaquant.
#[derive(Default)]
struct Rapide(u64);

impl Hasher for Rapide {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, octets: &[u8]) {
        for &o in octets {
            self.write_u64(u64::from(o));
        }
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = (self.0.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_i64(&mut self, x: i64) {
        self.write_u64(x as u64);
    }
    fn write_i32(&mut self, x: i32) {
        self.write_u64(x as u64);
    }
    fn write_isize(&mut self, x: isize) {
        self.write_u64(x as u64);
    }
}

type Table<K, V> = HashMap<K, V, BuildHasherDefault<Rapide>>;

/// Coût total ordonné.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cout(f64);
impl Eq for Cout {}
impl PartialOrd for Cout {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Cout {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// Carte vue par un gabarit, et les tiles déjà consultées.
struct Vue<'a> {
    carte: &'a CarteMarine,
    g: Gabarit,
    natures: Table<(i32, i32), Nature<'a>>,
}

impl<'a> Vue<'a> {
    fn new(carte: &'a CarteMarine, g: Gabarit) -> Self {
        Vue { carte, g, natures: Table::default() }
    }

    fn nature(&mut self, t: TileId) -> Nature<'a> {
        let carte = self.carte;
        *self.natures.entry((t.ix, t.iy)).or_insert_with(|| carte.nature(t))
    }

    /// Sonde d'une maille, et son écart au danger le plus proche.
    fn fond(&mut self, m: Maille) -> (u8, u8) {
        let (t, k) = tile_de(m);
        match self.nature(t) {
            Nature::Large => (PROFONDE, LARGE),
            Nature::Fermee => (TERRE, 0),
            Nature::Cote(c) => (c.sondes[k], c.ecarts[k]),
        }
    }

    /// Coût d'un mètre dans la maille ; `None` si le navire n'y passe pas.
    fn facteur(&mut self, m: Maille) -> Option<f64> {
        let (sonde, ecart) = self.fond(m);
        if !self.g.passe(sonde) {
            return None;
        }
        Some(match ecart {
            _ if sonde < self.g.sonde => SERRE,
            _ if self.g.ecart == 0 => 1.0,
            e if e <= self.g.ecart => SERRE,
            e if e < PRES => COTOYER,
            e if e < LARGE => APPROCHER,
            _ => 1.0,
        })
    }

    /// Nœud d'une maille : elle-même près des côtes, sa tile au large ; `None` : impraticable.
    fn noeud(&mut self, m: Maille) -> Option<Noeud> {
        let (t, _) = tile_de(m);
        match self.nature(t) {
            Nature::Large => Some(Noeud::Large(t.ix, t.iy)),
            Nature::Fermee => None,
            Nature::Cote(_) => self.facteur(m).map(|_| Noeud::Maille(m.0, m.1)),
        }
    }

    /// Voisins d'un nœud et coût pour y aller.
    fn voisins(&mut self, n: Noeud, sortie: &mut Vec<(Noeud, f64)>) {
        sortie.clear();
        let ici = n.milieu();
        match n {
            Noeud::Maille(x, y) => {
                let f = self.facteur((x, y)).unwrap_or(SERRE);
                for (dx, dy) in AUTOUR {
                    let m = (x + dx, y + dy);
                    let Some(v) = self.noeud(m) else { continue };
                    // Pas de passage en coin entre deux dangers.
                    if dx != 0 && dy != 0 && (self.noeud((x + dx, y)).is_none() || self.noeud((x, y + dy)).is_none()) {
                        continue;
                    }
                    let fv = if let Noeud::Maille(..) = v { self.facteur(m).unwrap_or(SERRE) } else { f };
                    sortie.push((v, distance(ici, v.milieu()) * (f + fv) / 2.0));
                }
            }
            Noeud::Large(tx, ty) => {
                let c = COTE as i64;
                for (dx, dy) in AUTOUR {
                    let t = TileId { ix: tx + dx as i32, iy: ty + dy as i32 };
                    // D'une zone de projection à l'autre, les tiles ne se touchent pas.
                    if t.zone() != (TileId { ix: tx, iy: ty }).zone() {
                        continue;
                    }
                    match self.nature(t) {
                        Nature::Large => {
                            let v = Noeud::Large(t.ix, t.iy);
                            sortie.push((v, distance(ici, v.milieu())));
                        }
                        Nature::Fermee => {}
                        Nature::Cote(_) => {
                            // Les mailles de son bord qui touchent la tile.
                            let (x0, y0) = (i64::from(t.ix) * c, i64::from(t.iy) * c);
                            let bord = |d: i64| match d {
                                0 => 0..c,
                                1 => 0..1,
                                _ => c - 1..c,
                            };
                            for j in bord(dy) {
                                for i in bord(dx) {
                                    let m = (x0 + i, y0 + j);
                                    if let Some(f) = self.facteur(m) {
                                        let v = Noeud::Maille(m.0, m.1);
                                        sortie.push((v, distance(ici, v.milieu()) * (1.0 + f) / 2.0));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Coût de la ligne droite de `a` à `b` ; `None` si elle touche un danger. `depart` : les
    /// premiers mètres d'un navire échoué sont pardonnés, jusqu'à sa première maille libre.
    fn ligne(&mut self, a: [f64; 2], b: [f64; 2], depart: bool) -> Option<f64> {
        let longueur = distance(a, b);
        if longueur == 0.0 {
            return Some(0.0);
        }
        let dir = [(b[0] - a[0]) / longueur, (b[1] - a[1]) / longueur];
        let (mut s, mut cout, mut degage) = (0.0f64, 0.0f64, !depart);
        loop {
            let p = [a[0] + dir[0] * s, a[1] + dir[1] * s];
            let m = ((p[0] / MAILLE).floor() as i64, (p[1] / MAILLE).floor() as i64);
            let (t, _) = tile_de(m);
            let (pas, f) = match self.nature(t) {
                Nature::Large => (sortie_de_tile(p, dir, t).max(PAS), Some(1.0)),
                _ => (PAS, self.facteur(m)),
            };
            let f = match f {
                Some(f) => {
                    degage = true;
                    f
                }
                None if !degage && s < DEGAGEMENT => SERRE,
                None => return None,
            };
            if s >= longueur {
                return Some(cout);
            }
            let avance = pas.min(longueur - s);
            cout += avance * f;
            s += avance;
        }
    }

    /// La maille donne sur la pleine mer (ou sur un grand plan d'eau) : comme toutes celles de son bassin, que `bassins`
    /// retient. Une recherche le demande de maille en maille le long d'une côte.
    fn ouverte(&mut self, m: Maille, bassins: &mut Table<Maille, bool>) -> bool {
        if let Some(&connue) = bassins.get(&m) {
            return connue;
        }
        let (mut vues, mut file) = (HashSet::from([m]), VecDeque::from([m]));
        let mut ouverte = false;
        while let Some((x, y)) = file.pop_front().filter(|_| !ouverte) {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let v = (x + dx, y + dy);
                match self.noeud(v) {
                    Some(Noeud::Large(..)) => ouverte = true,
                    Some(_) if vues.insert(v) => file.push_back(v),
                    _ => {}
                }
            }
            ouverte |= vues.len() > BASSIN_MAX;
        }
        bassins.extend(vues.into_iter().map(|v| (v, ouverte)));
        ouverte
    }

    /// Mailles du carré à `r` mailles de `o`, en ordre, hors des tiles où rien ne flotte.
    fn anneau(&mut self, o: Maille, r: i64) -> Vec<Maille> {
        let mut anneau = Vec::new();
        for (dx, dy) in [(1, 0), (0, 1)] {
            for bord in [-r, r] {
                let mut d = -r;
                while d <= r {
                    let m = (o.0 + d * dx + bord * dy, o.1 + d * dy + bord * dx);
                    if matches!(self.nature(tile_de(m).0), Nature::Fermee) {
                        // Droit à la tile suivante.
                        d += COTE as i64 - (m.0 * dx + m.1 * dy).rem_euclid(COTE as i64);
                    } else {
                        anneau.push(m);
                        d += 1;
                    }
                }
            }
        }
        anneau.sort_unstable();
        anneau.dedup();
        anneau
    }

    /// Maille praticable la plus proche de `p` qui donne sur la pleine mer, hors de `exclues`,
    /// à `loin` mailles au plus ; `serree` : même contre un danger, comme toujours dans un fleuve.
    fn accessible(
        &mut self,
        p: [f64; 2],
        loin: i64,
        serree: bool,
        exclues: impl Fn([f64; 2]) -> bool,
    ) -> Option<Maille> {
        let o = ((p[0] / MAILLE).floor() as i64, (p[1] / MAILLE).floor() as i64);
        let mut bassins = Table::default();
        let mut meilleure: Option<(f64, Maille)> = None;
        for r in 0..=loin {
            // Un anneau carré de rayon r n'a plus rien de plus proche que r mailles.
            if meilleure.is_some_and(|(d, _)| d <= (r as f64 - 1.0) * MAILLE) {
                break;
            }
            for m in self.anneau(o, r) {
                let c = milieu(m);
                let d = distance(p, c);
                if meilleure.is_some_and(|(x, _)| x <= d) || exclues(c) {
                    continue;
                }
                let libre = match self.noeud(m) {
                    None => false,
                    Some(Noeud::Large(..)) => true,
                    // Un fleuve n'a pas de large : on y mouille dans le chenal.
                    Some(_) => serree || self.fond(m).1 >= PRES || self.carte.fleuve(tile_de(m).0).is_some(),
                };
                if libre && self.ouverte(m, &mut bassins) {
                    meilleure = Some((d, m));
                }
            }
        }
        meilleure.map(|(_, m)| m)
    }
}

/// Distance à parcourir depuis `p` dans la direction `dir` pour sortir de la tile `t`.
fn sortie_de_tile(p: [f64; 2], dir: [f64; 2], t: TileId) -> f64 {
    let bord = |x: f64, d: f64, t: i32| {
        let bas = f64::from(t) * 1000.0;
        match d {
            d if d > 0.0 => (bas + 1000.0 - x) / d,
            d if d < 0.0 => (bas - x) / d,
            _ => f64::INFINITY,
        }
    };
    bord(p[0], dir[0], t.ix).min(bord(p[1], dir[1], t.iy)) + 0.01
}

const AUTOUR: [(i64, i64); 8] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)];

/// La ligne droite de `a` à `b` est libre, au large de tout danger (un engin de débarquement :
/// en eau assez profonde) : pas de route à chercher.
pub fn libre(carte: &CarteMarine, g: Gabarit, a: Pos, b: Pos) -> bool {
    if a.tile.zone() != b.tile.zone() {
        return false;
    }
    let (a, b) = (metres(a), metres(b));
    Vue::new(carte, g).ligne(a, b, false).is_some_and(|c| c <= distance(a, b) * 1.001)
}

/// Mouillage le plus proche de `p` : de l'eau à toute heure, à l'écart des dangers, à plus de
/// `ecart` m de ceux qui sont déjà `pris`.
pub fn mouillage(carte: &CarteMarine, g: Gabarit, p: Pos, pris: &[Pos], ecart: f64) -> Option<Pos> {
    let sur = Gabarit { engin: false, ecart: g.ecart.max(1), ..g };
    let pris: Vec<[f64; 2]> = pris.iter().filter(|q| q.tile.zone() == p.tile.zone()).map(|&q| metres(q)).collect();
    let mut v = Vue::new(carte, sur);
    let ici = metres(p);
    let occupe = |c: [f64; 2]| pris.iter().any(|q| distance(*q, c) < ecart);
    let m = v.accessible(ici, LOIN_DE_LA_MER, false, occupe)?;
    // Le point demandé lui-même s'il est dans la maille trouvée.
    Some(if maille_de(p) == m { p } else { position(milieu(m)) })
}

/// Route de `de` à `a` : ses points, le dernier à l'arrivée. Un navire envoyé à terre ou sur un
/// haut-fond s'arrête au plus près, en eau sûre ; un engin de débarquement y va tout droit
/// depuis la dernière maille praticable. `None` : pas de route.
pub fn chercher(carte: &CarteMarine, g: Gabarit, de: Pos, a: Pos) -> Option<Vec<Pos>> {
    if de.tile.zone() != a.tile.zone() {
        return None;
    }
    let mut v = Vue::new(carte, g);
    let (depart, voulu) = (metres(de), metres(a));
    let m_depart = v.accessible(depart, LOIN_DE_LA_MER, true, |_| false)?;
    let m_but = {
        let m = maille_de(a);
        let praticable = v.noeud(m).is_some() && v.ouverte(m, &mut Table::default());
        if praticable { m } else { v.accessible(voulu, LOIN_DE_LA_MER, g.engin, |_| false)? }
    };
    let dans_la_maille = maille_de(a) == m_but;
    let arrivee = if dans_la_maille { voulu } else { milieu(m_but) };
    let (n_depart, n_but) = (v.noeud(m_depart)?, v.noeud(m_but)?);
    let noeuds = astar(&mut v, n_depart, n_but)?;
    // Points : le départ, chaque nœud, l'arrivée.
    let mut points = vec![depart];
    if maille_de(de) != m_depart {
        points.push(milieu(m_depart));
    }
    let n = noeuds.len();
    points.extend(noeuds.iter().enumerate().filter(|(k, _)| *k > 0 && k + 1 < n).map(|(_, x)| x.milieu()));
    points.push(arrivee);
    let mut points = tendre(&mut v, &points);
    points = tendre(&mut v, &points);
    if !dans_la_maille && g.engin {
        points.push(voulu);
    }
    Some(points.into_iter().skip(1).map(position).collect())
}

/// Plus court chemin de `de` à `a`, nœuds compris.
fn astar(v: &mut Vue, de: Noeud, a: Noeud) -> Option<Vec<Noeud>> {
    let but = a.milieu();
    let mut connus: Table<Noeud, (f64, Noeud, bool)> = Table::default();
    let mut file = BinaryHeap::from([Reverse((Cout(distance(de.milieu(), but)), de))]);
    connus.insert(de, (0.0, de, false));
    let mut voisins = Vec::with_capacity(200);
    let mut developpes = 0;
    while let Some(Reverse((_, n))) = file.pop() {
        let Some(x) = connus.get_mut(&n).filter(|x| !x.2) else { continue };
        x.2 = true;
        let cout = x.0;
        if n == a {
            let mut chemin = vec![n];
            let mut n = n;
            while n != de {
                n = connus[&n].1;
                chemin.push(n);
            }
            chemin.reverse();
            return Some(chemin);
        }
        developpes += 1;
        if developpes > NOEUDS_MAX {
            return None;
        }
        v.voisins(n, &mut voisins);
        for &(w, c) in &voisins {
            let total = cout + c;
            let meilleur = connus.get(&w).is_none_or(|x| !x.2 && total < x.0);
            if meilleur {
                connus.insert(w, (total, n, false));
                file.push(Reverse((Cout(total + distance(w.milieu(), but)), w)));
            }
        }
    }
    None
}

/// Retire les points que la ligne droite rend inutiles : de chaque point gardé, le plus lointain
/// qu'on atteint sans payer plus que par les points intermédiaires.
fn tendre(v: &mut Vue, points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    // Coût cumulé par les points ; un segment que la mesure refuse (le départ d'un navire
    // échoué) compte à plein tarif.
    let mut cumul = vec![0.0f64];
    for (k, w) in points.windows(2).enumerate() {
        let c = v.ligne(w[0], w[1], k == 0).unwrap_or_else(|| distance(w[0], w[1]) * SERRE);
        cumul.push(cumul[k] + c);
    }
    let mut garde = vec![points[0]];
    let mut i = 0;
    while i + 1 < points.len() {
        let mut droit = |j: usize| {
            j == i + 1
                || v.ligne(points[i], points[j], i == 0).is_some_and(|c| c <= (cumul[j] - cumul[i]) * 1.000_001 + 0.01)
        };
        // Au galop, puis par dichotomie entre le dernier bon et le premier refusé.
        let (mut bon, mut saut) = (i + 1, 1);
        let mut refuse = points.len();
        while bon + saut < points.len() {
            if droit(bon + saut) {
                bon += saut;
                saut *= 2;
            } else {
                refuse = bon + saut;
                break;
            }
        }
        if refuse == points.len() && bon + 1 < points.len() && droit(points.len() - 1) {
            bon = points.len() - 1;
        }
        while bon + 1 < refuse {
            let j = (bon + refuse) / 2;
            if droit(j) {
                bon = j;
            } else {
                refuse = j;
            }
        }
        garde.push(points[bon]);
        i = bon;
    }
    garde
}

#[cfg(test)]
mod tests {
    use super::super::carte::Mailles;
    use super::*;

    const N: usize = COTE * COTE;

    fn t(ix: i32, iy: i32) -> TileId {
        TileId { ix, iy }
    }

    fn navire() -> Gabarit {
        Gabarit { sonde: sonde_pour(6.8), ecart: 2, engin: false }
    }

    fn engin() -> Gabarit {
        Gabarit { sonde: sonde_pour(1.3), ecart: 0, engin: true }
    }

    fn longueur(de: Pos, route: &[Pos]) -> f32 {
        std::iter::once(de).chain(route.iter().copied()).zip(route).map(|(a, b)| a.distance(*b)).sum()
    }

    /// Une côte de 5 tiles fermées, du sud au nord : il faut en faire le tour.
    fn cap() -> CarteMarine {
        CarteMarine::a_la_main([], &[t(100, 6798), t(100, 6799), t(100, 6800), t(100, 6801), t(100, 6802)])
    }

    #[test]
    fn tout_droit_quand_la_voie_est_libre() {
        let (c, a) = (cap(), Pos::new(95, 6800, 0.0, 0.0));
        let b = Pos::new(97, 6812, 10.0, 20.0);
        assert!(libre(&c, navire(), a, b));
        assert_eq!(chercher(&c, navire(), a, b), Some(vec![b]));
        assert!(!libre(&c, navire(), a, Pos::new(105, 6800, 0.0, 0.0)));
    }

    #[test]
    fn contourne_la_terre() {
        let (c, a, b) = (cap(), Pos::new(95, 6800, 0.0, 0.0), Pos::new(105, 6800, 0.0, 0.0));
        let r = chercher(&c, navire(), a, b).unwrap();
        assert_eq!(*r.last().unwrap(), b);
        // Aucun segment ne touche la côte, et le détour est court : par un bout ou l'autre.
        for (p, q) in std::iter::once(a).chain(r.iter().copied()).zip(r.iter().copied()) {
            assert!(libre(&c, navire(), p, q), "{p:?} → {q:?}");
        }
        let l = longueur(a, &r);
        assert!((10_000.0..14_000.0).contains(&l), "{l} m, {r:?}");
        assert!(r.len() <= 4, "tendue : {r:?}");
        assert_eq!(chercher(&c, navire(), a, b), Some(r), "même demande, même route");
    }

    /// Un mur de terre d'ouest en est, percé d'un chenal de 4 mailles profond de 3 m, et plus
    /// loin d'un chenal de 12 mailles profond.
    fn chenaux() -> CarteMarine {
        let mut cotes: Vec<(TileId, Mailles)> = Vec::new();
        let mut fermees = Vec::new();
        for ix in 80..130 {
            let fond = |x: usize| match (ix, x) {
                (100, 8..12) => super::super::carte::sonde(300),
                (110, 4..16) => PROFONDE,
                _ => TERRE,
            };
            if ix == 100 || ix == 110 {
                cotes.push((t(ix, 6800), std::array::from_fn::<u8, N, _>(|k| fond(k % COTE))));
            } else {
                fermees.push(t(ix, 6800));
            }
        }
        CarteMarine::a_la_main(cotes, &fermees)
    }

    #[test]
    fn chacun_selon_son_tirant_d_eau() {
        let (a, b) = (Pos::new(100, 6795, 0.0, 0.0), Pos::new(100, 6805, 0.0, 0.0));
        // L'engin prend le petit chenal, tout droit ; le navire, le grand, dix tiles plus loin.
        let c = chenaux();
        assert!((longueur(a, &chercher(&c, engin(), a, b).unwrap()) - 10_000.0).abs() < 50.0);
        let r = chercher(&c, navire(), a, b).unwrap();
        assert!(longueur(a, &r) > 20_000.0, "{r:?}");
        // Au milieu du chenal, pas contre son bord.
        let dans = r.iter().filter(|p| p.tile == t(110, 6800)).all(|p| p.local[0].abs() < 260.0);
        assert!(dans, "{r:?}");
    }

    /// Un fleuve de 150 m de large et de 10 m d'eau, sur trois tiles, entre des terres : un navire le remonte et y
    /// mouille ; un plus gros reste en mer.
    #[test]
    fn un_navire_remonte_un_fleuve() {
        let lit: Mailles = std::array::from_fn(|k| match k / COTE {
            9..12 => super::super::carte::sonde(1_000),
            _ => TERRE,
        });
        let mut terres: Vec<TileId> = (101..105).flat_map(|ix| [t(ix, 6799), t(ix, 6801)]).collect();
        terres.push(t(104, 6800));
        let fleuves: HashMap<TileId, i32> = (101..104).map(|ix| (t(ix, 6800), 1_000)).collect();
        let c = CarteMarine::avec_fleuves((101..104).map(|ix| (t(ix, 6800), lit)), &terres, fleuves);
        let (mer, ville) = (Pos::new(95, 6800, 0.0, 0.0), Pos::new(103, 6800, 100.0, 25.0));
        let r = chercher(&c, navire(), mer, ville).unwrap();
        assert_eq!(*r.last().unwrap(), ville);
        assert!((longueur(mer, &r) - 8_100.0).abs() < 100.0, "{r:?}");
        let quai = mouillage(&c, navire(), Pos::new(103, 6800, 100.0, 300.0), &[], 50.0).unwrap();
        assert!(quai.tile == t(103, 6800) && quai.local[1] < 100.0, "dans le chenal, pas au large : {quai:?}");
        let gros = Gabarit { sonde: sonde_pour(12.0), ..navire() };
        let fin = *chercher(&c, gros, mer, ville).unwrap().last().unwrap();
        assert!(c.fleuve(fin.tile).is_none(), "en mer, au plus près : {fin:?}");
    }

    #[test]
    fn un_navire_s_arrete_au_large_un_engin_va_a_la_greve() {
        // Une tile dont la moitié nord est à terre, puis 500 m d'estran au sud ; au nord, des terres.
        let m: Mailles = std::array::from_fn(|k| if k / COTE >= 10 { TERRE } else { DECOUVRE });
        let terres: Vec<TileId> =
            (95..=105).flat_map(|x| [t(x, 6800), t(x, 6801)]).filter(|&x| x != t(100, 6800)).collect();
        let c = CarteMarine::a_la_main([(t(100, 6800), m)], &terres);
        let (a, plage) = (Pos::new(100, 6790, 0.0, 0.0), Pos::new(100, 6800, 0.0, 30.0));
        let r = chercher(&c, engin(), a, plage).unwrap();
        assert_eq!(*r.last().unwrap(), plage, "jusqu'au point demandé, même à terre");
        let r = chercher(&c, navire(), a, plage).unwrap();
        let fin = *r.last().unwrap();
        assert!(fin.tile.iy < 6800 && fin.distance(plage) < 2_000.0, "au plus près, en eau sûre : {fin:?}");
        // Échoué sur l'estran, l'engin se dégage et repart au large.
        let r = chercher(&c, engin(), plage, a).unwrap();
        assert_eq!(*r.last().unwrap(), a);
    }

    #[test]
    fn un_bassin_ferme_n_est_pas_un_but() {
        // Un étang d'eau profonde au milieu des terres : le navire va au plus près, en mer.
        let m: Mailles = std::array::from_fn(|k| {
            if (5..10).contains(&(k % COTE)) && (5..10).contains(&(k / COTE)) { PROFONDE } else { TERRE }
        });
        let c = CarteMarine::a_la_main([(t(100, 6800), m)], &[t(99, 6800), t(101, 6800), t(100, 6801)]);
        let (a, etang) = (Pos::new(100, 6790, 0.0, 0.0), Pos::new(100, 6800, -120.0, -120.0));
        let r = chercher(&c, navire(), a, etang).unwrap();
        assert!(r.last().unwrap().tile.iy < 6800, "{r:?}");
        // D'une zone de projection à l'autre : pas de route.
        assert_eq!(chercher(&c, navire(), a, Pos::new(3000, 2000, 0.0, 0.0)), None);
    }

    /// La maille trouvée est la plus proche de toutes, quoi qu'il y ait autour : une côte découpée au hasard, des étangs,
    /// des terres, des places prises.
    #[test]
    fn la_maille_accessible_est_la_plus_proche() {
        let au_hasard = |ix: i32, iy: i32, k: usize| {
            let (x, y) = (ix * COTE as i32 + (k % COTE) as i32, iy * COTE as i32 + (k / COTE) as i32);
            let h = beta1_common::rng::hash3((x / 6) as u64, (y / 6) as u64, 7);
            if h % 5 < 3 { PROFONDE } else { TERRE }
        };
        let cotes = (100..104).flat_map(|ix| (6800..6804).map(move |iy| (ix, iy)));
        let cotes = cotes.map(|(ix, iy)| (t(ix, iy), std::array::from_fn::<u8, N, _>(|k| au_hasard(ix, iy, k))));
        let terres: Vec<TileId> = (98..104).flat_map(|ix| [t(ix, 6804), t(ix, 6805)]).chain([t(99, 6803)]).collect();
        let c = CarteMarine::a_la_main(cotes, &terres);
        let (loin, prise) = (90, metres(Pos::new(101, 6799, 0.0, 400.0)));
        let exclues = |m: [f64; 2]| distance(prise, m) < 700.0;
        for k in 0..24i32 {
            let p = metres(Pos::new(
                100 + k % 4,
                6801 + k % 5,
                (37 * k % 900) as f32 - 450.0,
                (53 * k % 900) as f32 - 450.0,
            ));
            for (g, serree) in [(navire(), false), (navire(), true), (engin(), true)] {
                let mut v = Vue::new(&c, g);
                let o = ((p[0] / MAILLE).floor() as i64, (p[1] / MAILLE).floor() as i64);
                // Toutes, de la plus proche à la plus lointaine ; à égalité, l'anneau le plus petit.
                let cles = (-loin..=loin).flat_map(|x| (-loin..=loin).map(move |y| (x, y)));
                let mut toutes: Vec<(f64, i64, Maille)> = cles
                    .map(|(x, y)| (distance(p, milieu((o.0 + x, o.1 + y))), x.abs().max(y.abs()), (o.0 + x, o.1 + y)))
                    .filter(|x| x.0 < (loin - 1) as f64 * MAILLE)
                    .collect();
                toutes.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
                let convient = |v: &mut Vue, m: Maille| {
                    let assez = serree || v.fond(m).1 >= PRES || matches!(v.noeud(m), Some(Noeud::Large(..)));
                    v.noeud(m).is_some() && assez && !exclues(milieu(m)) && v.ouverte(m, &mut Table::default())
                };
                let attendue = toutes.into_iter().map(|x| x.2).find(|&m| convient(&mut v, m));
                assert_eq!(v.accessible(p, loin, serree, exclues), attendue, "{k}, {g:?}, {serree}");
                assert!(attendue.is_some(), "{k} : la mer est à moins de 3 km");
            }
        }
    }

    #[test]
    fn mouillages_espaces() {
        let c = cap();
        let voulu = Pos::new(100, 6800, 0.0, 0.0);
        let p = mouillage(&c, navire(), voulu, &[], 600.0).unwrap();
        assert!(c.sonde(p) == PROFONDE && p.distance(voulu) < 1_500.0);
        let q = mouillage(&c, navire(), voulu, &[p], 600.0).unwrap();
        assert!(q.distance(p) >= 600.0 && c.sonde(q) == PROFONDE);
        let libre = Pos::new(90, 6800, 12.0, 34.0);
        assert_eq!(mouillage(&c, navire(), libre, &[], 600.0), Some(libre), "déjà sûr : là où il est demandé");
    }
}
