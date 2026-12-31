//! Champs de distance : le chemin à pied des zombies vers leurs buts
//! (ZOMBIES.md, P-03, P-26).
//!
//! Un zombie qui court droit vers son but bute sur la première façade. Plutôt
//! qu'un A\* par zombie (des milliers par seconde), on calcule pour toute la
//! zone une **carte des distances à pied** jusqu'aux buts, sur la grille de
//! 2 m des tiles actives ; chaque zombie n'a plus qu'à descendre la pente,
//! comme l'eau qui suit le relief. C'est le principe d'une table de routage
//! calculée une fois pour tout le réseau, au lieu d'une recherche par paquet ;
//! comme elle, le champ ne garde que le prochain saut de chaque case.
//!
//! Deux champs : un vers les buts des zombies **en chasse**, un vers ceux des
//! zombies **attirés** par un bruit, pour qu'un zombie attiré ne parte pas
//! vers une proie qu'il n'a pas vue. Les buts sont regroupés par cases de
//! [`REGROUPEMENT`] cases ; le champ s'arrête à [`PORTEE`]. Chaque champ est
//! recalculé toutes les secondes hors de la simulation ([`calcul`]), et repris
//! au tick `lancement + DELAI` (A-12) : le résultat ne dépend pas de la machine.
//!
//! **Obstacles** (A-05) : une construction ne ferme pas le champ, elle le rend plus long de son coût
//! de franchissement ([`crate::tiles::terrain::Obstacle::cout`]). La foule contourne quand le détour
//! est court ; sinon la pente la mène à l'obstacle, qu'elle frappe et franchit en s'entassant.
//!
//! Le champ mène au but le plus proche à pied, qui n'est pas toujours celui
//! du zombie ; à moins de [`DROIT`] de son but, ou hors du champ, le zombie va
//! droit. Les champs couvrent les tiles actives, dont la couronne : les 3 × 3
//! tiles autour de chaque unité sont actives, si bien qu'une proie est toujours à
//! plus d'un kilomètre d'une tile inactive, au-delà de [`PORTEE`].

pub mod calcul;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crossbeam_channel::{Receiver, bounded};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::TICKS_PER_SECOND;
use beta1_common::tile::sections::GRID;

use self::calcul::calculer;
use super::{Etat, SUR_PLACE, Zombies};
use crate::app::Tick;
use crate::paquets::en_parallele;
use crate::priorite::{Retrait, en_retrait};
use crate::routes::grille::{Grille, case_globale};
use crate::tiles::terrain::{self, CASE, P_ZOMBIE};
use crate::tiles::{TileActive, TilesActives};

/// Distance infinie (case hors du champ ou infranchissable).
const INF: u16 = u16::MAX;
/// Portée d'un champ (m).
pub const PORTEE: f32 = 600.0;
/// Délai entre le lancement d'un champ et sa reprise (ticks) : 0,5 s.
pub const DELAI: u64 = TICKS_PER_SECOND as u64 / 2;
/// Période de recalcul (ticks) : 1 s ; les deux champs sont décalés d'une demi-période.
pub const PERIODE: u64 = TICKS_PER_SECOND as u64;
/// Buts regroupés par carrés de tant de cases (24 m).
pub const REGROUPEMENT: i32 = 12;
/// En deçà, le zombie va droit sur son but (m).
pub const DROIT: f32 = 15.0;
/// Rayon de recherche d'une case praticable pour un but (cases).
const ACCROCHE: i32 = 10;

const G: i32 = GRID as i32;
/// Coût d'un pas de 2 m, en ligne droite.
const PAS: u32 = 10;
/// Voisins : (di, dj, coût) ; [`PAS`] par pas de 2 m, soit 0,2 m par unité.
const VOISINS: [(i32, i32, u32); 8] =
    [(1, 0, PAS), (-1, 0, PAS), (0, 1, PAS), (0, -1, PAS), (1, 1, 14), (1, -1, 14), (-1, 1, 14), (-1, -1, 14)];
/// Rang dans [`VOISINS`] d'une case sans voisine plus basse : hors du champ, ou au fond.
const AUCUNE: u8 = u8::MAX;
/// Mètres par unité de distance.
const UNITE: f32 = CASE / PAS as f32;

/// Champ : pour chaque case, le rang dans [`VOISINS`] de sa voisine la plus proche d'un but ; une page de `GRID × GRID` cases
/// par tile atteinte.
#[derive(Debug, Default, Clone)]
pub struct Champ {
    pages: BTreeMap<TileId, Arc<Vec<u8>>>,
}

impl Champ {
    /// Le champ dans la tile `t`.
    fn dans(&self, t: TileId) -> Page<'_> {
        Page(self.pages.get(&t).map(|p| p.as_slice()))
    }
}

/// Un champ dans une tile ; `None` : il ne l'atteint pas.
#[derive(Debug, Clone, Copy)]
pub struct Page<'a>(Option<&'a [u8]>);

impl Page<'_> {
    /// Direction (unitaire), depuis la position locale `p`, vers le centre de la case voisine la plus basse ; `None` hors du
    /// champ ou au fond.
    pub fn pente(self, p: [f32; 2]) -> Option<[f32; 2]> {
        let k = terrain::case(p)?;
        let &(di, dj, _) = VOISINS.get(usize::from(self.0?[k]))?;
        let vers = |rang: usize, pas: i32, x: f32| (rang as f32 + pas as f32 + 0.5) * CASE - 500.0 - x;
        let d = [vers(k % GRID, di, p[0]), vers(k / GRID, dj, p[1])];
        let n = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-3);
        Some([d[0] / n, d[1] / n])
    }
}

/// Les deux champs dans une tile.
#[derive(Debug, Clone, Copy)]
pub struct Pages<'a> {
    chasse: Page<'a>,
    attire: Page<'a>,
}

impl Pages<'_> {
    /// Pente ([`Page::pente`]), en `p`, du champ que suit un zombie dans cet état.
    pub fn pente(&self, etat: Etat, p: [f32; 2]) -> Option<[f32; 2]> {
        match etat {
            Etat::Errance => None,
            Etat::Chasse => self.chasse.pente(p),
            Etat::Attire => self.attire.pente(p),
        }
    }
}

/// Champ lancé, repris à son tick.
struct EnCours {
    pret_au: u64,
    recu: Receiver<Champ>,
    /// Cases des buts : de quoi le relancer à la reprise d'un instantané.
    sources: Vec<[i32; 2]>,
}

/// Ce qu'un instantané garde des champs : les cases des buts de ceux en service, et celles
/// des calculs en cours avec leur tick de reprise. Les champs se recalculent à l'identique
/// tant que le terrain n'a pas changé depuis leur lancement.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChampsSauves {
    /// Sources des deux champs en service (chasse, attirance) ; vide : champ vide.
    pub sources: [Vec<[i32; 2]>; 2],
    /// Calculs en cours : (tick de reprise, sources).
    pub en_cours: [Option<(u64, Vec<[i32; 2]>)>; 2],
}
crate::etat::format::sauver_struct!(ChampsSauves { sources, en_cours });

/// Les deux champs en service et ceux en cours de calcul.
#[derive(Resource, Default)]
pub struct Champs {
    /// Vers les buts des zombies en chasse.
    pub chasse: Arc<Champ>,
    /// Vers les buts des zombies attirés.
    pub attire: Arc<Champ>,
    en_cours: [Option<EnCours>; 2],
    /// Sources des deux champs en service.
    sources: [Vec<[i32; 2]>; 2],
}

impl Champs {
    /// Ce qu'un instantané en garde.
    pub fn sauver(&self) -> ChampsSauves {
        ChampsSauves {
            sources: self.sources.clone(),
            en_cours: [0, 1].map(|k| self.en_cours[k].as_ref().map(|c| (c.pret_au, c.sources.clone()))),
        }
    }

    /// Champs d'un instantané, sur la `grille` des tiles reprises : ceux en service sont
    /// recalculés tout de suite, ceux en cours relancés pour le même tick.
    pub fn reprendre(s: &ChampsSauves, grille: &Grille) -> Champs {
        let champ = |sources: &Vec<[i32; 2]>| {
            Arc::new(if sources.is_empty() { Champ::default() } else { calculer(grille, sources) })
        };
        Champs {
            chasse: champ(&s.sources[0]),
            attire: champ(&s.sources[1]),
            en_cours: [0, 1].map(|k| {
                s.en_cours[k].as_ref().map(|(pret_au, sources)| EnCours {
                    pret_au: *pret_au,
                    recu: lancer(grille.clone(), sources.clone()),
                    sources: sources.clone(),
                })
            }),
            sources: s.sources.clone(),
        }
    }

    /// Les deux champs dans la tile `t`.
    pub fn dans(&self, t: TileId) -> Pages<'_> {
        Pages { chasse: self.chasse.dans(t), attire: self.attire.dans(t) }
    }
}

/// Lance le calcul hors de la simulation ; sur place si aucun thread ne démarre.
fn lancer(grille: Grille, sources: Vec<[i32; 2]>) -> Receiver<Champ> {
    let (envoi, recu) = bounded(1);
    let tache = {
        let envoi = envoi.clone();
        let (grille, sources) = (grille.clone(), sources.clone());
        move || {
            // Ceux qu'il lance pour l'aider en héritent.
            en_retrait(Retrait::Attendu);
            let _ = envoi.send(calculer(&grille, &sources));
        }
    };
    if let Err(e) = std::thread::Builder::new().name("champ".into()).spawn(tache) {
        warn!("champs : thread impossible ({e}), calcul sur place");
        let _ = envoi.send(calculer(&grille, &sources));
    }
    recu
}

/// Rend au système, hors de la simulation, la mémoire d'un champ remplacé : un quart de mégaoctet par tile, qu'il met des
/// millisecondes à reprendre.
fn liberer(champ: Arc<Champ>) {
    if champ.pages.is_empty() {
        return;
    }
    let tache = move || {
        en_retrait(Retrait::Fond);
        drop(champ);
    };
    // Sans thread, la tâche est lâchée ici, et le champ avec elle.
    let _ = std::thread::Builder::new().name("champ".into()).spawn(tache);
}

/// But d'un zombie, et son carré de [`REGROUPEMENT`] cases.
type But = ([i32; 2], Pos);

/// Buts des zombies dans l'état `etat`, un par carré de [`REGROUPEMENT`] cases : celui du premier, dans l'ordre des tiles
/// puis des zombies.
fn buts<'a>(tiles: impl Iterator<Item = &'a Zombies>, etat: Etat) -> BTreeMap<[i32; 2], Pos> {
    let mut releves: Vec<(&Zombies, Vec<But>)> =
        tiles.filter(|z| z.en_quete && !z.liste.is_empty()).map(|z| (z, Vec::new())).collect();
    en_parallele(
        &mut releves,
        SUR_PLACE,
        |(z, _)| z.liste.len(),
        |(z, siens)| {
            for zombie in z.en_quete().filter(|z| z.etat == etat) {
                let carre = case_globale(zombie.but).map(|c| c.div_euclid(REGROUPEMENT));
                // Une meute court vers la même proie : un but de suite par carré suffit.
                if siens.last().is_none_or(|x| x.0 != carre) {
                    siens.push((carre, zombie.but));
                }
            }
        },
    );
    let mut buts = BTreeMap::new();
    for (carre, but) in releves.into_iter().flat_map(|x| x.1) {
        buts.entry(carre).or_insert(but);
    }
    buts
}

/// Reprend les champs arrivés à leur tick, puis lance ceux de cette période.
pub fn mettre_a_jour(
    tick: Res<Tick>,
    actives: Res<TilesActives>,
    tiles: Query<(&TileActive, &Zombies)>,
    mut champs: ResMut<Champs>,
) {
    let t = tick.0;
    for k in 0..2 {
        if champs.en_cours[k].as_ref().is_some_and(|c| c.pret_au <= t)
            && let Some(c) = champs.en_cours[k].take()
        {
            // Un calcul perdu (thread paniqué) laisse un champ vide : les zombies vont droit.
            let champ = Arc::new(crate::telemetrie::mesurer("champ", || c.recu.recv()).unwrap_or_default());
            champs.sources[k] = c.sources;
            let remplace = if k == 0 { &mut champs.chasse } else { &mut champs.attire };
            liberer(std::mem::replace(remplace, champ));
        }
        if t % PERIODE != k as u64 * PERIODE / 2 || champs.en_cours[k].is_some() {
            continue;
        }
        let etat = if k == 0 { Etat::Chasse } else { Etat::Attire };
        let buts = buts(actives.0.values().filter_map(|&e| tiles.get(e).ok()).map(|x| x.1), etat);
        if buts.is_empty() {
            let vide = Arc::new(Champ::default());
            champs.sources[k] = Vec::new();
            if k == 0 {
                champs.chasse = vide;
            } else {
                champs.attire = vide;
            }
            continue;
        }
        let grille = Grille::active(&actives, |e| tiles.get(e).ok().map(|(a, _)| a.terrain.clone()));
        // Un but sur un mur ou dans un bâtiment : la case praticable la plus proche.
        let sources: BTreeSet<[i32; 2]> =
            buts.into_values().filter_map(|p| grille.case_proche(p, ACCROCHE, P_ZOMBIE)).map(case_globale).collect();
        let sources: Vec<[i32; 2]> = sources.into_iter().collect();
        let recu = lancer(grille, sources.clone());
        champs.en_cours[k] = Some(EnCours { pret_au: t + DELAI, recu, sources });
    }
}

#[cfg(test)]
mod tests {
    use super::calcul::distance;
    use super::*;
    use crate::routes::grille::centre;
    use crate::tiles::terrain::{Obstacle, P_BATI, P_PIETON, Terrain};

    const T: TileId = TileId { ix: 146, iy: 6837 };

    /// Mur nord-sud en i = 250, de j = 200 à j = 300 : on passe au nord ou au sud.
    fn grille_avec_mur() -> Grille {
        let mut te = Terrain::mer(T);
        for j in 0..GRID {
            for i in 0..GRID {
                te.passage[j * GRID + i] =
                    if i == 250 && (200..=300).contains(&j) { P_BATI } else { P_PIETON | P_ZOMBIE };
            }
        }
        Grille::new([(T, Arc::new(te))].into_iter().collect())
    }

    fn pente(champ: &Champ, p: Pos) -> Option<[f32; 2]> {
        champ.dans(p.tile).pente(p.local)
    }

    #[test]
    fn le_champ_contourne_le_mur() {
        let g = grille_avec_mur();
        let source = [T.ix * G + 260, T.iy * G + 250];
        let champ = calculer(&g, &[source]);
        let valeur = |c| distance(&g, &[source], c);
        assert_eq!(valeur(source), 0);
        // Juste de l'autre côté du mur : le détour par un bout du mur (≈ 220 m) au lieu de 20 m.
        let derriere = [T.ix * G + 240, T.iy * G + 250];
        let d = f32::from(valeur(derriere)) * UNITE;
        assert!(d > 200.0 && d < 250.0, "{d} m");
        // Le mur lui-même et ce qui est au-delà de la portée ne sont pas atteints.
        assert_eq!(valeur([T.ix * G + 250, T.iy * G + 250]), INF);
        // La pente, au pied du mur, longe le mur (nord ou sud) au lieu d'y foncer.
        let p = centre(derriere);
        let dir = pente(&champ, p).unwrap();
        assert!(dir[1].abs() > 0.7, "{dir:?}");
        // En descendant la pente, on arrive à la source.
        let mut q = p;
        for _ in 0..2000 {
            let Some(d) = pente(&champ, q) else { break };
            q = q.offset([d[0] * 1.0, d[1] * 1.0]);
            assert!(g.passe(q, P_ZOMBIE), "dans le mur en {q:?}");
        }
        assert!(case_globale(q) == source || q.distance(centre(source)) < 3.0, "{q:?}");
    }

    #[test]
    fn la_foule_contourne_ou_attaque_selon_le_cout() {
        // Le même mur, bâti : 20 m tout droit ou 220 m de détour.
        let (source, derriere) = ([T.ix * G + 260, T.iy * G + 250], [T.ix * G + 240, T.iy * G + 250]);
        // Distance de derrière le mur (m), et par où la foule part.
        let champ = |cout: u16| {
            let mut te = Terrain::mer(T);
            te.passage.fill(P_PIETON | P_ZOMBIE);
            let mur: Vec<u32> = (200..=300).map(|j| j * GRID as u32 + 250).collect();
            te.fermer(&mur, Obstacle { vue: false, hauteur: 110, cout, allure: 0, porte: false });
            let g = Grille::new([(T, Arc::new(te))].into_iter().collect());
            let d = f32::from(distance(&g, &[source], derriere)) * UNITE;
            (d, pente(&calculer(&g, &[source]), centre(derriere)).unwrap())
        };
        // Quarante cases de rue (80 m) : on y va tout droit.
        let (d, dir) = champ(40);
        assert!((d - 120.0).abs() < 0.1, "20 cases et 40 de plus");
        assert!(dir[0] > 0.9, "{dir:?}");
        // Deux cents cases (400 m) : le détour est plus court.
        let (d, dir) = champ(200);
        assert!(d > 200.0 && d < 250.0, "{d} m");
        assert!(dir[1].abs() > 0.7, "{dir:?}");
    }

    #[test]
    fn sans_source_ou_hors_des_tiles() {
        let g = grille_avec_mur();
        assert!(calculer(&g, &[]).pages.is_empty());
        // Source hors des tiles actives : rien.
        assert!(calculer(&g, &[[0, 0]]).pages.is_empty());
        assert_eq!(pente(&Champ::default(), centre([T.ix * G, T.iy * G])), None);
    }
}
