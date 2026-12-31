//! Ponts du génie (A-08, B-05, CONSTRUCTIONS.md, franchissement) : où ils tiennent, dans quel ordre leurs modules se
//! bâtissent et se démontent, et les passages qu'ils ouvrent aux convois.
//!
//! Bâti, un pont ouvre les cases d'eau de son emprise ([`crate::tiles::Fermeture::Pont`]). Un pont flottant avance
//! depuis la berge, module après module, et se replie par la fin, comme on l'a bâti : ses pontonniers ont toujours
//! derrière eux de quoi revenir. Où un élément tient, et ce qui le suit : `beta1_common::pont`, le même code que le
//! fantôme du client.

use std::collections::BTreeSet;

use beta1_common::catalogue::PontDuGenie;
use beta1_common::emprise::{CASE, Emprise};
use beta1_common::geo::{Pos, TileId};
use beta1_common::pont::{self, Dessous};
use beta1_common::protocol::RefusChantier;
use beta1_common::tile::passage::eau_douce;

use super::{Construction, Ouvrage};
use crate::catalogue::Catalogue;
use crate::tiles::terrain::{P_BATI, Terrain, a_pied, centre_de_case};

/// Ce qui touche la terre d'un élément de pont du génie, à la pose ; rien pour une autre construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Appuis {
    /// Il touche la berge, par un bout ou par un flanc.
    pub berge: bool,
    /// Ses bouts qui touchent la terre : l'avant de son axe, puis l'arrière.
    pub bouts: [bool; 2],
}
crate::etat::format::sauver_struct!(Appuis { berge, bouts });

/// Retrait du point de passage d'un pont, de son bout (m) : une demi-case, il est encore dessus.
const RETRAIT: f32 = 1.0;

/// Ce qu'il y a sous la case `k` : ni un autre pont du génie, ni une construction qui la ferme n'y change rien.
fn dessous(terrain: &Terrain, k: usize) -> Dessous {
    let naturel = terrain.naturel(k as u32);
    if !terrain.pontee(k as u32) && a_pied(naturel) {
        let encombree = terrain.ensevelie(k as u32) || terrain.encombree(k as u32);
        return if encombree { Dessous::Rien } else { Dessous::Terre };
    }
    let eau = naturel & P_BATI == 0 && terrain.occupation.get(k).is_some_and(|&o| eau_douce(o));
    if eau { Dessous::Eau } else { Dessous::Rien }
}

/// Un élément du pont `p` tient-il sur l'emprise `e`, parmi les constructions `toutes` ? Ce qui y touche la terre ; la
/// raison du refus sinon.
pub(super) fn juger<'a>(
    catalogue: &Catalogue,
    p: PontDuGenie,
    e: &Emprise,
    toutes: &[&Construction],
    terrain: impl Fn(TileId) -> Option<&'a Terrain>,
) -> Result<Appuis, RefusChantier> {
    let sous = |t: TileId, k: usize| terrain(t).map_or(Dessous::Rien, |x| dessous(x, k));
    if !pont::tient(p, e, sous) {
        return Err(RefusChantier::Terrain);
    }
    let suit = |o: &&Construction| module(catalogue, o).is_some_and(|m| pont::se_suivent(e, &m)) && !o.demontage;
    let mut appuis = Appuis { berge: pont::a_la_berge(e, sous), ..Appuis::default() };
    if p == PontDuGenie::Flottant && !appuis.berge && !toutes.iter().any(suit) {
        return Err(RefusChantier::Appui);
    }
    for (t, k) in e.cases() {
        let [long, _] = e.repere(centre_de_case(t, k));
        if long.abs() > e.demi[0] - CASE && sous(t, k) == Dessous::Terre {
            appuis.bouts[usize::from(long < 0.0)] = true;
        }
    }
    Ok(appuis)
}

/// Emprise d'un module de pont flottant ; `None` pour une autre construction.
fn module(catalogue: &Catalogue, c: &Construction) -> Option<Emprise> {
    let t = catalogue.construction(c.genre)?;
    (t.pont == Some(PontDuGenie::Flottant)).then(|| Emprise::de(t, c.pos, c.cap))
}

/// Des bâtisseurs peuvent travailler au module `c` d'un pont flottant : à bâtir, il touche la berge ou un module
/// bâti ; à démonter, aucun de ceux qui le touchent n'a été posé après lui. Toujours, pour une autre construction, sans
/// que `toutes` soit demandé.
pub fn a_son_tour<'a>(
    catalogue: &Catalogue,
    c: &Construction,
    toutes: impl FnOnce() -> &'a [&'a Construction],
) -> bool {
    let Some(e) = module(catalogue, c) else { return true };
    let mut voisins = toutes().iter().filter(|o| module(catalogue, o).is_some_and(|m| pont::se_suivent(&e, &m)));
    match c.ouvrage() {
        Some(Ouvrage::Batir) => c.appuis.berge || voisins.any(|o| o.batie()),
        Some(Ouvrage::Demonter) => voisins.all(|o| o.numero < c.numero),
        Some(Ouvrage::Reparer) | None => true,
    }
}

/// Numéros des modules du pont flottant dont `c` fait partie, elle comprise ; vide pour une autre construction.
pub(super) fn chaine<'a>(
    catalogue: &Catalogue,
    c: &Construction,
    toutes: impl Iterator<Item = &'a Construction>,
) -> BTreeSet<u32> {
    let Some(e) = module(catalogue, c) else { return BTreeSet::new() };
    let mut reste: Vec<(u32, Emprise)> = toutes.filter_map(|o| Some((o.numero, module(catalogue, o)?))).collect();
    let mut chaine = BTreeSet::from([c.numero]);
    let mut file = vec![e];
    while let Some(e) = file.pop() {
        reste.retain(|(n, m)| {
            let suit = pont::se_suivent(&e, m);
            if suit && chaine.insert(*n) {
                file.push(*m);
            }
            !suit
        });
    }
    chaine
}

/// Point de passage du bout `arriere` ou avant de l'emprise.
fn bout(e: &Emprise, arriere: usize) -> Pos {
    let d = (e.demi[0] - RETRAIT) * if arriere == 0 { 1.0 } else { -1.0 };
    e.centre.offset([e.axe[0] * d, e.axe[1] * d])
}

/// Les passages qu'ouvrent les ponts du génie bâtis, d'une terre à l'autre : les deux bouts de chaque pont d'assaut, et de
/// chaque suite de modules flottants qui va d'une berge à l'autre. Par numéro de construction.
pub fn passages<'a>(catalogue: &Catalogue, toutes: impl Iterator<Item = &'a Construction>) -> Vec<[Pos; 2]> {
    let mut baties: Vec<(&Construction, PontDuGenie, Emprise)> = toutes
        .filter(|c| c.batie() && !c.demontage)
        .filter_map(|c| {
            let t = catalogue.construction(c.genre)?;
            Some((c, t.pont?, Emprise::de(t, c.pos, c.cap)))
        })
        .collect();
    baties.sort_unstable_by_key(|x| x.0.numero);
    let (assaut, flottants): (Vec<_>, Vec<_>) = baties.into_iter().partition(|x| x.1 == PontDuGenie::Assaut);
    let mut passages: Vec<[Pos; 2]> = assaut.iter().map(|(_, _, e)| [bout(e, 0), bout(e, 1)]).collect();
    let modules: Vec<(&Construction, Emprise)> = flottants.into_iter().map(|(c, _, e)| (c, e)).collect();
    for (k, (c, e)) in modules.iter().enumerate() {
        for depart in (0..2).filter(|&b| c.appuis.bouts[b]) {
            // Une suite se trouve par ses deux bouts : gardée depuis celui du plus petit numéro.
            if let Some((fin, arrivee)) = suivre(&modules, k, depart)
                && (k, depart) < (fin, arrivee)
            {
                passages.push([bout(e, depart), bout(&modules[fin].1, arrivee)]);
            }
        }
    }
    passages
}

/// Suit les `modules` bout à bout depuis le bout `entree` du `k`-ième : le module et le bout où la terre revient.
fn suivre(modules: &[(&Construction, Emprise)], mut k: usize, mut entree: usize) -> Option<(usize, usize)> {
    for _ in 0..modules.len() {
        let (c, e) = &modules[k];
        let sortie = 1 - entree;
        if c.appuis.bouts[sortie] {
            return Some((k, sortie));
        }
        let devant = |m: &Emprise| (e.repere(m.centre)[0] < 0.0) == (sortie == 1);
        let suivant = modules.iter().position(|(_, m)| pont::se_suivent(e, m) && devant(m))?;
        entree = usize::from(modules[suivant].1.repere(e.centre)[0] < 0.0);
        k = suivant;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::IdConstruction;

    const T: TileId = TileId { ix: 146, iy: 6837 };

    fn catalogue() -> Catalogue {
        let mods = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mods");
        crate::catalogue::charger(&mods, &["base".to_owned()]).unwrap()
    }

    /// Cinq modules bout à bout, d'ouest en est, bâtis ; le premier touche la berge ouest, le dernier l'autre.
    fn pont(catalogue: &Catalogue) -> Vec<Construction> {
        let genre = catalogue.id_construction("pont-flottant").unwrap();
        let module = |k: u32| {
            let pos = Pos { tile: T, local: [k as f32 * 10.0, 0.0] };
            let mut c = Construction::nouvelle(k, (genre, catalogue.construction(genre).unwrap()), (pos, 0, 0), true);
            c.appuis = Appuis { berge: k == 0 || k == 4, bouts: [k == 4, k == 0] };
            c
        };
        (0..5).map(module).collect()
    }

    fn tour(catalogue: &Catalogue, c: &[Construction]) -> Vec<u32> {
        let toutes: Vec<&Construction> = c.iter().collect();
        toutes.iter().filter(|c| a_son_tour(catalogue, c, || &toutes[..])).map(|c| c.numero).collect()
    }

    #[test]
    fn un_module_se_batit_depuis_la_berge_et_se_replie_par_la_fin() {
        let catalogue = catalogue();
        let mut c = pont(&catalogue);
        for m in &mut c {
            m.travail = 0;
        }
        assert_eq!(tour(&catalogue, &c), [0, 4], "ceux qui touchent une berge");
        c[0].travail = c[0].duree;
        assert_eq!(tour(&catalogue, &c), [0, 1, 4]);
        let mut c = pont(&catalogue);
        for m in &mut c {
            m.demontage = true;
        }
        assert_eq!(tour(&catalogue, &c), [4], "le dernier posé");
        c.pop();
        assert_eq!(tour(&catalogue, &c), [3]);
    }

    #[test]
    fn une_chaine_est_tout_le_pont() {
        let catalogue = catalogue();
        let mut c = pont(&catalogue);
        assert_eq!(chaine(&catalogue, &c[2], c.iter()), BTreeSet::from([0, 1, 2, 3, 4]));
        c.remove(2);
        assert_eq!(chaine(&catalogue, &c[0], c.iter()), BTreeSet::from([0, 1]), "rompu, chacun son bout");
        let assaut = catalogue.id_construction("pont-assaut").unwrap();
        let seul = autre(&catalogue, assaut);
        assert!(chaine(&catalogue, &seul, c.iter()).is_empty(), "un pont d'assaut n'en a pas");
    }

    fn autre(catalogue: &Catalogue, genre: IdConstruction) -> Construction {
        let pos = Pos { tile: T, local: [0.0, 200.0] };
        Construction::nouvelle(9, (genre, catalogue.construction(genre).unwrap()), (pos, 0, 0), true)
    }

    #[test]
    fn les_passages_vont_d_une_terre_a_l_autre() {
        let catalogue = catalogue();
        let abscisses = |c: &[Construction]| -> Vec<[f32; 2]> {
            passages(&catalogue, c.iter()).iter().map(|p| p.map(|x| x.local[0])).collect()
        };
        let mut c = pont(&catalogue);
        assert_eq!(abscisses(&c), [[-4.0, 44.0]], "un seul, d'un bout à l'autre");
        // Posé dans l'autre sens, un module ne change rien ; un pont d'assaut fait le sien.
        c[2].cap = 128;
        c.push(autre(&catalogue, catalogue.id_construction("pont-assaut").unwrap()));
        assert_eq!(abscisses(&c), [[12.0, -12.0], [-4.0, 44.0]]);
        // Un module en chantier, ou qu'on démonte, le coupe ; sans l'autre berge, il ne mène nulle part.
        c.pop();
        c[3].travail = 0;
        assert!(abscisses(&c).is_empty());
        let mut c = pont(&catalogue);
        c[3].demontage = true;
        assert!(abscisses(&c).is_empty());
        c.truncate(3);
        assert!(abscisses(&c).is_empty());
    }
}
