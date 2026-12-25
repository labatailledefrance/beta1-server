//! Géométrie du réseau ferré : où mènent les voies, où est un point le long de l'une d'elles, quelles gares y ont un
//! quai, où tient un train.

use std::collections::BTreeMap;

use bevy::prelude::Resource;

use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::protocol::Assise;
use beta1_common::rails::{NatureVoie, Niveau, Point, QUANT, Rails, Voie, point, pos};

use crate::energie::Source;

/// Distance où l'on relève la direction d'une voie à son bout (m) : plus longue que ses défauts de tracé.
const MIRE: f32 = 15.0;
/// Cosinus de l'angle au plus que fait une voie avec la suivante : au-delà, c'est l'aiguillage pris à l'envers.
const COS_AIGUILLAGE: f32 = 0.3;

/// Une voie prise dans un sens : `vers`, de son nœud de départ à son nœud d'arrivée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Passage {
    /// Voie (indice dans `rails.bin`).
    pub voie: u32,
    /// Dans le sens de la voie.
    pub vers: bool,
}

impl Passage {
    /// La même voie, dans l'autre sens.
    pub fn retour(self) -> Passage {
        Passage { vers: !self.vers, ..self }
    }
}

/// Quai d'une gare : la voie où les trains s'arrêtent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Halte {
    /// Voie.
    pub voie: u32,
    /// Distance au nœud de départ de la voie (m).
    pub avance: f32,
}

/// Où est un train : les voies qu'il couvre, et celles qu'il a devant lui.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Convoi {
    /// Voies, bout à bout, dans le sens de sa marche ; la première porte sa queue.
    pub parcours: Vec<Passage>,
    /// Où est sa tête, depuis le début de la première (m).
    pub tete: f32,
}

crate::etat::format::sauver_struct!(Passage { voie, vers });
crate::etat::format::sauver_struct!(Convoi { parcours, tete });

/// Une voie mesurée une fois pour toutes.
#[derive(Debug, Clone)]
struct Mesure {
    /// Distance de chacun de ses points à son nœud de départ (m), nœuds compris.
    cumuls: Vec<f32>,
    /// Sa direction au départ et à l'arrivée, dans son sens.
    caps: [[f32; 2]; 2],
    /// D'où vient son courant (indice dans [`Reseau::sources`]).
    source: u32,
}

/// Le réseau de la publication, sans rien de l'état du monde ; vide si elle n'en a pas.
#[derive(Resource, Debug, Clone, Default)]
pub struct Reseau {
    rails: Rails,
    mesures: Vec<Mesure>,
    /// Voies qui partent de chaque nœud.
    sorties: Vec<Vec<Passage>>,
    /// Voies qui passent dans chaque tile.
    par_tile: BTreeMap<TileId, Vec<u32>>,
    /// Sources du courant de ses voies, chacune une fois.
    sources: Vec<Source>,
    /// Quai des gares qui en ont un, par l'indice de leur lieu.
    haltes: BTreeMap<u32, Halte>,
}

/// Vecteur de `a` à `b` (m).
fn vecteur(a: Point, b: Point) -> [f64; 2] {
    let d = |k: usize| f64::from(b[k] - a[k]) / f64::from(QUANT);
    [d(0), d(1)]
}

/// Le `k`-ième point d'une voie, nœuds compris.
fn sommet(rails: &Rails, v: &Voie, k: usize) -> Point {
    let noeud = |n: u32| rails.noeuds()[n as usize];
    match k {
        0 => noeud(v.de),
        k => v.points.get(k - 1).copied().unwrap_or_else(|| noeud(v.a)),
    }
}

/// Tiles que touche le rectangle de coins `a` et `b`.
fn tiles(a: Pos, b: Pos) -> impl Iterator<Item = TileId> {
    let (x, y) = ([a.tile.ix, b.tile.ix], [a.tile.iy, b.tile.iy]);
    let xs = x[0].min(x[1])..=x[0].max(x[1]);
    xs.flat_map(move |ix| (y[0].min(y[1])..=y[0].max(y[1])).map(move |iy| TileId { ix, iy }))
}

impl Reseau {
    /// Mesure le réseau ; `source` : d'où vient le courant en un point.
    pub fn new(rails: Rails, source: impl Fn(Pos) -> Source + Sync) -> Reseau {
        let mut sorties = vec![Vec::new(); rails.noeuds().len()];
        let mut par_tile: BTreeMap<TileId, Vec<u32>> = BTreeMap::new();
        let mut mesures = Vec::with_capacity(rails.voies().len());
        for (k, v) in rails.voies().iter().enumerate() {
            let voie = k as u32;
            sorties[v.de as usize].push(Passage { voie, vers: true });
            sorties[v.a as usize].push(Passage { voie, vers: false });
            let ligne: Vec<Point> = rails.ligne(v).collect();
            let mut cumuls = Vec::with_capacity(ligne.len());
            let mut total = 0.0f64;
            cumuls.push(0.0);
            for p in ligne.windows(2) {
                let d = vecteur(p[0], p[1]);
                total += d[0].hypot(d[1]);
                cumuls.push(total as f32);
                for t in tiles(pos(p[0]), pos(p[1])) {
                    let ici = par_tile.entry(t).or_default();
                    if ici.last() != Some(&voie) {
                        ici.push(voie);
                    }
                }
            }
            mesures.push(Mesure { cumuls, caps: [[0.0; 2]; 2], source: 0 });
        }
        let mut r = Reseau { rails, mesures, sorties, par_tile, ..Reseau::default() };
        r.orienter();
        r.alimenter(source);
        r
    }

    /// Relève la direction de chaque voie à ses deux bouts.
    fn orienter(&mut self) {
        for k in 0..self.mesures.len() {
            let p = Passage { voie: k as u32, vers: true };
            let l = self.longueur(p.voie);
            let cap = |de: f32, a: f32| {
                let v = self.point(p, de).0.vector_to(self.point(p, a).0);
                let n = v[0].hypot(v[1]).max(1e-3);
                [v[0] / n, v[1] / n]
            };
            self.mesures[k].caps = [cap(0.0, MIRE.min(l)), cap((l - MIRE).max(0.0), l)];
        }
    }

    /// Relève la source du courant de chaque voie, en son milieu. Chercher la commune d'un point les parcourt
    /// toutes : à plusieurs threads.
    fn alimenter(&mut self, source: impl Fn(Pos) -> Source + Sync) {
        let milieux: Vec<Pos> = (0..self.mesures.len() as u32)
            .map(|voie| self.point(Passage { voie, vers: true }, self.longueur(voie) / 2.0).0)
            .collect();
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let part = milieux.len().div_ceil(threads).max(1);
        let trouvees: Vec<Source> = std::thread::scope(|s| {
            let source = &source;
            let parts: Vec<_> = milieux
                .chunks(part)
                .map(|m| s.spawn(move || m.iter().map(|&p| source(p)).collect::<Vec<Source>>()))
                .collect();
            parts.into_iter().flat_map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
        });
        let mut sources = trouvees.clone();
        sources.sort_unstable();
        sources.dedup();
        for (m, s) in self.mesures.iter_mut().zip(&trouvees) {
            m.source = sources.binary_search(s).map_or(0, |k| k as u32);
        }
        self.sources = sources;
    }

    /// Donne leur quai aux gares : la voie la plus proche, à moins de la portée de chacune.
    pub fn rattacher(&mut self, gares: impl Iterator<Item = (u32, Pos, f32)>) {
        let halte = |(k, p, portee): (u32, Pos, f32)| {
            let (voie, avance, _) = self.proches(p, portee).into_iter().min_by(|a, b| a.2.total_cmp(&b.2))?;
            Some((k, Halte { voie, avance }))
        };
        self.haltes = gares.filter_map(halte).collect();
    }

    /// Quais des gares, par l'indice de leur lieu.
    pub fn haltes(&self) -> &BTreeMap<u32, Halte> {
        &self.haltes
    }

    /// Nombre de voies.
    pub fn voies(&self) -> usize {
        self.mesures.len()
    }

    /// Longueur d'une voie (m).
    pub fn longueur(&self, voie: u32) -> f32 {
        self.mesures[voie as usize].cumuls.last().copied().unwrap_or(0.0)
    }

    /// Voie de service : gare, triage, embranchement.
    pub fn de_service(&self, voie: u32) -> bool {
        self.rails.voies()[voie as usize].nature == NatureVoie::Service
    }

    /// Voie posée au sol : ni sur un pont, ni en tunnel.
    pub fn au_sol(&self, voie: u32) -> bool {
        self.rails.voies()[voie as usize].niveau == Niveau::Sol
    }

    /// Sources du courant des voies, chacune une fois.
    pub fn sources(&self) -> &[Source] {
        &self.sources
    }

    /// D'où vient le courant d'une voie (indice dans [`Reseau::sources`]).
    pub fn source(&self, voie: u32) -> usize {
        self.mesures[voie as usize].source as usize
    }

    /// Distance au début de `p` d'un point à `avance` m du nœud de départ de sa voie, et l'inverse.
    pub fn le_long(&self, p: Passage, avance: f32) -> f32 {
        if p.vers { avance } else { self.longueur(p.voie) - avance }
    }

    /// Le point à `d` m du début de `p`, et ce qui y porte la voie.
    pub fn point(&self, p: Passage, d: f32) -> (Pos, Assise) {
        let v = &self.rails.voies()[p.voie as usize];
        let cumuls = &self.mesures[p.voie as usize].cumuls;
        let d = self.le_long(p, d).clamp(0.0, self.longueur(p.voie));
        let k = cumuls.partition_point(|c| *c <= d).clamp(1, cumuls.len() - 1);
        let (a, b) = (sommet(&self.rails, v, k - 1), sommet(&self.rails, v, k));
        let part = (d - cumuls[k - 1]) / (cumuls[k] - cumuls[k - 1]).max(1e-6);
        let u = vecteur(a, b).map(|x| x as f32 * part);
        let assise = match v.niveau {
            Niveau::Sol => Assise::Sol,
            Niveau::Tunnel => Assise::Tunnel,
            Niveau::Pont => {
                let z = |k: usize| v.altitudes.get(k).map_or(0.0, |z| f32::from(*z));
                Assise::Tablier((z(k - 1) + (z(k) - z(k - 1)) * part).round() as i16)
            }
        };
        (pos(a).offset(u), assise)
    }

    /// Voies qui passent à moins de `rayon` m de `p` : leur point le plus proche (distance à leur nœud de départ), et
    /// à quelle distance il est.
    pub fn proches(&self, p: Pos, rayon: f32) -> Vec<(u32, f32, f32)> {
        let Some(ici) = point(p) else { return Vec::new() };
        let n = (rayon / TILE_SIZE).ceil() as i32;
        let t = p.normalized().tile;
        let autour = (-n..=n).flat_map(|x| (-n..=n).map(move |y| TileId { ix: t.ix + x, iy: t.iy + y }));
        let mut voies: Vec<u32> = autour.filter_map(|t| self.par_tile.get(&t)).flatten().copied().collect();
        voies.sort_unstable();
        voies.dedup();
        let proche = |voie: u32| {
            let v = &self.rails.voies()[voie as usize];
            let cumuls = &self.mesures[voie as usize].cumuls;
            let du_segment = |k: usize| {
                let (a, b) = (sommet(&self.rails, v, k - 1), sommet(&self.rails, v, k));
                let (u, w) = (vecteur(a, b), vecteur(a, ici));
                let carre = (u[0] * u[0] + u[1] * u[1]).max(1e-9);
                let part = ((u[0] * w[0] + u[1] * w[1]) / carre).clamp(0.0, 1.0);
                let d = (w[0] - u[0] * part).hypot(w[1] - u[1] * part) as f32;
                (voie, cumuls[k - 1] + (cumuls[k] - cumuls[k - 1]) * part as f32, d)
            };
            (1..cumuls.len()).map(du_segment).min_by(|a, b| a.2.total_cmp(&b.2)).filter(|x| x.2 <= rayon)
        };
        voies.into_iter().filter_map(proche).collect()
    }

    /// Direction d'un passage à son début, ou à sa fin.
    fn cap(&self, p: Passage, fin: bool) -> [f32; 2] {
        let caps = &self.mesures[p.voie as usize].caps;
        if p.vers { caps[usize::from(fin)] } else { caps[usize::from(!fin)].map(|x| -x) }
    }

    /// Où mène un passage, sans rebrousser chemin : les voies suivantes, et de combien chacune le prolonge (cosinus).
    fn embranchements(&self, p: Passage) -> impl Iterator<Item = (Passage, f32)> + '_ {
        let v = &self.rails.voies()[p.voie as usize];
        let fin = if p.vers { v.a } else { v.de };
        let cap = self.cap(p, true);
        let suivantes = self.sorties[fin as usize].iter().filter(move |s| **s != p.retour());
        suivantes.filter_map(move |&s| {
            let c = self.cap(s, false);
            let cos = cap[0] * c[0] + cap[1] * c[1];
            (cos >= COS_AIGUILLAGE).then_some((s, cos))
        })
    }

    /// Les voies que l'on peut prendre au bout de `p`.
    pub fn suites(&self, p: Passage) -> impl Iterator<Item = Passage> + '_ {
        self.embranchements(p).map(|(s, _)| s)
    }

    /// Prolonge `parcours` tout droit d'au moins `manque` m, par des voies qui conviennent à `libre` ; rend ce qu'il y
    /// a gagné.
    pub fn prolonger(&self, parcours: &mut Vec<Passage>, manque: f32, libre: impl Fn(Passage) -> bool) -> f32 {
        let mut gagne = 0.0;
        while gagne < manque {
            let Some(&bout) = parcours.last() else { break };
            let neuve = |s: Passage| parcours.iter().all(|p| p.voie != s.voie);
            let droit = self
                .embranchements(bout)
                .filter(|(s, _)| neuve(*s) && libre(*s))
                .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
            let Some((s, _)) = droit else { break };
            gagne += self.longueur(s.voie);
            parcours.push(s);
        }
        gagne
    }

    /// Place un train de `longueur` m à un quai, son milieu devant la gare s'il se peut ; `None` : les voies y sont
    /// trop courtes pour lui.
    pub fn poser(&self, h: Halte, longueur: f32) -> Option<Convoi> {
        let ici = Passage { voie: h.voie, vers: true };
        let demi = longueur / 2.0;
        // Devant, puis derrière, chacun rattrapant ce qui manque à l'autre.
        let mut avant = vec![ici];
        let mut devant = self.longueur(h.voie) - h.avance;
        devant += self.prolonger(&mut avant, demi - devant, |_| true);
        let mut arriere: Vec<Passage> = avant.iter().rev().map(|p| p.retour()).collect();
        let voulu = longueur - devant.min(demi);
        let derriere = h.avance + self.prolonger(&mut arriere, voulu - h.avance, |_| true);
        let mut parcours: Vec<Passage> = arriere.iter().rev().map(|p| p.retour()).collect();
        let manque = longueur - derriere;
        if manque > devant {
            devant += self.prolonger(&mut parcours, manque - devant, |_| true);
        }
        let tete = derriere + demi.min(devant).max(manque);
        (derriere + devant >= longueur).then(|| self.resserrer(Convoi { parcours, tete }, longueur))
    }

    /// Ne garde que les voies que le train couvre.
    pub fn resserrer(&self, mut c: Convoi, longueur: f32) -> Convoi {
        self.avancer(&mut c, longueur);
        let mut reste = c.tete;
        let portees = c.parcours.iter().take_while(|p| {
            let avant = reste;
            reste -= self.longueur(p.voie);
            avant > 0.0
        });
        let n = portees.count().max(1);
        c.parcours.truncate(n);
        c
    }

    /// Lâche les voies que la queue du train a quittées.
    pub fn avancer(&self, c: &mut Convoi, longueur: f32) {
        let mut quittees = 0;
        for p in &c.parcours[..c.parcours.len().saturating_sub(1)] {
            let l = self.longueur(p.voie);
            if c.tete - longueur < l {
                break;
            }
            c.tete -= l;
            quittees += 1;
        }
        c.parcours.drain(..quittees);
    }

    /// Le même train, prêt à repartir dans l'autre sens : sa queue devient sa tête.
    pub fn retourner(&self, c: &Convoi, longueur: f32) -> Convoi {
        let c = self.resserrer(c.clone(), longueur);
        let total: f32 = c.parcours.iter().map(|p| self.longueur(p.voie)).sum();
        let parcours = c.parcours.iter().rev().map(|p| p.retour()).collect();
        Convoi { parcours, tete: total - (c.tete - longueur) }
    }

    /// Le point à `d` m du début du parcours.
    pub fn sur(&self, parcours: &[Passage], d: f32) -> (Pos, Assise) {
        let mut reste = d;
        for (k, p) in parcours.iter().enumerate() {
            let l = self.longueur(p.voie);
            if reste <= l || k + 1 == parcours.len() {
                return self.point(*p, reste);
            }
            reste -= l;
        }
        (Pos::new(0, 0, 0.0, 0.0), Assise::Sol)
    }
}
