//! Travaux de mécanicien (SYSTEMES, véhicules) : ce que consomme une réparation, ou un entretien, à mesure qu'il avance.
//!
//! Chaque seconde, il demande ce qu'elle coûte de pièces, au prorata du travail entier ([`Reparation`]) ; ce qui est livré
//! dit ce qui s'en fait. Sans pièces, il attend.
//!
//! La [`BarreDeVie`] d'un navire ou d'un aéronef remonte ainsi, là où leur domaine dit qu'on les répare.
//!
//! Tout se fait seul à la vitesse 1 ; des mécaniciens présents la montent ([`Allures`], [`crate::mecaniciens`]).

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{IMMOBILISE, IdRessource, Reparation, UniteCompte};

use super::{Livraison, livrees};
use crate::app::{Tick, secondes};
use crate::catalogue::Catalogue;

/// Barre de vie entière, en points.
const PLEINE: f32 = u8::MAX as f32;
/// À cette part près de ce que la seconde demande, c'est assez : les fractions d'une pièce s'arrondissent.
const PRESQUE: f32 = 0.05;
/// Ce que dure un pas du travail (s).
const PAS: f32 = 1.0;

/// Vitesse du travail sur les engins où des mécaniciens sont à l'œuvre, par numéro.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Allures(pub BTreeMap<u32, f32>);

impl Allures {
    /// Celle du travail sur l'engin `numero` : 1 sans mécanicien.
    pub fn de(&self, numero: u32) -> f32 {
        self.0.get(&numero).copied().unwrap_or(1.0)
    }
}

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

/// Part de la réparation `r` à faire en `secondes`, sur ce qui a perdu `perte` points de sa barre de vie et a déjà la
/// part `fraction` du suivant.
pub fn a_faire(r: &Reparation, secondes: f32, perte: u8, fraction: f32) -> f32 {
    (secondes / r.duree).min((f32::from(perte) - fraction) / PLEINE)
}

/// Points entiers que rend la part `faite` d'une réparation à une barre de vie qui en a perdu `perte` ; `fraction`, la part
/// faite du point suivant, avance d'autant.
pub fn points_rendus(faite: f32, perte: u8, fraction: &mut f32) -> u8 {
    let faits = *fraction + faite * PLEINE;
    // À un cheveu de la fin, c'est fini : les parts d'un point s'arrondissent.
    let entiers = if f32::from(perte) - faits < 1e-3 { perte } else { faits as u8 };
    *fraction = (faits - f32::from(entiers)).max(0.0);
    entiers
}

fn assez(recu: f32, voulu: f32) -> bool {
    recu >= voulu * (1.0 - PRESQUE)
}

/// Barre de vie de ce que des mécaniciens réparent à mesure que les pièces arrivent (navire, aéronef) : avarié dès la
/// moitié perdue, puis perdu, et rien ne le répare plus.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BarreDeVie {
    /// Ce qui en est perdu (sur 255).
    perte: u8,
    /// Part réparée du point suivant.
    fraction: f32,
    /// Pièces reçues et pas encore posées ; `None` : il n'est pas en réparation.
    travaux: Option<Pieces>,
}

impl BarreDeVie {
    /// Ce qui en est perdu (sur 255).
    pub fn perte(&self) -> u8 {
        self.perte
    }

    /// Il a perdu au moins la moitié de sa barre.
    pub fn avarie(&self) -> bool {
        self.perte >= IMMOBILISE
    }

    /// Il l'a perdue toute.
    pub fn perdu(&self) -> bool {
        self.perte == u8::MAX
    }

    /// On le répare.
    pub fn en_reparation(&self) -> bool {
        self.travaux.is_some()
    }

    /// Porte à `perte` ce qui en est perdu ; `false` : rien n'a changé. Perdu, il n'est plus en réparation.
    pub fn entamer(&mut self, perte: u8) -> bool {
        let change = perte != self.perte;
        self.perte = perte;
        if self.perdu() {
            self.travaux = None;
        }
        change
    }

    /// Il a de quoi être réparé.
    pub fn a_reparer(&self) -> bool {
        self.perte > 0 && !self.perdu()
    }

    /// La réparation s'arrête : ce qui était reçu et pas encore posé reste sur place.
    pub fn delaisser(&mut self) {
        self.travaux = None;
    }

    /// Ce qu'il faut de pièces à la réparation `r`, qui va à la vitesse `allure`, pour la seconde qui vient ; elle commence,
    /// si ce n'est fait.
    pub fn manque(&mut self, catalogue: &Catalogue, r: &Reparation, allure: f32) -> Vec<(IdRessource, f32)> {
        let part = a_faire(r, PAS * allure, self.perte, self.fraction);
        self.travaux.get_or_insert_with(|| Pieces::neuves(r)).manque(catalogue, r, part)
    }

    /// Pose ce que `livre` donne de chaque ressource de la réparation `r`, qui va à la vitesse `allure` : la barre remonte de
    /// ce qu'elles permettent. `true` : c'est fini.
    pub fn poser(&mut self, r: &Reparation, allure: f32, livre: impl Fn(IdRessource) -> f32) -> bool {
        let Some(pieces) = &mut self.travaux else { return false };
        pieces.recevoir(r, livre);
        let faite = pieces.monter(r, a_faire(r, PAS * allure, self.perte, self.fraction));
        self.perte -= points_rendus(faite, self.perte, &mut self.fraction);
        let fini = self.perte == 0;
        if fini {
            *self = BarreDeVie::default();
        }
        fini
    }
}

/// Une fois par seconde, pose les pièces livrées à ce qui est en réparation : son numéro, ce que coûte sa réparation, sa
/// vitesse, sa barre de vie, qui remonte de ce qu'elles permettent.
pub fn reparer<'a>(
    tick: &Tick,
    livraisons: &mut MessageReader<Livraison>,
    touches: impl Iterator<Item = (u32, &'a Reparation, f32, &'a mut BarreDeVie)>,
) {
    if !tick.0.is_multiple_of(secondes(1)) {
        return livraisons.clear();
    }
    let recues = livrees(livraisons.read());
    for (numero, r, allure, barre) in touches {
        if barre.poser(r, allure, |x| recues.get(&(numero, x)).copied().unwrap_or(0.0)) {
            info!(numero, "réparé");
        }
    }
}

crate::etat::format::sauver_newtype!(Allures, Pieces);
crate::etat::format::sauver_struct!(BarreDeVie { perte, fraction, travaux });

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

    #[test]
    fn une_barre_de_vie_remonte_point_par_point() {
        let r = Reparation { cout: Vec::new(), duree: 100.0 };
        let (mut perte, mut fraction, mut secondes) = (174, 0.0, 0);
        while perte > 0 && secondes < 1000 {
            perte -= points_rendus(a_faire(&r, 1.0, perte, fraction), perte, &mut fraction);
            secondes += 1;
        }
        // Les 174/255 des cent secondes du travail entier.
        assert_eq!(secondes, 69);
        assert!(fraction < 1e-3, "{fraction}");
        // Deux fois plus vite avec une équipe.
        let (mut barre, mut secondes) = (BarreDeVie { perte: 174, travaux: Some(Pieces::neuves(&r)), ..default() }, 0);
        while !barre.poser(&r, 2.0, |_| 0.0) && secondes < 1000 {
            secondes += 1;
        }
        assert_eq!((secondes + 1, barre), (35, BarreDeVie::default()));
    }
}
