//! Bâtiments retouchés par les mods et le scénario (B-02, G-06) : la chaîne les ignore, le serveur les
//! applique à chaque lecture d'une tile ([`beta1_common::surcharges`]).
//!
//! Ils sont vérifiés une fois, au démarrage ([`Publication::retoucher`]) : un bâtiment que la publication
//! n'a pas, un bâtiment ajouté qui enferme une rue ou une cour se signalent, sans rien empêcher. Une
//! nouvelle publication peut avoir perdu un bâtiment ; le monde s'en passe.

use beta1_common::geo::TileId;
use beta1_common::surcharges::{self, AJOUTE, Grilles, Retouche, Retouches};
use beta1_common::tile::codes::OCC_SEA;
use beta1_common::tile::sections::{self, Building, CELLS};
use beta1_common::tile::{self, SectionId, Tile};

use super::Publication;

/// Bâtiments d'une tile, dans l'ordre de sa section, et cases de 2 m qui en dépendent, tels que la chaîne les
/// publie.
pub(super) fn publies(t: &Tile<'_>) -> Result<(Vec<Building>, Grilles), String> {
    let section = |s: SectionId| t.section(s).map_err(|_| format!("section {} illisible", s.name()));
    let occupation = match section(SectionId::Occupation)? {
        Some(b) => sections::occupation(&b).map_err(|_| "occupation invalide".to_owned())?.to_vec(),
        None => vec![OCC_SEA; CELLS],
    };
    let franchissable = match section(SectionId::Passable)? {
        Some(b) => Some(sections::passable(&b).map_err(|_| "franchissable invalide".to_owned())?),
        None => None,
    };
    let exclues = match section(SectionId::Zone)? {
        Some(b) => sections::zone(&b).map_err(|_| "zone invalide".to_owned())?.excluded,
        None => None,
    };
    let batiments = match section(SectionId::Buildings)? {
        Some(b) => sections::buildings(&b).map_err(|_| "bâtiments invalides".to_owned())?,
        None => Vec::new(),
    };
    Ok((batiments, Grilles { occupation, franchissable, exclues }))
}

impl Publication {
    /// Ce que les mods et le scénario changent dans la tile `t`.
    pub fn retouche(&self, t: TileId) -> Option<&Retouche> {
        self.retouches.de(t)
    }

    /// Ce que les mods et le scénario changent aux bâtiments.
    pub fn retouches(&self) -> &Retouches {
        &self.retouches
    }

    /// Bâtiments de la tile `t`, retouchés, dans l'ordre du client ; aucun si elle est illisible ou hors des données.
    pub fn batiments(&self, t: TileId) -> Vec<Building> {
        let Some(mut bats) = self.batiments_publies(t) else { return Vec::new() };
        if let Some(r) = self.retouche(t) {
            r.batiments(&mut bats);
        }
        bats
    }

    /// Bâtiments de la tile `t` tels que la chaîne les publie ; `None` si elle est illisible ou hors des données.
    fn batiments_publies(&self, t: TileId) -> Option<Vec<Building>> {
        let octets = self.lire(t).ok().flatten()?;
        match tile::decode(&octets, true).ok()?.section(SectionId::Buildings).ok()? {
            Some(b) => sections::buildings(&b).ok(),
            None => Some(Vec::new()),
        }
    }

    /// Retouche les bâtiments de la publication ; rend ce qu'il faut en signaler.
    pub fn retoucher(&mut self, mut retouches: Retouches) -> Vec<String> {
        let mut remarques = Vec::new();
        let touchees: Vec<(TileId, Retouche)> = retouches.iter().map(|(t, r)| (t, r.clone())).collect();
        for (t, r) in &touchees {
            let ou = format!("tile ({}, {})", t.ix, t.iy);
            if !self.contient(*t) {
                remarques.push(format!("{ou} : hors des données, ses bâtiments ne changent pas"));
                continue;
            }
            let mut bats = self.batiments_publies(*t).unwrap_or_default();
            let designes = r.supprimes.iter().chain(r.endommages.iter().map(|(id, _)| id)).filter(|id| **id < AJOUTE);
            for id in designes.filter(|id| !bats.iter().any(|b| b.id == **id)) {
                remarques.push(format!("{ou} : aucun bâtiment {id}"));
            }
            // Ce que les bâtiments supprimés couvraient chez leurs voisines se libère aussi.
            retouches.deborder(*t, &r.batiments(&mut bats));
        }
        self.retouches = retouches;
        for (t, _) in &touchees {
            match self.enfermees(*t) {
                0 => {}
                n => remarques.push(format!(
                    "tile ({}, {}) : un bâtiment ajouté enferme {n} cases de 2 m, où l'on ne passera plus à pied",
                    t.ix, t.iy
                )),
            }
        }
        remarques
    }

    /// Cases accessibles que la retouche de la tile `t` enferme.
    fn enfermees(&self, t: TileId) -> usize {
        let Some(octets) = self.lire(t).ok().flatten() else { return 0 };
        let lue = tile::decode(&octets, true).map_err(|_| String::new()).and_then(|tl| publies(&tl));
        let Ok((mut bats, mut grilles)) = lue else { return 0 };
        surcharges::appliquer(self.retouche(t), &mut bats, &mut grilles, |_| ()).1
    }
}
