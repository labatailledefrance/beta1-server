//! Entassement et franchissement d'obstacles (A-05, ZOMBIES.md). Une construction bâtie ferme ses
//! cases ([`Terrain::fermer`]) ; un zombie qui court vers un but y passe pourtant de deux façons :
//!
//! - il la **traverse**, au ralenti, si elle n'arrête personne (barbelés, chevaux de frise) ;
//! - il monte sur le **tas** à son pied, fait des zombies qui s'y pressent et des corps déjà tombés
//!   là, quand le tas est assez haut pour elle ([`TypeZombie::tas_pour`]). Sur l'obstacle, il passe
//!   à un autre de même hauteur, puis redescend de l'autre côté.
//!
//! Le tas se compte sur 100 m² : 5 × 5 cases de zombies autour de lui, et sa case de corps (10 m).
//! Pas de physique de pile : une analogie est un trop-plein, qui ne coule qu'au-dessus du seuil.

use beta1_common::geo::{Pos, TileId};
use beta1_common::tile::sections::GRID;

use super::{Etat, Zombie};
use crate::catalogue::TypeZombie;
use crate::corps::Corps;
use crate::tiles::terrain::{self, Fermee, P_EAU, P_ZOMBIE, Terrain};

/// Demi-côté du carré où l'on compte les zombies du tas (cases) : 5 × 5 cases, l'aire d'une case de
/// corps.
const DEMI: usize = 2;

/// Un zombie devant un obstacle, ou dessus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Grimpeur {
    /// Il court vers un but ; en errance, il n'attaque pas d'obstacle.
    presse: bool,
    /// Hauteur (cm) où il se tient déjà sur un obstacle, 0 dans des barbelés ; `None` : au sol.
    dessus: Option<u16>,
    /// Zombies et corps autour de lui, sur 100 m².
    tas: u32,
}

impl Grimpeur {
    /// Le zombie `z` de la tile `tile`, `occupation` : ses zombies par case.
    pub(super) fn new(z: &Zombie, tile: TileId, terrain: &Terrain, occupation: &[u8], corps: &Corps) -> Grimpeur {
        let case = terrain::case(z.local);
        let sous = case.and_then(|k| terrain.fermees.get(&(k as u32)));
        let corps = u32::from(corps.en(Pos { tile, local: z.local }));
        Grimpeur {
            presse: z.etat != Etat::Errance,
            // Dans des barbelés, il a les pieds au sol.
            dessus: sous.map(|f| if f.obstacle.allure == 0 { f.obstacle.hauteur } else { 0 }),
            tas: corps + case.map_or(0, |k| autour(occupation, k)),
        }
    }

    /// Entre-t-il sur la case fermée `f` ? Jamais là où la construction ne fait que couvrir ce
    /// qu'un zombie ne passe pas (un bâtiment, la mer).
    pub(super) fn passe(&self, f: &Fermee, tz: &TypeZombie) -> bool {
        if f.naturel & P_ZOMBIE == 0 || !(self.presse || self.dessus.is_some()) {
            return false;
        }
        let monter = f32::from(f.obstacle.hauteur.saturating_sub(self.dessus.unwrap_or(0))) / 100.0;
        f.obstacle.allure > 0 || self.tas as f32 >= tz.tas_pour(monter)
    }
}

/// Zombies sur le carré de 5 × 5 cases centré sur la case `k`, dans la tile.
fn autour(occupation: &[u8], k: usize) -> u32 {
    let (i, j) = (k % GRID, k / GRID);
    let bornes = |v: usize| v.saturating_sub(DEMI)..=(v + DEMI).min(GRID - 1);
    bornes(j).flat_map(|j| bornes(i).map(move |i| u32::from(occupation[j * GRID + i]))).sum()
}

/// Part de sa vitesse qu'un zombie garde là où il est : dans l'eau, dans des barbelés, sur un
/// obstacle qu'il escalade.
pub(super) fn allure(z: &Zombie, tz: &TypeZombie, terrain: &Terrain) -> f32 {
    let Some(k) = terrain::case(z.local) else { return 1.0 };
    let passage = terrain.passage[k];
    let eau = if passage & P_EAU != 0 { tz.facteur_eau } else { 1.0 };
    let sous = if passage & P_ZOMBIE != 0 { None } else { terrain.fermees.get(&(k as u32)) };
    eau * sous.map_or(1.0, |f| match f.obstacle.allure {
        0 => tz.escalade,
        a => f32::from(a) / 100.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::terrain::Obstacle;

    const T: TileId = TileId { ix: 146, iy: 6837 };

    fn obstacle(hauteur: u16, allure: u8) -> Obstacle {
        Obstacle { vue: false, hauteur, cout: 40, allure, porte: false }
    }

    fn type_zombie() -> TypeZombie {
        let racine = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mods");
        let c = crate::catalogue::charger(&racine, &["base".to_owned()]).unwrap();
        TypeZombie { entassement: 10.0, escalade: 0.25, facteur_eau: 0.5, ..c.zombies()[0].clone() }
    }

    /// Un terrain praticable partout ; trois colonnes fermées : un mur de 1 m, un de 2 m, des barbelés.
    fn terrain() -> Terrain {
        let mut t = Terrain::mer(T);
        t.passage.fill(P_ZOMBIE);
        for (i, o) in [(250, obstacle(100, 0)), (251, obstacle(200, 0)), (260, obstacle(100, 20))] {
            let cases: Vec<u32> = (0..GRID as u32).map(|j| j * GRID as u32 + i).collect();
            t.fermer(&cases, o);
        }
        t
    }

    fn zombie(etat: Etat, x: f32) -> Zombie {
        Zombie { etat, ..Zombie::new(1, crate::catalogue::IdZombie(0), [x, 1.0], 0.0) }
    }

    #[test]
    fn un_tas_assez_haut_franchit_le_mur() {
        let (tz, t) = (type_zombie(), terrain());
        let mur = |i: u32| t.fermees[&(250 * GRID as u32 + i)];
        let mut occupation = vec![0u8; GRID * GRID];
        let mut corps = Corps::default();
        let z = zombie(Etat::Chasse, -1.0);
        let passe = |occupation: &[u8], corps: &Corps, z: &Zombie, i: u32| {
            Grimpeur::new(z, T, &t, occupation, corps).passe(&mur(i), &tz)
        };
        // Neuf zombies au pied du mur de 1 m, il en faut dix ; un corps fait le dixième.
        for i in [247, 248, 249] {
            occupation[250 * GRID + i] = 3;
        }
        assert!(!passe(&occupation, &corps, &z, 250));
        corps.deposer(Pos { tile: T, local: z.local }, 1, 0);
        assert!(passe(&occupation, &corps, &z, 250));
        // Le mur de 2 m en demande quarante ; du haut de celui de 1 m, dix suffisent.
        occupation[250 * GRID + 250] = 4;
        assert!(!passe(&occupation, &corps, &z, 251));
        assert!(passe(&occupation, &corps, &zombie(Etat::Chasse, 1.0), 251));
        // En errance, il ne s'y attaque pas ; déjà dessus, il en redescend.
        assert!(!passe(&occupation, &corps, &zombie(Etat::Errance, -1.0), 250));
        assert!(passe(&occupation, &corps, &zombie(Etat::Errance, 1.0), 250));
    }

    #[test]
    fn les_barbeles_ralentissent_sans_arreter() {
        let (tz, t) = (type_zombie(), terrain());
        let barbeles = t.fermees[&(250 * GRID as u32 + 260)];
        let vide = vec![0u8; GRID * GRID];
        let seul = |z: &Zombie| Grimpeur::new(z, T, &t, &vide, &Corps::default());
        assert!(seul(&zombie(Etat::Chasse, 19.0)).passe(&barbeles, &tz));
        // Dans les barbelés, il n'est pas plus haut : ils ne servent pas de marche vers un mur.
        assert_eq!(seul(&zombie(Etat::Chasse, 21.0)).dessus, Some(0));
        // Il n'y entre pas en errance ; sa proie perdue de vue au milieu, il en sort.
        assert!(!seul(&zombie(Etat::Errance, 19.0)).passe(&barbeles, &tz));
        assert!(seul(&zombie(Etat::Errance, 21.0)).passe(&barbeles, &tz));
        // Allures : au sol, dans les barbelés, sur le mur.
        let v = |x: f32| allure(&zombie(Etat::Chasse, x), &tz, &t);
        assert_eq!([v(-1.0), v(21.0), v(1.0)], [1.0, 0.2, 0.25]);
        // Un mur bâti au-dessus de l'eau profonde ne se franchit pas.
        let mut mer = barbeles;
        mer.naturel = P_EAU;
        assert!(!seul(&zombie(Etat::Chasse, 19.0)).passe(&mer, &tz));
    }

    #[test]
    fn le_tas_s_arrete_au_bord_de_la_tile() {
        let plein = vec![1u8; GRID * GRID];
        assert_eq!(autour(&plein, 0), 9);
        assert_eq!(autour(&plein, GRID * GRID - 1), 9);
        assert_eq!(autour(&plein, 250 * GRID + 250), 25);
    }
}
