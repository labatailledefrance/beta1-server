//! Terrain d'une tile pour la simulation : grille de passage de 500 × 500
//! cases de 2 m, occupation du sol, part de bâti (règles de P-26).
//!
//! Une tile ne dépend que de la publication : le moment où on la lit ne change
//! rien au résultat. Les modifications du terrain (cratères, murs, B-05)
//! viendront en différences, par-dessus.
//!
//! **Relief et estran** (A-11, G-02) : la base de 2 m du relief est gardée ; sur une
//! tile côtière, les cases sous la plus haute mer que la mer atteint forment l'estran
//! (`beta1_common::tile::passage::estran`), que la marée couvre et découvre
//! ([`Terrain::maree`]). La mer au-delà n'est que de l'eau : les zombies s'arrêtent à
//! l'estran.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use beta1_common::batiment;
use beta1_common::catalogue::{ReglesEpaves, ReglesGravats};
use beta1_common::emprise::{Emprise, HAUTEUR_OEIL};
use beta1_common::epaves::{self, Trouvee};
use beta1_common::geo::{Pos, TileId};
use beta1_common::surcharges::{Grilles, Retouche, appliquer};
use beta1_common::tile::codes::OCC_SEA;
use beta1_common::tile::passage;
use beta1_common::tile::relief::{self, Nodes};
use beta1_common::tile::sections::{self, CELLS, GRID};
use beta1_common::tile::{self, SectionId};

use super::surcharges;
use super::toits::{self, HAUTEUR_BATI};

/// Bits de passage d'une case, communs au serveur et au client (`beta1_common::tile::passage`).
pub use beta1_common::tile::passage::{P_BATI, P_EAU, P_PIETON, P_TABLIER, P_ZOMBIE};

/// Côté d'une case, en mètres.
pub const CASE: f32 = 2.0;

/// Une piste en dur d'aérodrome (BD TOPO) : un avion y décolle et y atterrit.
pub use beta1_common::piste::Piste;

/// Pistes en dur des 9 tiles autour de `p` qui sont lues, avec leur référence ; `terrain(t)` :
/// le terrain de la tile `t`, si elle est active.
pub fn pistes_autour<'a>(
    p: Pos,
    terrain: impl Fn(TileId) -> Option<&'a Terrain>,
) -> Vec<(beta1_common::piste::RefPiste, Piste)> {
    let mut v = Vec::new();
    for t in beta1_common::piste::tiles_autour(p.tile) {
        if let Some(x) = terrain(t) {
            v.extend(x.pistes.iter().enumerate().map(|(k, q)| (beta1_common::piste::RefPiste::dur(t, k), *q)));
        }
    }
    v
}

/// Terrain d'une tile, immuable.
#[derive(Debug, Clone, PartialEq)]
pub struct Terrain {
    /// Tile.
    pub id: TileId,
    /// La tile est dans les données ; sinon, mer.
    pub dans_les_donnees: bool,
    /// Passage de chaque case (bits `P_*`), indice `j * 500 + i`, j = 0 au sud.
    pub passage: Vec<u8>,
    /// Occupation du sol (`beta1_common::tile::sections::occupation`).
    pub occupation: Vec<u8>,
    /// Part de la tile couverte de bâti, de 0 à 1.
    pub part_bati: f32,
    /// Habitants initiaux.
    pub habitants: u32,
    /// Pistes en dur des aérodromes de la tile.
    pub pistes: Vec<Piste>,
    /// Relief : base de 2 m (501 × 501 nœuds, cm), s'il y en a un.
    pub relief: Option<Arc<Nodes>>,
    /// Hauteur des bâtiments, par case ([`toits`]) ; vide s'il n'y en a pas.
    pub toits: Arc<Vec<u8>>,
    /// Estran : ses cases, de la plus basse à la plus haute (vide sans marées).
    pub estran: Arc<Vec<CaseEstran>>,
    /// Cases de l'estran couvertes par la mer : les `couvertes` premières.
    pub couvertes: usize,
    /// Bâtiments où l'on peut entrer (B-02), identifiants croissants.
    pub batiments: Arc<Vec<Batiment>>,
    /// Communes de la tile (fragments et carte à 2 m), pour la vue contrôle (A-19).
    pub communes: Option<Arc<sections::Communes>>,
    /// Ponts qui passent au-dessus de l'eau de la tile (C-09, B-05), par identifiant de la BD
    /// TOPO croissant.
    pub ponts: Arc<Vec<PontSurLEau>>,
    /// Cases fermées par des constructions bâties (B-05), des gravats (B-02) ou des épaves : ce qu'elles
    /// seraient sans eux.
    pub fermees: BTreeMap<u32, Fermee>,
    /// Épaves des routes (B-05) qui y sont encore, par rang croissant : leurs cases sont fermées.
    pub epaves: Arc<Vec<EpaveAuSol>>,
    /// Cases d'eau sous un pont du génie bâti (B-05) : leur passage sans lui, que la marée et les ponts
    /// continuent de changer.
    pontees: BTreeMap<u32, u8>,
}

/// Une épave de la tile, telle que la simulation la voit.
#[derive(Debug, Clone, PartialEq)]
pub struct EpaveAuSol {
    /// Son rang parmi celles que la tile sème ([`epaves::semer`]) : son nom.
    pub rang: u32,
    /// Son centre, dans le repère de la tile (m).
    pub centre: [f32; 2],
    /// En travers : elle barre la chaussée.
    pub barre: bool,
    /// Pièces qu'elle donne une fois dégagée.
    pub pieces: u8,
    /// Son emprise au sol.
    pub emprise: Emprise,
    /// L'état où on la trouve, si elle peut repartir.
    pub trouvee: Option<Trouvee>,
    /// Cases qu'elle ferme.
    pub cases: Vec<u32>,
    /// Ce qu'elle y oppose.
    obstacle: Obstacle,
}

/// Une case fermée par une construction bâtie ([`Terrain::fermer`]), les gravats d'un bâtiment
/// effondré ([`Terrain::ensevelir`]), une épave ([`Terrain::encombrer`]), ou plusieurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fermee {
    /// Son passage sans eux, que la marée et les ponts continuent de changer.
    pub naturel: u8,
    /// Ce qu'ils opposent, ensemble.
    pub obstacle: Obstacle,
    /// Ce qu'y opposent les constructions bâties.
    batie: Option<Obstacle>,
    /// Ce qu'y opposent les gravats.
    gravats: Option<Obstacle>,
    /// Ce qu'y opposent les épaves.
    epaves: Option<Obstacle>,
}

/// Ce qu'une construction bâtie, des gravats ou une épave opposent sur leurs cases : à la vue, et aux
/// zombies (A-05).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Obstacle {
    /// Elle coupe la vue.
    pub vue: bool,
    /// Hauteur de son sommet (cm) : ce que les zombies ont à monter.
    pub hauteur: u16,
    /// Coût de son franchissement dans leur chemin, en cases de rue.
    pub cout: u16,
    /// Allure d'un zombie qui la traverse, en centièmes de sa vitesse ; 0 : elle l'arrête.
    pub allure: u8,
    /// Une porte : elle ne ferme le passage qu'aux zombies.
    pub porte: bool,
}
crate::etat::format::sauver_struct!(Obstacle { vue, hauteur, cout, allure, porte });

impl Obstacle {
    /// Rien.
    const AUCUN: Obstacle = Obstacle { vue: false, hauteur: 0, cout: 0, allure: 0, porte: false };

    /// Ce qu'opposent des gravats, ou des arbres couchés : un tas que les zombies escaladent, et qui cache
    /// ce qui est derrière s'il dépasse l'œil.
    pub fn des_gravats(r: &ReglesGravats) -> Obstacle {
        let hauteur = (r.hauteur * 100.0).round() as u16;
        Obstacle { vue: r.hauteur > HAUTEUR_OEIL, hauteur, cout: r.cout, allure: 0, porte: false }
    }

    /// Ce qu'oppose une épave de `hauteur` m : les zombies l'escaladent, comme des gravats.
    fn d_une_epave(r: &ReglesEpaves, hauteur: f32) -> Obstacle {
        let sommet = (hauteur * 100.0).round() as u16;
        Obstacle { vue: hauteur > HAUTEUR_OEIL, hauteur: sommet, cout: r.cout, allure: 0, porte: false }
    }

    /// Les deux sur la même case : le plus dur de chacun (une allure nulle arrête, un mur ferme la porte).
    fn avec(self, o: Obstacle) -> Obstacle {
        Obstacle {
            vue: self.vue || o.vue,
            hauteur: self.hauteur.max(o.hauteur),
            cout: self.cout.max(o.cout),
            allure: self.allure.min(o.allure),
            porte: self.porte && o.porte,
        }
    }
}

impl Fermee {
    /// Passage de la case fermée : ni piéton ni zombie ; une porte laisse passer les nôtres.
    fn passage(self) -> u8 {
        let ferme = if self.obstacle.porte { P_ZOMBIE } else { P_PIETON | P_ZOMBIE };
        (self.naturel & !ferme) | if self.obstacle.vue { P_BATI } else { 0 }
    }
}

/// Un pont au-dessus de l'eau d'une tile : son identifiant de la BD TOPO, et les cases d'eau
/// sous ses tabliers, avec leur passage sous le pont debout, puis tombé.
pub type PontSurLEau = (u64, Vec<(u32, [u8; 2])>);

/// Passage d'une case d'eau sous un pont du génie bâti : on y marche au sec.
const SUR_LE_PONT: u8 = P_ZOMBIE | P_PIETON | P_TABLIER;

impl Terrain {
    /// Rend à l'eau les cases sous les ponts `detruits` (identifiants de la BD TOPO), et à leur
    /// passage sous le pont debout celles des autres (réparés) ; rend le nombre de cases qui ont
    /// changé. Une case fermée le reste.
    pub fn ponts_detruits(&mut self, detruits: &BTreeSet<u64>) -> usize {
        let mut n = 0;
        for (id, cases) in self.ponts.clone().iter() {
            let tombe = detruits.contains(id);
            for &(k, etats) in cases {
                let voulu = etats[usize::from(tombe)];
                if self.sans_pont(k) != voulu {
                    self.changer(k, voulu);
                    n += 1;
                }
            }
        }
        n
    }

    /// Passage de la case `k` sans ce qui la ferme ; 0 hors de la tile.
    pub fn naturel(&self, k: u32) -> u8 {
        let ouverte = || self.passage.get(k as usize).copied().unwrap_or(0);
        self.fermees.get(&k).map_or_else(ouverte, |f| f.naturel)
    }

    /// Passage de la case `k` sans ce qui la ferme ni le pont du génie qui la couvre.
    fn sans_pont(&self, k: u32) -> u8 {
        self.pontees.get(&k).copied().unwrap_or_else(|| self.naturel(k))
    }

    /// Un pont du génie bâti couvre la case `k`.
    pub fn pontee(&self, k: u32) -> bool {
        self.pontees.contains_key(&k)
    }

    /// Un pont du génie bâti couvre les `cases` : on y passe sur l'eau douce ; à terre, il ne change rien.
    pub fn ponter(&mut self, cases: &[u32]) {
        for &k in cases {
            let eau = self.occupation.get(k as usize).is_some_and(|&o| passage::eau_douce(o));
            if eau && !self.pontee(k) {
                let dessous = self.naturel(k);
                self.passer(k, SUR_LE_PONT);
                self.pontees.insert(k, dessous);
            }
        }
    }

    /// L'eau arrête les piétons, sauf aux gués de `largeur` m au plus (A-08) : sur la tile qu'on vient de lire, où elle se
    /// passe partout, sous ses ponts tombés et à marée basse aussi.
    pub fn garder_les_gues(&mut self, largeur: f32) {
        let gues = passage::gues(&self.occupation, largeur);
        let fermer = |k: u32, p: &mut u8| {
            let gue = gues.words.get(k as usize >> 6).is_some_and(|w| w >> (k & 63) & 1 == 1);
            if *p & P_EAU != 0 && !gue {
                *p &= !P_PIETON;
            }
        };
        (0..).zip(&mut self.passage).for_each(|(k, p)| fermer(k, p));
        for (_, cases) in Arc::make_mut(&mut self.ponts) {
            cases.iter_mut().for_each(|(k, etats)| fermer(*k, &mut etats[1]));
        }
        for c in Arc::make_mut(&mut self.estran) {
            fermer(c.case, &mut c.decouverte);
        }
    }

    /// Change le passage de la case `k` sans ce qui la ferme ; sous un pont du génie, il attend que le pont disparaisse.
    fn changer(&mut self, k: u32, naturel: u8) {
        match self.pontees.get_mut(&k) {
            Some(dessous) => *dessous = naturel,
            None => self.passer(k, naturel),
        }
    }

    /// Change le passage naturel de la case `k` : fermée, elle le reste.
    fn passer(&mut self, k: u32, naturel: u8) {
        self.passage[k as usize] = match self.fermees.get_mut(&k) {
            Some(f) => {
                f.naturel = naturel;
                f.passage()
            }
            None => naturel,
        };
    }

    /// Des constructions bâties ferment les `cases` : ni piéton (sauf une porte) ni zombie, sauf ceux qui franchissent
    /// l'`obstacle` (A-05), et la vue s'il la coupe ; il s'ajoute à celui qu'une autre y oppose déjà.
    pub fn fermer(&mut self, cases: &[u32], obstacle: Obstacle) {
        for &k in cases {
            self.opposer(k, |f| f.batie = Some(f.batie.map_or(obstacle, |o| o.avec(obstacle))));
        }
    }

    /// Plus aucune construction ne ferme les `cases`, ni aucun pont du génie ne les couvre : elles
    /// reprennent leur passage naturel, sauf sous des gravats.
    pub fn rouvrir(&mut self, cases: &[u32]) {
        for &k in cases {
            if let Some(dessous) = self.pontees.remove(&k) {
                self.passer(k, dessous);
            }
            self.opposer(k, |f| f.batie = None);
        }
    }

    /// Un bâtiment effondré couvre les `cases` de gravats (B-02) : ni piéton ni zombie, sauf ceux qui
    /// franchissent l'`obstacle`. Là où il se dressait, il n'y a plus qu'eux sur un sol nu.
    pub fn ensevelir(&mut self, cases: &[u32], obstacle: Obstacle) {
        for &k in cases {
            if self.naturel(k) & P_BATI != 0 {
                self.changer(k, P_PIETON | P_ZOMBIE);
            }
            self.opposer(k, |f| f.gravats = Some(obstacle));
        }
    }

    /// Le génie dégage les gravats des `cases` : elles reprennent leur passage, sauf sous une
    /// construction bâtie.
    pub fn deblayer(&mut self, cases: &[u32]) {
        for &k in cases {
            self.opposer(k, |f| f.gravats = None);
        }
    }

    /// Un bâtiment effondré se dresse de nouveau sur les `cases`, comme dans la publication : ni gravats ni
    /// passage.
    pub fn relever(&mut self, cases: &[u32]) {
        for &k in cases.iter().filter(|k| (**k as usize) < CELLS) {
            self.changer(k, P_BATI);
            self.opposer(k, |f| f.gravats = None);
        }
    }

    /// La case `k` est sous des gravats.
    pub fn ensevelie(&self, k: u32) -> bool {
        self.fermees.get(&k).is_some_and(|f| f.gravats.is_some())
    }

    /// Une épave est sur la case `k`.
    pub fn encombree(&self, k: u32) -> bool {
        self.fermees.get(&k).is_some_and(|f| f.epaves.is_some())
    }

    /// Les épaves `semees` ferment leurs cases (B-05) : ni piéton ni zombie, sauf ceux qui les escaladent.
    fn encombrer(&mut self, r: &ReglesEpaves, semees: &[epaves::Epave]) {
        let au_sol = (0u32..).zip(semees).filter_map(|(rang, x)| {
            let m = x.modele(r)?;
            let (emprise, trouvee) = (x.emprise(m), x.trouvee(r, rang));
            let cases = emprise.cases().into_iter().map(|(_, k)| k as u32).collect();
            let obstacle = Obstacle::d_une_epave(r, m.hauteur);
            let (centre, pieces) = (x.pos.local, m.pieces);
            Some(EpaveAuSol { rang, centre, barre: x.barre, pieces, emprise, trouvee, cases, obstacle })
        });
        self.epaves = Arc::new(au_sol.collect());
        for x in self.epaves.clone().iter() {
            self.peser(x);
        }
    }

    /// L'épave `x` ferme ses cases.
    fn peser(&mut self, x: &EpaveAuSol) {
        for &k in &x.cases {
            self.opposer(k, |f| f.epaves = Some(f.epaves.map_or(x.obstacle, |o| o.avec(x.obstacle))));
        }
    }

    /// Épaves dont le centre est sous une des `cases` : c'est là que le génie les prend.
    pub fn epaves_sous<'a>(&'a self, cases: &'a [u32]) -> impl Iterator<Item = &'a EpaveAuSol> {
        self.epaves.iter().filter(|x| case(x.centre).is_some_and(|k| cases.contains(&(k as u32))))
    }

    /// Les épaves que `partie` désigne ne sont plus là : leurs cases reprennent leur passage, sauf sous une autre.
    pub fn degager(&mut self, partie: impl Fn(&EpaveAuSol) -> bool) {
        let (parties, restent): (Vec<_>, Vec<_>) = self.epaves.iter().cloned().partition(partie);
        if parties.is_empty() {
            return;
        }
        let liberees: BTreeSet<u32> = parties.into_iter().flat_map(|x| x.cases).collect();
        for &k in &liberees {
            self.opposer(k, |f| f.epaves = None);
        }
        for x in restent.iter().filter(|x| x.cases.iter().any(|k| liberees.contains(k))) {
            self.peser(x);
        }
        self.epaves = Arc::new(restent);
    }

    /// Change ce qui ferme la case `k` ; plus rien : elle reprend son passage naturel.
    fn opposer(&mut self, k: u32, changer: impl FnOnce(&mut Fermee)) {
        let Some(passage) = self.passage.get_mut(k as usize) else { return };
        let ouverte = Fermee { naturel: *passage, obstacle: Obstacle::AUCUN, batie: None, gravats: None, epaves: None };
        let mut f = self.fermees.get(&k).copied().unwrap_or(ouverte);
        changer(&mut f);
        if let Some(obstacle) = f.batie.into_iter().chain(f.gravats).chain(f.epaves).reduce(Obstacle::avec) {
            f.obstacle = obstacle;
            *passage = f.passage();
            self.fermees.insert(k, f);
        } else {
            *passage = f.naturel;
            self.fermees.remove(&k);
        }
    }

    /// Bâtiment occupable `id` de la tile.
    pub fn batiment(&self, id: u64) -> Option<&Batiment> {
        self.batiments.binary_search_by_key(&id, |b| b.id).ok().map(|k| &self.batiments[k])
    }
}

/// Un bâtiment où l'on peut entrer (B-02) : un contenant, comme un véhicule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Batiment {
    /// Identifiant (BD TOPO).
    pub id: u64,
    /// Devant la porte (repère de la tile) : centre de la case praticable à pied et par les
    /// zombies la plus proche du point de porte. Ses occupants s'y tiennent pour la
    /// simulation : les zombies les y voient (par les fenêtres) et y entrent.
    pub porte: [f32; 2],
    /// Occupants au plus.
    pub capacite: u32,
    /// Plancher où des colons peuvent loger (m², A-15) ; 0 : ce n'est pas un logement.
    pub plancher: u32,
    /// Hauteur, toit compris (m).
    pub hauteur: f32,
}

/// Distance du point de porte où l'on cherche une case praticable devant elle (cases).
const RAYON_PORTE: i32 = 3;
/// Rayon de recherche d'une case praticable autour du point de déploiement (cases de 2 m).
const RAYON_DEPLOIEMENT: i32 = 50;

/// Bâtiments occupables d'une tile, identifiants croissants : ceux qui ont une porte
/// devant une case praticable à pied et par les zombies. Un grand bâtiment est dans la tile de son centre, et sa
/// porte parfois dans la voisine : on entre alors par le bord de la tile, au plus près d'elle.
fn batiments_occupables(liste: &[sections::Building], passage: &[u8]) -> Vec<Batiment> {
    let mut v: Vec<Batiment> = liste
        .iter()
        .filter(|b| batiment::occupable(b))
        .filter_map(|b| {
            let p = batiment::point_de_porte(b)?.map(|x| x.clamp(CASE / 2.0 - 500.0, 500.0 - CASE / 2.0));
            let (ci, cj) = (((p[0] + 500.0) / CASE).floor() as i32, ((p[1] + 500.0) / CASE).floor() as i32);
            let mut meilleure: Option<(f32, [f32; 2])> = None;
            for dj in -RAYON_PORTE..=RAYON_PORTE {
                for di in -RAYON_PORTE..=RAYON_PORTE {
                    let (i, j) = (ci + di, cj + dj);
                    if !(0..GRID as i32).contains(&i) || !(0..GRID as i32).contains(&j) {
                        continue;
                    }
                    let x = passage[j as usize * GRID + i as usize];
                    if x & (P_PIETON | P_ZOMBIE) != P_PIETON | P_ZOMBIE || x & (P_BATI | P_EAU) != 0 {
                        continue;
                    }
                    let c = [(i as f32 + 0.5) * CASE - 500.0, (j as f32 + 0.5) * CASE - 500.0];
                    let d = (c[0] - p[0]).hypot(c[1] - p[1]);
                    if meilleure.is_none_or(|(m, _)| d < m) {
                        meilleure = Some((d, c));
                    }
                }
            }
            let (_, porte) = meilleure?;
            let (capacite, plancher) = (batiment::capacite(b), batiment::logement(b, 1.0));
            let hauteur = (b.height_dm.unwrap_or(0) + b.roof_dm.unwrap_or(0)) as f32 / 10.0;
            Some(Batiment { id: b.id, porte, capacite, plancher, hauteur })
        })
        .collect();
    v.sort_unstable_by_key(|b| b.id);
    v.dedup_by_key(|b| b.id);
    v
}

/// Une case de l'estran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaseEstran {
    /// Indice de la case (`j * 500 + i`).
    pub case: u32,
    /// Altitude (cm), dans le système du relief.
    pub altitude: i32,
    /// Passage découverte (`passage::passage_estran`).
    pub decouverte: u8,
}

/// On marche sur une case de ce `passage`, hors de l'eau.
pub fn a_pied(passage: u8) -> bool {
    passage & P_PIETON != 0 && passage & P_EAU == 0
}

/// Indice de la case d'une position locale (m, centrée sur la tile).
pub fn case(local: [f32; 2]) -> Option<usize> {
    let (i, j) = ((local[0] + 500.0) / CASE, (local[1] + 500.0) / CASE);
    let g = GRID as f32;
    ((0.0..g).contains(&i) && (0.0..g).contains(&j)).then(|| j as usize * GRID + i as usize)
}

/// Côté d'un hectare (m) : la case des cartes grossières.
pub const HECTARE: f32 = 100.0;
/// Hectares par côté de tile.
pub const HECTARES: usize = 10;

/// Indice de l'hectare (`j * 10 + i`) d'une position locale.
pub fn hectare(local: [f32; 2]) -> Option<usize> {
    let (i, j) = ((local[0] + 500.0) / HECTARE, (local[1] + 500.0) / HECTARE);
    let g = HECTARES as f32;
    ((0.0..g).contains(&i) && (0.0..g).contains(&j)).then(|| j as usize * HECTARES + i as usize)
}

/// Centre de la case de 2 m `k` (`j * 500 + i`) de la tile `tile`.
pub fn centre_de_case(tile: TileId, k: usize) -> Pos {
    let (i, j) = ((k % GRID) as f32, (k / GRID) as f32);
    Pos { tile, local: [(i + 0.5) * CASE - 500.0, (j + 0.5) * CASE - 500.0] }
}

/// `n` places sur des cases praticables à pied, hors de l'eau, les plus proches
/// de `centre` (spirale carrée, ordre fixe). Faute de cases (hors des données),
/// en ligne derrière le centre, une case par membre.
pub fn places_a_pied(terrain: &Terrain, centre: Pos, n: usize) -> Vec<Pos> {
    places_espacees(terrain, centre, n, 0.0, beta1_common::formation::NORD)
}

/// Comme [`places_a_pied`], à `ecart` m au moins les unes des autres (véhicules), les
/// anneaux tournés du cap `cap` du groupe (1/256 de tour depuis l'est ; G-06) ; faute de
/// cases, en ligne derrière le centre, à `ecart` les unes des autres.
pub fn places_espacees(terrain: &Terrain, centre: Pos, n: usize, ecart: f32, cap: u8) -> Vec<Pos> {
    let mut places: Vec<Pos> = Vec::with_capacity(n);
    if let Some(k) = case(centre.local) {
        let (i0, j0) = ((k % GRID) as i32, (k / GRID) as i32);
        for (di, dj) in beta1_common::formation::cases(cap, RAYON_DEPLOIEMENT) {
            let (i, j) = (i0 + di, j0 + dj);
            if !(0..GRID as i32).contains(&i) || !(0..GRID as i32).contains(&j) {
                continue;
            }
            if a_pied(terrain.passage(i as usize, j as usize)) {
                let local = [(i as f32 + 0.5) * CASE - 500.0, (j as f32 + 0.5) * CASE - 500.0];
                let q = Pos { tile: centre.tile, local };
                if places.iter().any(|x| x.distance(q) < ecart) {
                    continue;
                }
                places.push(q);
                if places.len() == n {
                    break;
                }
            }
        }
    }
    while places.len() < n {
        let k = places.len() as f32;
        places.push(centre.offset([0.0, -k * CASE.max(ecart)]));
    }
    places
}

/// Places des membres d'un groupe du scénario (G-06) autour de `centre`, au cap `cap`, leurs écarts (m) dans l'ordre :
/// [`beta1_common::formation::espacees`] sur les cases praticables ; faute de cases, en ligne derrière le centre.
pub fn places_du_groupe(terrain: &Terrain, centre: Pos, ecarts: &[f32], cap: u8) -> Vec<Pos> {
    let mut places = Vec::with_capacity(ecarts.len());
    if let Some(k) = case(centre.local) {
        let (i0, j0) = ((k % GRID) as i32, (k / GRID) as i32);
        let la = |di: i32, dj: i32| {
            let (i, j) = (usize::try_from(i0 + di).ok()?, usize::try_from(j0 + dj).ok()?);
            (i < GRID && j < GRID).then_some((i, j))
        };
        let libre = |di: i32, dj: i32| la(di, dj).is_some_and(|(i, j)| a_pied(terrain.passage(i, j)));
        let ordre = beta1_common::formation::cases(cap, RAYON_DEPLOIEMENT);
        let cases = beta1_common::formation::espacees(&ordre, ecarts, libre);
        places.extend(
            cases.into_iter().filter_map(|(di, dj)| la(di, dj)).map(|(i, j)| centre_de_case(centre.tile, j * GRID + i)),
        );
    }
    for ecart in &ecarts[places.len()..] {
        places.push(centre.offset([0.0, -(places.len() as f32) * CASE.max(*ecart)]));
    }
    places
}

impl Terrain {
    /// Tile hors des données : de la mer, où seul le zombie passe (jusqu'à l'estran, G-02).
    pub fn mer(id: TileId) -> Terrain {
        Terrain {
            id,
            dans_les_donnees: false,
            passage: vec![P_EAU; CELLS],
            occupation: vec![OCC_SEA; CELLS],
            part_bati: 0.0,
            habitants: 0,
            pistes: Vec::new(),
            relief: None,
            toits: Arc::default(),
            estran: Arc::default(),
            couvertes: 0,
            batiments: Arc::default(),
            communes: None,
            ponts: Arc::default(),
            fermees: BTreeMap::new(),
            epaves: Arc::default(),
            pontees: BTreeMap::new(),
        }
    }

    /// Décode une tile ; vérifie son empreinte (un disque peut se corrompre). `plus_haute_mer` :
    /// celle de la tile (cm, système du relief) si elle est côtière ; son estran est alors
    /// couvert, jusqu'à la première marée ([`Terrain::maree`]). Toute eau douce s'y passe à pied, jusqu'à
    /// [`Terrain::garder_les_gues`]. `epaves` : de quoi semer celles de ses routes. `retouche` : ce que les mods et
    /// le scénario changent à ses bâtiments.
    pub fn decoder(
        id: TileId,
        octets: &[u8],
        plus_haute_mer: Option<i32>,
        epaves: Option<&ReglesEpaves>,
        retouche: Option<&Retouche>,
    ) -> Result<Terrain, String> {
        let t = tile::decode(octets, true).map_err(|_| "tile illisible ou empreinte fausse".to_owned())?;
        if t.header.tile() != Some(id) {
            return Err(format!("en-tête de la tile différent : {:?}", t.header.tile()));
        }
        let section = |s: SectionId| t.section(s).map_err(|_| format!("section {} illisible", s.name()));
        let (mut batiments, mut grilles) = surcharges::publies(&t)?;
        let routes = match epaves {
            Some(_) => section(SectionId::Network)?.map(|b| sections::network(&b)).transpose(),
            None => Ok(None),
        };
        let routes = routes.map_err(|_| "réseau invalide".to_owned())?.unwrap_or_default().roads;
        let (semees, _) = appliquer(retouche, &mut batiments, &mut grilles, |g| {
            epaves.map_or_else(Vec::new, |r| epaves::semer(r, id, &routes, &g.occupation, g.franchissable.as_ref()))
        });
        let Grilles { occupation, franchissable, exclues } = grilles;
        // Sous un pont debout, l'eau d'affichage ne compte pas (C-09) ; un pont détruit la rend.
        let ponts_section = match section(SectionId::Bridges)? {
            Some(b) => sections::bridges(&b).map_err(|_| "ponts invalides".to_owned())?,
            None => Vec::new(),
        };
        let tabliers: Vec<u32> = ponts_section.iter().flat_map(|p| p.water.iter().copied()).collect();
        let mut passage = passage::calculer(&occupation, franchissable.as_ref(), exclues.as_ref(), &tabliers, None);
        let mut ponts: Vec<PontSurLEau> = ponts_section
            .into_iter()
            .filter(|p| !p.water.is_empty())
            .map(|p| {
                let etats = |k: usize| [passage[k], passage::sans_tablier(occupation[k], true)];
                (p.id, p.water.iter().map(|&k| (k, etats(k as usize))).collect())
            })
            .collect();
        ponts.sort_by_key(|p| p.0);
        let relief = match section(SectionId::Relief)? {
            Some(b) => Some(Arc::new(relief::decode(&b, 2).map_err(|_| "relief invalide".to_owned())?)),
            None => None,
        };
        let estran: Vec<CaseEstran> = match (&relief, plus_haute_mer) {
            (Some(r), Some(h)) => passage::estran(&occupation, &passage, r, h)
                .into_iter()
                .map(|(case, altitude)| {
                    let k = case as usize;
                    let decouverte = passage::passage_estran(passage[k], occupation[k], true, false);
                    passage[k] = passage::passage_estran(passage[k], occupation[k], true, true);
                    CaseEstran { case, altitude, decouverte }
                })
                .collect(),
            _ => Vec::new(),
        };
        // Pistes en dur (lieux « Piste », nature « Piste en dur »), comme le client les voit.
        let pistes = match section(SectionId::Places)? {
            Some(b) => beta1_common::piste::pistes(&sections::places(&b).map_err(|_| "lieux invalides".to_owned())?),
            None => Vec::new(),
        };
        let communes = match section(SectionId::Communes)? {
            Some(b) => Some(Arc::new(sections::communes(&b).map_err(|_| "communes invalides".to_owned())?)),
            None => None,
        };
        let mut terrain = Terrain {
            id,
            communes,
            batiments: Arc::new(batiments_occupables(&batiments, &passage)),
            dans_les_donnees: true,
            pistes,
            passage,
            occupation,
            part_bati: f32::from(t.header.built_share) / 65_535.0,
            habitants: t.header.inhabitants,
            relief,
            toits: Arc::new(toits::calculer(&batiments)),
            couvertes: estran.len(),
            estran: Arc::new(estran),
            ponts: Arc::new(ponts),
            fermees: BTreeMap::new(),
            epaves: Arc::default(),
            pontees: BTreeMap::new(),
        };
        if let Some(r) = epaves {
            terrain.encombrer(r, &semees);
        }
        Ok(terrain)
    }

    /// Marée : la mer à `hauteur` (cm, système du relief) couvre les cases de l'estran plus
    /// basses et découvre les autres ; une case fermée le reste. Rend le nombre de cases qui ont
    /// changé.
    pub fn maree(&mut self, hauteur: i32) -> usize {
        let n = self.estran.partition_point(|c| c.altitude < hauteur);
        let (de, a) = (n.min(self.couvertes), n.max(self.couvertes));
        let monte = n > self.couvertes;
        for c in &self.estran.clone()[de..a] {
            self.changer(c.case, if monte { passage::passage_estran(0, OCC_SEA, false, true) } else { c.decouverte });
        }
        self.couvertes = n;
        a - de
    }

    /// Altitude (cm) de la case `k`, à terre ou sous l'eau ; `None` sans relief.
    pub fn fond(&self, k: usize) -> Option<i32> {
        passage::altitude_case(self.relief.as_ref()?, k)
    }

    /// Altitude (cm) de la case `k` si elle est de l'estran, couverte ou non (rangé par altitude, puis
    /// par case).
    pub fn altitude_estran(&self, k: usize) -> Option<i32> {
        let a = self.fond(k)?;
        self.estran.binary_search_by_key(&(a, k as u32), |c| (c.altitude, c.case)).is_ok().then_some(a)
    }

    /// Altitude du sol (m) en une position locale, interpolée dans la base de 2 m ; `None`
    /// sans relief (mer, étranger, tile hors des données).
    pub fn altitude(&self, local: [f32; 2]) -> Option<f32> {
        let r = self.relief.as_deref()?;
        let (x, y) =
            (((local[0] + 500.0) / CASE).clamp(0.0, GRID as f32), ((local[1] + 500.0) / CASE).clamp(0.0, GRID as f32));
        let (i, j) = ((x as usize).min(GRID - 1), (y as usize).min(GRID - 1));
        let (fx, fy) = (x - i as f32, y - j as f32);
        let h = |a: usize, b: usize| {
            let v = r.get(a, b);
            (v != relief::NONE).then_some(v as f32 / 100.0)
        };
        let (h00, h10, h01, h11) = (h(i, j)?, h(i + 1, j)?, h(i, j + 1)?, h(i + 1, j + 1)?);
        Some((h00 * (1.0 - fx) + h10 * fx) * (1.0 - fy) + (h01 * (1.0 - fx) + h11 * fx) * fy)
    }

    /// Altitude du sol (m) de la case `k` pour une ligne de vue ; sans relief, c'est la mer, à 0.
    pub fn sol(&self, k: usize) -> f32 {
        self.fond(k).map_or(0.0, |cm| cm as f32 / 100.0)
    }

    /// Hauteur (m) au-dessus du sol de ce qui coupe la vue sur la case `k` ; `None` : rien ne la coupe.
    pub fn masque(&self, k: usize) -> Option<f32> {
        if self.passage[k] & P_BATI == 0 {
            return None;
        }
        let toit = || self.toits.get(k).filter(|h| **h > 0).map_or(HAUTEUR_BATI, |h| f32::from(*h));
        Some(self.obstacle(k).unwrap_or_else(toit))
    }

    /// Hauteur (m) de la construction, des gravats ou de l'épave qui ferme la case `k` ; `None` : rien, ou un bâtiment.
    pub fn obstacle(&self, k: usize) -> Option<f32> {
        let f = self.fermees.get(&(k as u32)).filter(|f| f.naturel & P_BATI == 0)?;
        Some(f32::from(f.obstacle.hauteur) / 100.0)
    }

    /// Passage de la case (i, j).
    pub fn passage(&self, i: usize, j: usize) -> u8 {
        self.passage[j * GRID + i]
    }

    /// Nombre de cases qui ont tous les bits de `bits`.
    pub fn compter(&self, bits: u8) -> usize {
        self.passage.iter().filter(|p| *p & bits == bits).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MUR: Obstacle = Obstacle { vue: false, hauteur: 100, cout: 40, allure: 0, porte: false };

    #[test]
    fn deux_obstacles_sur_une_case() {
        let mut t = Terrain::mer(TileId { ix: 146, iy: 6836 });
        t.passage[0] = P_ZOMBIE | P_PIETON;
        t.fermer(&[0], Obstacle { allure: 20, cout: 4, ..MUR });
        assert_eq!((t.passage[0], t.fermees[&0].obstacle.allure), (0, 20));
        // Un mur plus haut que l'œil par-dessus : il arrête, et coupe la vue.
        t.fermer(&[0], Obstacle { vue: true, hauteur: 250, ..MUR });
        assert_eq!(t.fermees[&0].obstacle, Obstacle { vue: true, hauteur: 250, ..MUR });
        assert_eq!((t.passage[0], t.naturel(0)), (P_BATI, P_ZOMBIE | P_PIETON));
    }

    #[test]
    fn une_porte_n_arrete_que_les_zombies() {
        let mut t = Terrain::mer(TileId { ix: 146, iy: 6836 });
        t.passage[0] = P_ZOMBIE | P_PIETON;
        t.fermer(&[0], Obstacle { porte: true, ..MUR });
        assert_eq!(t.passage[0], P_PIETON);
        // Un mur bâti contre elle prend sa case.
        t.fermer(&[0], MUR);
        assert_eq!(t.passage[0], 0);
        t.rouvrir(&[0]);
        assert_eq!(t.passage[0], P_ZOMBIE | P_PIETON);
    }

    /// Un château à cheval sur le bord sud : sa porte est dans la tile voisine, on y entre par le bord de la sienne.
    #[test]
    fn une_porte_dans_la_tile_voisine() {
        let coins = vec![[40.0, -525.0], [60.0, -525.0], [60.0, -400.0], [40.0, -400.0]];
        let b = sections::Building {
            id: 7,
            nature: 7,
            usage1: 0,
            usage2: 0,
            light: false,
            height_dm: Some(192),
            floors: None,
            dwellings: None,
            roof_dm: None,
            materials: None,
            // Au milieu de sa façade sud, en huitièmes de mètre.
            door: Some((0, 80)),
            polygons: vec![vec![coins]],
        };
        let mut passage = vec![0u8; GRID * GRID];
        assert!(batiments_occupables(std::slice::from_ref(&b), &passage).is_empty());
        // La case (276, 0), au bord sud, à 3 m de l'aplomb de la porte.
        passage[276] = P_ZOMBIE | P_PIETON;
        let v = batiments_occupables(&[b], &passage);
        assert_eq!(v.iter().map(|x| (x.id, x.porte)).collect::<Vec<_>>(), [(7, [53.0, -499.0])]);
    }

    #[test]
    fn deux_epaves_l_une_contre_l_autre() {
        let mut t = Terrain::mer(TileId { ix: 146, iy: 6836 });
        let libre = P_ZOMBIE | P_PIETON;
        t.passage[..4].fill(libre);
        // La case 1 est sous les deux.
        let epave = |rang: u32, x: f32, cases: [u32; 2]| EpaveAuSol {
            rang,
            centre: [x, -499.0],
            barre: false,
            pieces: 1,
            emprise: Emprise::new(Pos { tile: TileId { ix: 146, iy: 6836 }, local: [x, -499.0] }, 0, 4.0, 1.75),
            trouvee: None,
            cases: cases.to_vec(),
            obstacle: MUR,
        };
        t.epaves = Arc::new(vec![epave(4, -499.0, [0, 1]), epave(9, -495.0, [1, 2])]);
        for x in t.epaves.clone().iter() {
            t.peser(x);
        }
        assert_eq!(t.passage[..4], [0, 0, 0, libre]);
        let rangs = |t: &Terrain, cases: &[u32]| t.epaves_sous(cases).map(|x| x.rang).collect::<Vec<u32>>();
        assert_eq!((rangs(&t, &[0]), rangs(&t, &[1])), (vec![4], vec![]), "par son centre");
        t.degager(|x| x.rang == 4);
        assert_eq!(t.passage[..4], [libre, 0, 0, libre], "l'autre est toujours là");
        assert_eq!([0, 1].map(|k| t.encombree(k)), [false, true]);
        t.degager(|_| true);
        assert_eq!((t.passage[..3].to_vec(), t.fermees.len(), t.epaves.len()), (vec![libre; 3], 0, 0));
    }

    #[test]
    fn eau_sous_un_pont_detruit_puis_repare() {
        use beta1_common::tile::codes::OCC_WATER;
        let mut t = Terrain::mer(TileId { ix: 146, iy: 6836 });
        // Deux cases sous le pont 7 : la mer et une rivière ; debout, de la terre.
        t.occupation[1] = OCC_WATER;
        let debout = P_ZOMBIE | P_PIETON | P_TABLIER;
        t.passage[0] = debout;
        t.passage[1] = debout;
        t.ponts = Arc::new(vec![(7, vec![(0, [debout, P_EAU]), (1, [debout, P_ZOMBIE | P_EAU | P_PIETON])])]);
        assert_eq!(t.ponts_detruits(&BTreeSet::from([3])), 0, "un autre pont");
        assert_eq!(t.ponts_detruits(&BTreeSet::from([7])), 2);
        assert_eq!(t.passage[..2], [P_EAU, P_ZOMBIE | P_EAU | P_PIETON]);
        assert_eq!(t.ponts_detruits(&BTreeSet::from([7])), 0, "déjà de l'eau");
        // Une construction ferme la première : réparé, le pont ne la rouvre pas.
        t.fermer(&[0], MUR);
        assert_eq!(t.ponts_detruits(&BTreeSet::new()), 2, "réparé");
        assert_eq!(t.passage[..2], [P_TABLIER, debout]);
        t.rouvrir(&[0]);
        assert_eq!(t.passage[..2], [debout; 2]);
    }

    #[test]
    fn un_pont_du_genie_porte_sur_l_eau() {
        use beta1_common::tile::codes::OCC_WATER;
        let mut t = Terrain::mer(TileId { ix: 146, iy: 6836 });
        let terre = P_ZOMBIE | P_PIETON;
        t.occupation[..3].copy_from_slice(&[0, OCC_WATER, OCC_WATER]);
        t.passage[..3].copy_from_slice(&[terre, P_ZOMBIE | P_EAU, SUR_LE_PONT]);
        // La troisième case est sous un pont civil, qui tombe après lui.
        t.ponts = Arc::new(vec![(7, vec![(2, [SUR_LE_PONT, P_ZOMBIE | P_EAU])])]);
        t.ponter(&[0, 1, 2, 3, CELLS as u32]);
        assert_eq!(t.passage[..4], [terre, SUR_LE_PONT, SUR_LE_PONT, P_EAU], "ni la terre, ni la mer");
        assert_eq!(t.ponts_detruits(&BTreeSet::from([7])), 1);
        assert_eq!((t.passage[2], t.pontee(2), t.pontee(0)), (SUR_LE_PONT, true, false));
        // Des gravats tombés dessus le ferment ; dégagés, il porte de nouveau.
        t.ensevelir(&[1], MUR);
        assert_eq!(t.passage[1], P_TABLIER);
        t.deblayer(&[1]);
        // Retiré, l'eau revient partout.
        t.rouvrir(&[0, 1, 2]);
        assert_eq!(t.passage[..3], [terre, P_ZOMBIE | P_EAU, P_ZOMBIE | P_EAU]);
        assert_eq!((t.pontees.len(), t.ponts_detruits(&BTreeSet::new())), (0, 1));
    }

    #[test]
    fn l_eau_large_arrete_les_pietons() {
        use beta1_common::tile::codes::OCC_WATER;
        let mut t = Terrain::mer(TileId { ix: 146, iy: 6836 });
        t.occupation.fill(0);
        t.passage.fill(P_ZOMBIE | P_PIETON);
        // Un ruisseau de 4 m en i = 100 et 101, un fleuve de 40 m de i = 200 à 219.
        let gue = P_ZOMBIE | P_PIETON | P_EAU;
        for k in 0..CELLS {
            if matches!(k % GRID, 100..=101 | 200..=219) {
                (t.occupation[k], t.passage[k]) = (OCC_WATER, gue);
            }
        }
        let k = |i: usize| 250 * GRID + i;
        t.ponts = Arc::new(vec![(7, vec![(k(210) as u32, [SUR_LE_PONT, gue])])]);
        t.garder_les_gues(6.0);
        assert_eq!([99, 100, 101, 200, 210].map(|i| t.passage(i, 250)), {
            let terre = P_ZOMBIE | P_PIETON;
            [terre, gue, gue, P_ZOMBIE | P_EAU, P_ZOMBIE | P_EAU]
        });
        assert_eq!(t.ponts[0].1[0].1, [SUR_LE_PONT, P_ZOMBIE | P_EAU], "tombé, le pont rend l'eau du fleuve");
    }

    #[test]
    fn cases() {
        assert_eq!(case([-500.0, -500.0]), Some(0));
        assert_eq!(case([499.9, -500.0]), Some(499));
        assert_eq!(case([-500.0, -498.0]), Some(500));
        assert_eq!(case([499.9, 499.9]), Some(CELLS - 1));
        assert_eq!(case([500.0, 0.0]), None);
        assert_eq!(case([0.0, -500.1]), None);
    }

    #[test]
    fn mer() {
        // Hors des données : de la mer, ni piéton ni zombie (G-02).
        let t = Terrain::mer(TileId { ix: 1, iy: 2 });
        assert_eq!(t.compter(P_EAU), CELLS);
        assert_eq!(t.compter(P_ZOMBIE), 0);
        assert_eq!(t.compter(P_PIETON), 0);
    }

    #[test]
    fn maree_sur_l_estran() {
        // Trois cases d'estran à -1 m, 0 et +2 m ; la deuxième fermée par une construction.
        let mut t = Terrain::mer(TileId { ix: 1, iy: 2 });
        t.estran = Arc::new(
            [(0, -100), (1, 0), (2, 200)]
                .map(|(case, altitude)| CaseEstran { case, altitude, decouverte: P_ZOMBIE | P_PIETON })
                .to_vec(),
        );
        t.couvertes = 3;
        t.passage[..3].fill(P_ZOMBIE | P_EAU);
        // Basse mer à -2 m : tout est découvert.
        assert_eq!(t.maree(-200), 3);
        assert_eq!(t.passage[..3], [P_ZOMBIE | P_PIETON; 3]);
        t.fermer(&[1], Obstacle { vue: true, ..MUR });
        // Mi-marée à +0,5 m : les deux premières couvertes, la construction reste.
        assert_eq!(t.maree(50), 2);
        assert_eq!(t.passage[..3], [P_ZOMBIE | P_EAU, P_BATI | P_EAU, P_ZOMBIE | P_PIETON]);
        assert_eq!(t.maree(50), 0);
        // Pleine mer : la dernière aussi.
        assert_eq!(t.maree(300), 1);
        assert_eq!(t.passage[2], P_ZOMBIE | P_EAU);
        // La construction disparue, la case est couverte comme les autres, puis découverte.
        t.rouvrir(&[1, 1, 7]);
        assert_eq!(t.passage[..3], [P_ZOMBIE | P_EAU; 3]);
        assert!(t.fermees.is_empty());
        t.maree(-200);
        assert_eq!(t.passage[..3], [P_ZOMBIE | P_PIETON; 3]);
    }
}
