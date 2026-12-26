//! Travaux de mécanicien (SYSTEMES, véhicules) : ce que consomme une réparation, ou un entretien, à mesure qu'il avance.
//!
//! Chaque seconde, il demande ce qu'elle coûte de pièces, au prorata du travail entier ([`Reparation`]) ; ce qui est livré
//! dit ce qui s'en fait. Sans pièces, il attend.

use beta1_common::catalogue::{IdRessource, Reparation, UniteCompte};

use crate::catalogue::Catalogue;

/// À cette part près de ce que la seconde demande, c'est assez : les fractions d'une pièce s'arrondissent.
const PRESQUE: f32 = 0.05;

/// Pièces reçues et pas encore montées, dans l'ordre du coût du travail.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pieces(pub Vec<f32>);

impl Pieces {
    /// Rien de reçu encore pour le travail `r`.
    pub fn neuves(r: &Reparation) -> Pieces {
        Pieces(vec![0.0; r.cout.len()])
    }

    /// Ce qu'il manque pour faire la part `part` (0 à 1) du travail `r` ; ce qui se compte à la pièce se demande entier.
    pub fn manque(&self, catalogue: &Catalogue, r: &Reparation, part: f32) -> Vec<(IdRessource, f32)> {
        let lots = r.cout.iter().zip(&self.0).filter(|((_, q), recu)| !assez(**recu, q * part));
        lots.map(|(&(ressource, q), recu)| {
            let quantite = q * part - recu;
            let entier = catalogue.ressource(ressource).is_some_and(|t| t.unite == UniteCompte::Piece);
            (ressource, if entier { quantite.ceil() } else { quantite })
        })
        .collect()
    }

    /// Ajoute ce que `livre` donne de chaque ressource du travail `r`.
    pub fn recevoir(&mut self, r: &Reparation, livre: impl Fn(IdRessource) -> f32) {
        for (&(ressource, _), recu) in r.cout.iter().zip(&mut self.0) {
            *recu += livre(ressource);
        }
    }

    /// Fait du travail `r` la part `part`, ou ce que les pièces reçues en permettent ; rend ce qui est fait.
    pub fn monter(&mut self, r: &Reparation, part: f32) -> f32 {
        let lots = || r.cout.iter().map(|&(_, q)| q);
        let permis = lots().zip(&self.0).map(|(q, &recu)| if assez(recu, q * part) { part } else { recu / q });
        let faite = permis.fold(part, f32::min);
        for (q, recu) in lots().zip(&mut self.0) {
            *recu = (*recu - q * faite).max(0.0);
        }
        faite
    }
}

fn assez(recu: f32, voulu: f32) -> bool {
    recu >= voulu * (1.0 - PRESQUE)
}

crate::etat::format::sauver_newtype!(Pieces);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_pneu_sert_jusqu_au_bout() {
        let mods = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/mods"));
        let c = crate::catalogue::charger(mods, &["base".to_owned()]).unwrap();
        let (pneus, lubrifiant) =
            (c.id_ressource("pneus").unwrap(), c.id_ressource("lubrifiants-et-liquides-techniques").unwrap());
        let mut cout = vec![(pneus, 4.0), (lubrifiant, 40.0)];
        cout.sort_unstable_by_key(|x| x.0);
        let r = Reparation { cout, duree: 1200.0 };
        // Le travail entier, une seconde après l'autre : quatre pneus et quarante litres, pas un de plus.
        let (mut p, mut fait) = (Pieces::neuves(&r), 0.0f32);
        let mut pris = std::collections::BTreeMap::new();
        for _ in 0..1200 {
            let part = 1.0 / 1200.0;
            let manque = p.manque(&c, &r, part);
            for &(x, q) in &manque {
                assert!(x != pneus || q == 1.0, "un pneu ne se coupe pas : {q}");
                *pris.entry(x).or_insert(0.0) += q;
            }
            p.recevoir(&r, |x| manque.iter().find(|m| m.0 == x).map_or(0.0, |m| m.1));
            fait += p.monter(&r, part);
        }
        assert!((fait - 1.0).abs() < 1e-3, "{fait}");
        assert_eq!(pris[&pneus], 4.0);
        assert!((pris[&lubrifiant] - 40.0).abs() < 0.1, "{}", pris[&lubrifiant]);
        // Sans livraison, rien ne se fait ; avec la moitié d'une ressource, la moitié du travail.
        let mut p = Pieces::neuves(&r);
        assert_eq!(p.monter(&r, 0.1), 0.0);
        p.recevoir(&r, |x| if x == pneus { 4.0 } else { 2.0 });
        assert!((p.monter(&r, 0.1) - 0.05).abs() < 1e-6);
    }
}
