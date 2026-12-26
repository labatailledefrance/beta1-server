//! Ceux qui voyagent à bord : qui ils sont ([`Passager`]), ce qu'il reste de places ([`Places`]), et lesquels partent
//! ensemble ([`choisir`]). Les navettes de débarquement, les quais, l'héliportage et les convois de colons comptent ainsi de
//! la même façon.

use std::collections::BTreeMap;

use beta1_common::catalogue::TypeNavire;

use crate::catalogue::Catalogue;
use crate::sante::Sante;
use crate::unites::{ABord, Unite};

/// Une unité à bord d'un navire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Passager {
    /// Sa formation (membre direct) : les numéros suivent l'ordre de l'organigramme.
    pub formation: u32,
    /// Son rang dans sa formation.
    pub rang: u16,
    /// Son numéro.
    pub numero: u32,
    /// C'est un véhicule.
    pub vehicule: bool,
    /// Un véhicule, ou quelqu'un d'apte : il débarque ; les blessés gardent leur lit à bord.
    pub valide: bool,
    /// Masse d'un véhicule (kg) ; les gens à pied ne se pèsent pas.
    pub masse: u32,
    /// Ceux que porte un véhicule : ils comptent parmi les gens à pied.
    pub dedans: u16,
}

impl Passager {
    /// L'unité `u`, telle qu'elle est à bord.
    pub fn de(catalogue: &Catalogue, u: &Unite, sante: Option<&Sante>) -> Passager {
        let moteur = catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref());
        Passager {
            formation: u.formation,
            rang: u.rang,
            numero: u.numero,
            vehicule: moteur.is_some(),
            valide: sante.is_none_or(|s| !s.inapte()),
            masse: moteur.map_or(0, |v| v.masse as u32),
            dedans: 0,
        }
    }
}

/// Ce qu'un engin, un navire ou un aéronef peut encore prendre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Places {
    /// Gens à pied, ceux que portent les véhicules compris.
    pub a_pied: usize,
    /// Véhicules.
    pub vehicules: usize,
    /// Masse des véhicules (kg).
    pub masse: u32,
}

impl Places {
    /// Celles d'un engin de débarquement vide.
    pub fn de(t: &TypeNavire) -> Places {
        Places { a_pied: usize::from(t.passagers), vehicules: usize::from(t.vehicules), masse: t.charge as u32 }
    }

    /// `p` prend la sienne ; faux s'il n'y en a pas.
    pub fn prendre(&mut self, p: &Passager) -> bool {
        let (a_pied, vehicules) = if p.vehicule { (usize::from(p.dedans), 1) } else { (1, 0) };
        let reste =
            (self.a_pied.checked_sub(a_pied), self.vehicules.checked_sub(vehicules), self.masse.checked_sub(p.masse));
        let (Some(a_pied), Some(vehicules), Some(masse)) = reste else { return false };
        *self = Places { a_pied, vehicules, masse };
        true
    }
}

/// Ceux que porte chaque navire, chaque aéronef et chaque véhicule, par son numéro.
pub fn passagers<'a>(
    catalogue: &Catalogue,
    a_bord: impl Iterator<Item = (&'a Unite, &'a ABord, Option<&'a Sante>)>,
) -> BTreeMap<u32, Vec<Passager>> {
    let mut passagers: BTreeMap<u32, Vec<Passager>> = BTreeMap::new();
    for (u, b, sante) in a_bord {
        passagers.entry(b.vehicule).or_default().push(Passager::de(catalogue, u, sante));
    }
    let dedans: BTreeMap<u32, u16> = passagers.iter().map(|(n, v)| (*n, v.len() as u16)).collect();
    for p in passagers.values_mut().flatten().filter(|p| p.vehicule) {
        p.dedans = dedans.get(&p.numero).copied().unwrap_or(0);
    }
    passagers
}

/// Ce qu'un engin qui a ces `places` charge parmi `a_bord`, rangés par formation
/// puis par rang : la première formation, entière si elle tient, sinon ce qui en tient (un
/// peloton de chars sur un engin à un char) ; puis, dans la place qui reste, les formations
/// entières du même ensemble (`sommet` : le régiment), dans l'ordre.
pub fn choisir(a_bord: &[Passager], mut places: Places, sommet: impl Fn(u32) -> u32) -> Vec<u32> {
    let mut pris: Vec<u32> = Vec::new();
    let mut regiment = None;
    for groupe in a_bord.chunk_by(|a, b| a.formation == b.formation) {
        if places.a_pied == 0 && places.vehicules == 0 {
            break;
        }
        let s = sommet(groupe[0].formation);
        if regiment.is_some_and(|r| r != s) {
            continue;
        }
        let mut apres = places;
        let entier = groupe.iter().all(|p| apres.prendre(p));
        if !entier && regiment.is_some() {
            continue;
        }
        pris.extend(groupe.iter().filter(|p| places.prendre(p)).map(|p| p.numero));
        // Rien n'en tient (des véhicules seuls, sur un engin qui n'en porte pas) : la suivante.
        if !pris.is_empty() {
            regiment = Some(s);
        }
    }
    pris
}

/// Ce que porte chacun, par son numéro : (à pied, véhicules) ; ceux que porte un véhicule embarqué comptent aussi
/// pour le navire ou le train.
pub fn charges<'a>(catalogue: &Catalogue, a_bord: impl Iterator<Item = (&'a Unite, &'a ABord)>) -> Charges {
    let mut charges = Charges::new();
    let mut embarques = Vec::new();
    for (u, b) in a_bord {
        let c = charges.entry(b.vehicule).or_default();
        if catalogue.est_vehicule(u.genre) {
            c.1 += 1;
            embarques.push((u.numero, b.vehicule));
        } else {
            c.0 += 1;
        }
    }
    for (vehicule, porteur) in embarques {
        let dedans = charges.get(&vehicule).map_or(0, |c| c.0);
        charges.entry(porteur).or_default().0 += dedans;
    }
    charges
}

/// Voir [`charges`].
pub type Charges = BTreeMap<u32, (usize, usize)>;

#[cfg(test)]
mod tests {
    use super::*;

    /// Formations de (à pied, véhicules), dans l'ordre ; les unités sont numérotées à la suite.
    fn a_bord(formations: &[(u32, u32)]) -> Vec<Passager> {
        let mut v = Vec::new();
        for (f, &(a_pied, vehicules)) in formations.iter().enumerate() {
            for rang in 0..a_pied + vehicules {
                v.push(Passager {
                    formation: f as u32,
                    rang: rang as u16,
                    numero: v.len() as u32,
                    vehicule: rang >= a_pied,
                    valide: true,
                    masse: if rang >= a_pied { 25_000 } else { 0 },
                    dedans: 0,
                });
            }
        }
        v
    }

    /// Places à pied et pour des véhicules, sans regarder leur masse.
    fn places(a_pied: usize, vehicules: usize) -> Places {
        Places { a_pied, vehicules, masse: u32::MAX }
    }

    #[test]
    fn formations_entieres_dans_l_ordre() {
        // Trois groupes de neuf et leur VBCI, sur un EDA-R (deux véhicules) : les deux premiers.
        let b = a_bord(&[(9, 1), (9, 1), (9, 1)]);
        assert_eq!(choisir(&b, places(120, 2), |_| 0), (0..20).collect::<Vec<_>>());
        // Sur un EDA-S (un véhicule) : un groupe par voyage.
        assert_eq!(choisir(&b, places(60, 1), |_| 0), (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn la_place_qui_reste_au_meme_regiment() {
        // Le groupe du VBCI ne laisse pas de place à un autre véhicule : le commandement à pied
        // du même régiment monte, pas celui du suivant.
        let b = a_bord(&[(9, 1), (9, 1), (6, 0), (6, 0)]);
        let regiment = |f: u32| if f == 3 { 1 } else { 0 };
        assert_eq!(choisir(&b, places(60, 1), regiment), (0..10).chain(20..26).collect::<Vec<_>>());
    }

    #[test]
    fn une_formation_trop_grande_se_coupe() {
        // Un peloton de quatre chars : un par voyage ; rien ne monte avec, faute de place.
        let b = a_bord(&[(0, 4), (3, 0)]);
        assert_eq!(choisir(&b, places(0, 1), |_| 0), vec![0]);
        // Aucune place pour un véhicule : la formation suivante.
        assert_eq!(choisir(&b, places(10, 0), |_| 0), vec![4, 5, 6]);
        assert!(choisir(&[], places(10, 2), |_| 0).is_empty());
        assert!(choisir(&b, places(0, 0), |_| 0).is_empty());
    }

    #[test]
    fn les_vehicules_se_pesent() {
        // Trois Griffon sur un engin qui en porterait deux, mais n'enlève que 40 t : un seul, et ses hommes.
        let mut b = a_bord(&[(9, 1), (9, 1), (6, 0)]);
        let engin = |masse| Places { a_pied: 60, vehicules: 2, masse };
        assert_eq!(choisir(&b, engin(40_000), |_| 0), (0..10).chain(20..26).collect::<Vec<_>>());
        // Plus lourd que l'engin : le véhicule reste, ceux de sa formation passent.
        assert_eq!(choisir(&b[..10], engin(20_000), |_| 0), (0..9).collect::<Vec<_>>());
        // Ceux qu'il porte déjà prennent leur place à pied.
        b[9].dedans = 55;
        assert_eq!(choisir(&b[..10], engin(40_000), |_| 0), (0..9).collect::<Vec<_>>());
    }
}
