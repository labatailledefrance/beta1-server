//! Ce qu'un zombie voit des humains autour de lui : les plus proches, dans sa portée et son cône
//! (A-01, P-02).
//!
//! Les humains à portée d'une tile y sont rangés en **arbre k-d** ([`Humains`]), refait à chaque tick : il
//! coupe la foule en deux, puis encore en deux, et une recherche ne descend que dans les moitiés assez
//! proches. Comme l'index d'une base de données : on ne parcourt plus toute la table à chaque requête. Le
//! coût d'un regard ne dépend plus ni du nombre d'humains ni de la distance de vue.
//!
//! L'arbre ne change pas ce qui est trouvé, seulement ce qu'il en coûte : l'ordre est total (distance, puis
//! rang), le même quel que soit le nombre de threads.

/// Humains au plus dans une feuille de l'arbre : en dessous, les lire tous coûte moins que de descendre.
const FEUILLE: usize = 8;
/// Marge du tri des boîtes contre le cône (m) : un arrondi ne cache personne.
const MARGE: f32 = 0.01;

/// Un humain, vu d'une tile.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    /// Où il est, depuis le centre de la tile (m).
    en: [f32; 2],
    /// Éclairé par un projecteur (A-11).
    eclaire: bool,
    /// Son rang dans la liste d'origine.
    rang: u32,
}

/// Une boîte de l'arbre : les points `debut..fin`, et ses deux moitiés si elle est coupée.
#[derive(Debug, Clone, Copy)]
struct Boite {
    bas: [f32; 2],
    haut: [f32; 2],
    debut: usize,
    fin: usize,
    /// Rang de la première moitié, la seconde suit ; 0 : une feuille.
    moities: usize,
}

/// Regard d'un zombie.
#[derive(Debug, Clone, Copy)]
pub(super) struct Regard {
    /// Où il est, depuis le centre de la tile (m).
    pub de: [f32; 2],
    /// Jusqu'où il voit qui est dans le noir, puis qui est éclairé (m).
    pub portees: [f32; 2],
    /// Son cône ; `None` : il voit tout autour.
    pub cone: Option<Cone>,
}

/// Cône de vision d'un zombie en errance.
#[derive(Debug, Clone, Copy)]
pub(super) struct Cone {
    /// Direction du regard (unitaire).
    pub vers: [f32; 2],
    /// Cosinus de son demi-angle.
    pub cos: f32,
    /// Distance (m) sous laquelle il sent une proie hors du cône.
    pub odorat: f32,
}

impl Cone {
    /// Le point `d` (m, depuis le zombie), à `dist` m, est dans le cône, ou assez près pour être senti.
    fn contient(&self, d: [f32; 2], dist: f32) -> bool {
        dist <= self.odorat || d[0] * self.vers[0] + d[1] * self.vers[1] >= self.cos * dist
    }

    /// Toute la boîte de coins `coins` (m, depuis le zombie) est hors du cône : du mauvais côté de l'un de
    /// ses bords. Un cône de plus d'un demi-tour n'est pas convexe : il n'écarte rien.
    fn ecarte(&self, coins: [[f32; 2]; 4]) -> bool {
        if self.cos < 0.0 {
            return false;
        }
        let ([x, y], c, s) = (self.vers, self.cos, (1.0 - self.cos * self.cos).max(0.0).sqrt());
        let (gauche, droite) = ([x * c - y * s, x * s + y * c], [x * c + y * s, y * c - x * s]);
        let cote = |bord: [f32; 2], v: [f32; 2]| bord[0] * v[1] - bord[1] * v[0];
        coins.iter().all(|&v| cote(gauche, v) > MARGE) || coins.iter().all(|&v| cote(droite, v) < -MARGE)
    }
}

/// Humains à portée d'une tile, en arbre k-d.
#[derive(Debug, Default)]
pub(super) struct Humains {
    points: Vec<Point>,
    boites: Vec<Boite>,
}

impl Humains {
    /// Range ces humains : où ils sont depuis le centre de la tile (m), et s'ils sont éclairés.
    pub fn new(humains: impl IntoIterator<Item = ([f32; 2], bool)>) -> Humains {
        let points = (0u32..).zip(humains).map(|(rang, (en, eclaire))| Point { en, eclaire, rang });
        let mut h = Humains { points: points.collect(), boites: Vec::new() };
        if h.points.is_empty() {
            return h;
        }
        h.boites.push(Boite { bas: [0.0; 2], haut: [0.0; 2], debut: 0, fin: h.points.len(), moities: 0 });
        let mut k = 0;
        while k < h.boites.len() {
            let Boite { debut, fin, .. } = h.boites[k];
            let points = &mut h.points[debut..fin];
            let (mut bas, mut haut) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
            for p in points.iter() {
                for a in 0..2 {
                    (bas[a], haut[a]) = (bas[a].min(p.en[a]), haut[a].max(p.en[a]));
                }
            }
            let mut moities = 0;
            if points.len() > FEUILLE {
                // À la médiane, sur le côté le plus long.
                let a = usize::from(haut[1] - bas[1] > haut[0] - bas[0]);
                let milieu = points.len() / 2;
                points.select_nth_unstable_by(milieu, |p, q| p.en[a].total_cmp(&q.en[a]).then(p.rang.cmp(&q.rang)));
                moities = h.boites.len();
                for (debut, fin) in [(debut, debut + milieu), (debut + milieu, fin)] {
                    h.boites.push(Boite { bas: [0.0; 2], haut: [0.0; 2], debut, fin, moities: 0 });
                }
            }
            h.boites[k] = Boite { bas, haut, debut, fin, moities };
            k += 1;
        }
        h
    }

    /// Les `n` humains les plus proches que voit ce regard, sans compter ce qui coupe la vue : (carré de la
    /// distance, rang), du plus proche au plus loin, dans `vus`, vidé d'abord.
    pub fn plus_proches(&self, r: &Regard, n: usize, vus: &mut Vec<(f32, u32)>) {
        vus.clear();
        if !self.boites.is_empty() && n > 0 {
            self.descendre(0, r, n, vus);
        }
    }

    fn descendre(&self, k: usize, r: &Regard, n: usize, vus: &mut Vec<(f32, u32)>) {
        let b = &self.boites[k];
        let portee = r.portees[0].max(r.portees[1]);
        let borne = if vus.len() == n { vus[n - 1].0 } else { portee * portee };
        let d2 = b.distance2(r.de);
        if d2 > borne || r.cone.is_some_and(|c| d2 > c.odorat * c.odorat && c.ecarte(b.coins(r.de))) {
            return;
        }
        if b.moities == 0 {
            for p in &self.points[b.debut..b.fin] {
                let d = [p.en[0] - r.de[0], p.en[1] - r.de[1]];
                let d2 = d[0] * d[0] + d[1] * d[1];
                let portee = r.portees[usize::from(p.eclaire)];
                if d2 > portee * portee || r.cone.is_some_and(|c| !c.contient(d, d2.sqrt())) {
                    continue;
                }
                let place = vus.partition_point(|v| v.0.total_cmp(&d2).then(v.1.cmp(&p.rang)).is_lt());
                if place < n {
                    vus.truncate(n - 1);
                    vus.insert(place, (d2, p.rang));
                }
            }
            return;
        }
        // La moitié la plus proche d'abord : l'autre a une chance de ne plus servir.
        let (g, d) = (b.moities, b.moities + 1);
        let ordre = if self.boites[d].distance2(r.de) < self.boites[g].distance2(r.de) { [d, g] } else { [g, d] };
        for k in ordre {
            self.descendre(k, r, n, vus);
        }
    }
}

impl Boite {
    /// Carré de la distance de `p` à la boîte (m²), nul dedans.
    fn distance2(&self, p: [f32; 2]) -> f32 {
        let d = [0, 1].map(|a| p[a] - p[a].clamp(self.bas[a], self.haut[a]));
        d[0] * d[0] + d[1] * d[1]
    }

    /// Ses coins, depuis `p` (m).
    fn coins(&self, p: [f32; 2]) -> [[f32; 2]; 4] {
        let (b, h) = (self.bas, self.haut);
        [[b[0], b[1]], [h[0], b[1]], [b[0], h[1]], [h[0], h[1]]].map(|c| [c[0] - p[0], c[1] - p[1]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::rng::{hash3, uniform};

    /// Les mêmes, en les lisant tous.
    fn un_par_un(h: &[([f32; 2], bool)], r: &Regard, n: usize) -> Vec<(f32, u32)> {
        let mut v: Vec<(f32, u32)> = (0u32..)
            .zip(h)
            .filter_map(|(rang, &(p, eclaire))| {
                let d = [p[0] - r.de[0], p[1] - r.de[1]];
                let d2 = d[0] * d[0] + d[1] * d[1];
                let portee = r.portees[usize::from(eclaire)];
                let vu = d2 <= portee * portee && r.cone.is_none_or(|c| c.contient(d, d2.sqrt()));
                vu.then_some((d2, rang))
            })
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        v.truncate(n);
        v
    }

    #[test]
    fn l_arbre_trouve_les_memes_que_la_lecture_de_tous() {
        let u = |a: u64, b: u64| uniform(hash3(7, a, b));
        let mut vus = Vec::new();
        let mut trouves = 0;
        for essai in 0..300u64 {
            // De personne à une foule : éparse, en groupes serrés, ou tous au même endroit.
            let n = [0, 1, 8, 9, 60, 700][essai as usize % 6];
            let etale = [1300.0, 30.0, 0.0][essai as usize / 6 % 3];
            let h: Vec<([f32; 2], bool)> = (0..n)
                .map(|k| {
                    let groupe = [u(essai, 90_000 + k % 5) * 1600.0 - 800.0, u(essai, 91_000 + k % 5) * 1600.0 - 800.0];
                    let p = [0, 1].map(|a| groupe[a] + (u(essai, 2 * k + a as u64) - 0.5) * etale);
                    (p, k % 7 == 0)
                })
                .collect();
            let arbre = Humains::new(h.iter().copied());
            for q in 0..20u64 {
                let x = |k: u64| u(essai + 1000, q * 10 + k);
                let a = x(2) * std::f32::consts::TAU;
                let cos = [0.5, 0.0, -0.5, 1.0][q as usize % 4];
                let r = Regard {
                    de: [x(0) * 1000.0 - 500.0, x(1) * 1000.0 - 500.0],
                    portees: [x(3) * 400.0, 800.0],
                    cone: (q % 5 != 0).then_some(Cone { vers: [a.cos(), a.sin()], cos, odorat: 10.0 }),
                };
                arbre.plus_proches(&r, 4, &mut vus);
                assert_eq!(vus, un_par_un(&h, &r, 4), "essai {essai}, regard {q}");
                trouves += vus.len();
            }
        }
        assert!(trouves > 1000, "{trouves}");
    }

    #[test]
    fn a_egale_distance_le_premier_de_la_liste() {
        let h: Vec<([f32; 2], bool)> = (0..40).map(|k| ([if k % 2 == 0 { 50.0 } else { -50.0 }, 0.0], false)).collect();
        let r = Regard { de: [0.0; 2], portees: [100.0; 2], cone: None };
        let mut vus = Vec::new();
        Humains::new(h).plus_proches(&r, 4, &mut vus);
        assert_eq!(vus.iter().map(|v| v.1).collect::<Vec<_>>(), [0, 1, 2, 3]);
    }
}
