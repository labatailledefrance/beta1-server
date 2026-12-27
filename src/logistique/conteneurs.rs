//! Conteneurs (D-05) : des palettes de plusieurs ressources, qui se chargent et se posent
//! ensemble.
//!
//! - Un dépôt ou une cargaison garde ses conteneurs pleins à part de ses stocks : rien ne s'y
//!   puise, il faut d'abord les ouvrir.
//! - `Emballer` y met des palettes du dépôt ([`remplir`]) : dans le premier qui a encore de la
//!   place, quoi qu'il contienne, sinon dans un conteneur vide, pris au dépôt.
//! - `Deballer` la ressource des conteneurs vides les ouvre un par un ([`ouvrir`]) : leurs
//!   palettes et le conteneur vide reviennent au dépôt.
//! - Seul un porteur qui les lève ([`Fret::levage`]) en prend et en pose, entiers, en un temps
//!   fixe ([`a_prendre`]).

use beta1_common::catalogue::{Catalogue, Contenance, Emballages, Fret, IdRessource, TypeConteneur, TypeRessource};
use beta1_common::protocol::MAX_LOTS_CONTENEUR;

use super::emballage::{ARRONDI, Parts};
use super::{Cargaison, Depot, VIDE};
use crate::app::DT;

/// Un conteneur plein.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Conteneur {
    /// Ce que portent ses palettes : (ressource, quantité), ressources strictement croissantes.
    pub contenu: Vec<(IdRessource, f32)>,
}

impl Conteneur {
    /// Quantité de `r`.
    pub fn quantite(&self, r: IdRessource) -> f32 {
        super::quantite(&self.contenu, r)
    }

    /// Masse et volume de ce qu'il contient.
    fn charge(&self, catalogue: &Catalogue) -> Contenance {
        let une = |&(r, q): &(IdRessource, f32)| {
            catalogue.ressource(r).map(|t| Contenance { masse: t.masse * q, volume: t.volume * q })
        };
        self.contenu.iter().filter_map(une).fold(Contenance::default(), Contenance::plus)
    }

    /// Ce qu'il pèse, tare comprise, et la place qu'il prend sur un porteur.
    pub fn porte(&self, catalogue: &Catalogue) -> Contenance {
        let vide = catalogue.emballages().and_then(|e| e.conteneur).and_then(|x| catalogue.ressource(x.vide));
        let (tare, volume) = vide.map_or((0.0, 0.0), |t| (t.masse, t.volume));
        Contenance { masse: tare + self.charge(catalogue).masse, volume }
    }

    /// Quantité de `r`, à `par` par palette, qui y tient encore en palettes entières.
    fn place(&self, catalogue: &Catalogue, x: &TypeConteneur, (r, t): (IdRessource, &TypeRessource), par: f32) -> f32 {
        let deja = self.quantite(r);
        if deja <= 0.0 && self.contenu.len() >= MAX_LOTS_CONTENEUR {
            return 0.0;
        }
        let c = self.charge(catalogue);
        let libre = |place: f32, unite: f32| if unite > 0.0 { place / unite } else { f32::INFINITY };
        let q = libre(x.masse - c.masse, t.masse).min(libre(x.volume - c.volume, t.volume));
        (((deja + q) / par + ARRONDI).floor() * par - deja).max(0.0)
    }
}

/// Un tick de mise en conteneur des palettes de `r` du dépôt `d`, `voulu` au plus ; rend la
/// quantité traitée : 0, il n'y a plus de palette, ou plus de conteneur où la mettre.
pub(super) fn remplir(d: &mut Depot, catalogue: &Catalogue, e: &Emballages, r: IdRessource, voulu: f32) -> f32 {
    let (Some(x), Some(t)) = (e.conteneur, catalogue.ressource(r)) else { return 0.0 };
    let (palettes, par) = (d.parts(r).palettes, e.palette.par_colis(t));
    if par <= 0.0 || palettes <= VIDE {
        return 0.0;
    }
    let place = |k: &Conteneur| k.place(catalogue, &x, (r, t), par);
    let k = match d.stock.conteneurs.iter().position(|k| place(k) > VIDE) {
        Some(k) => k,
        None if place(&Conteneur::default()) > VIDE && d.disponible(x.vide) + ARRONDI >= 1.0 => {
            d.puiser(x.vide, 1.0);
            d.stock.conteneurs.push(Conteneur::default());
            d.stock.conteneurs.len() - 1
        }
        None => return 0.0,
    };
    let debit = if t.masse > 0.0 { x.debit * DT / t.masse } else { f32::INFINITY };
    let q = palettes.min(debit).min(voulu).min(place(&d.stock.conteneurs[k]));
    d.retirer_parts(r, Parts { palettes: q, ..Parts::default() });
    super::ajouter(&mut d.stock.conteneurs[k].contenu, r, q);
    q
}

/// Temps qu'il faut pour ouvrir le premier conteneur du dépôt `d` (s) ; `None` : il n'en a pas.
pub fn duree_ouverture(d: &Depot, catalogue: &Catalogue) -> Option<f32> {
    let x = catalogue.emballages()?.conteneur?;
    Some(d.stock.conteneurs.first()?.charge(catalogue).masse / x.debit)
}

/// Un tick d'ouverture des conteneurs du dépôt `d`, l'un après l'autre, `voulu` au plus (0 :
/// tous), par le véhicule de cargaison `c`, qui les compte ; rend si c'est fini.
pub(super) fn ouvrir(d: &mut Depot, c: &mut Cargaison, catalogue: &Catalogue, vide: IdRessource, voulu: f32) -> bool {
    let Some(duree) = duree_ouverture(d, catalogue) else { return true };
    if c.avancer_geste(duree) {
        d.stock.ouvrir_le_premier(vide);
        c.transfert.1 += 1.0;
    }
    d.stock.conteneurs.is_empty() || (voulu > 0.0 && c.transfert.1 >= voulu)
}

/// Rang du conteneur que prend au dépôt `d`, pour charger `voulu` de `r` au plus, un porteur de
/// fret `f` et de cargaison `c` : le premier qui en contient, sans dépasser ce qui est voulu, et
/// qui tient encore sur lui.
pub(super) fn a_prendre(
    d: &Depot,
    c: &Cargaison,
    catalogue: &Catalogue,
    f: &Fret,
    r: IdRessource,
    voulu: f32,
) -> Option<usize> {
    if f.levage <= 0.0 {
        return None;
    }
    let a_bord = Contenance { masse: c.masse(catalogue), volume: c.volume(catalogue) };
    let place = Contenance { masse: f.masse, volume: f.volume };
    d.stock.conteneurs.iter().position(|k| {
        let q = k.quantite(r);
        q > VIDE && q <= voulu && a_bord.plus(k.porte(catalogue)).tient_dans(place)
    })
}

/// Rang du conteneur à bord de `c` qui contient `r`.
pub(super) fn a_poser(c: &Cargaison, r: IdRessource) -> Option<usize> {
    c.stock.conteneurs.iter().position(|k| k.quantite(r) > 0.0)
}

impl Cargaison {
    /// Avance d'un tick le geste en cours (prendre, poser ou ouvrir un conteneur), long de
    /// `duree` secondes ; rend s'il est fini.
    pub(super) fn avancer_geste(&mut self, duree: f32) -> bool {
        self.geste += DT;
        let fini = self.geste >= duree;
        if fini {
            self.geste = 0.0;
        }
        fini
    }
}

crate::etat::format::sauver_struct!(Conteneur { contenu });

#[cfg(test)]
mod tests {
    use super::super::Stock;
    use super::*;
    use beta1_common::catalogue::{Contenu, TypeEmballage, UniteCompte};
    use beta1_common::geo::{Pos, TileId};

    const CONTENEURS: IdRessource = IdRessource(0);
    const EAU: IdRessource = IdRessource(1);
    const PALETTES: IdRessource = IdRessource(2);
    const RATIONS: IdRessource = IdRessource(3);

    /// Dix palettes d'une tonne au plus par conteneur, ou huit de 1 500 L.
    fn catalogue() -> Catalogue {
        let r = |id: &str, masse, volume| TypeRessource {
            id: id.into(),
            unite: UniteCompte::Piece,
            masse,
            volume,
            feu: 0.0,
        };
        let caisse = TypeEmballage { masse: 40.0, volume: 60.0, contenant: None, rapidite: 2.0, debit: 1000.0 };
        let palette = TypeEmballage { masse: 1000.0, volume: 1500.0, contenant: Some(PALETTES), ..caisse };
        let conteneur = TypeConteneur { masse: 10_000.0, volume: 12_000.0, vide: CONTENEURS, debit: 2000.0 };
        Catalogue::new(Contenu {
            ressources: vec![
                r("conteneurs", 2300.0, 38_500.0),
                r("eau", 10.0, 1.0),
                r("palettes", 25.0, 140.0),
                r("rations", 1.0, 3.0),
            ],
            emballages: Some(Emballages { caisse, palette, conteneur: Some(conteneur) }),
            ..Default::default()
        })
        .unwrap()
    }

    /// Dépôt de `vides` conteneurs, d'eau et de rations sur palettes.
    fn depot(vides: f32, eau: f32, rations: f32) -> Depot {
        let pos = Pos { tile: TileId { ix: 0, iy: 0 }, local: [0.0; 2] };
        let mut d = Depot::fixe(0, pos, 50.0, vec![(CONTENEURS, vides)]);
        d.ajouter_parts(EAU, Parts { palettes: eau, ..Parts::default() });
        d.ajouter_parts(RATIONS, Parts { palettes: rations, ..Parts::default() });
        d
    }

    /// Répète la mise en conteneur jusqu'au bout ; rend la quantité traitée.
    fn finir(d: &mut Depot, c: &Catalogue, r: IdRessource) -> f32 {
        let mut total = 0.0;
        for _ in 0..10_000 {
            let q = remplir(d, c, c.emballages().unwrap(), r, f32::INFINITY);
            if q <= VIDE {
                return total;
            }
            total += q;
        }
        panic!("sans fin");
    }

    #[test]
    fn un_conteneur_melange_des_palettes_entieres() {
        let c = catalogue();
        // Six palettes d'eau (100 par palette) : 6 t, 600 L.
        let mut d = depot(1.0, 600.0, 10_000.0);
        assert_eq!(finir(&mut d, &c, EAU), 600.0);
        assert_eq!((d.stock.conteneurs.len(), d.quantite(CONTENEURS)), (1, 0.0));
        // Des rations, 500 par palette : 4 t y tiennent encore, sept palettes par le volume,
        // huit par la masse. Pas d'autre conteneur vide : le reste attend.
        assert!((finir(&mut d, &c, RATIONS) - 3500.0).abs() < 0.5);
        assert_eq!(d.stock.conteneurs.len(), 1);
        assert!((d.parts(RATIONS).palettes - 6500.0).abs() < 0.5, "{d:?}");
        assert_eq!(d.disponible(RATIONS), 0.0);
        let k = &d.stock.conteneurs[0];
        assert!((k.porte(&c).masse - 11_800.0).abs() < 1.0 && k.porte(&c).volume == 38_500.0, "{k:?}");
    }

    #[test]
    fn ouvert_il_rend_ses_palettes_et_le_conteneur_vide() {
        let c = catalogue();
        let mut d = depot(2.0, 1500.0, 0.0);
        // Dix palettes par conteneur : le second n'en a que cinq.
        assert!((finir(&mut d, &c, EAU) - 1500.0).abs() < 0.5);
        assert_eq!((d.stock.conteneurs.len(), d.quantite(CONTENEURS)), (2, 0.0));
        let mut x = Cargaison::default();
        let duree = duree_ouverture(&d, &c).unwrap();
        assert!((duree - 5.0).abs() < 0.01, "10 t à 2 t/s : {duree}");
        let ticks = (1..10_000).find(|_| ouvrir(&mut d, &mut x, &c, CONTENEURS, 1.0)).unwrap();
        assert!((99..=102).contains(&ticks), "{ticks}");
        assert_eq!((d.stock.conteneurs.len(), d.quantite(CONTENEURS), x.geste), (1, 1.0, 0.0));
        assert!((d.parts(EAU).palettes - 1000.0).abs() < 0.5, "{d:?}");
        assert!((1..10_000).any(|_| ouvrir(&mut d, &mut x, &c, CONTENEURS, 0.0)));
        assert_eq!((d.stock.conteneurs.len(), d.quantite(CONTENEURS)), (0, 2.0));
        assert!(ouvrir(&mut d, &mut x, &c, CONTENEURS, 0.0), "plus rien à ouvrir");
    }

    #[test]
    fn seul_un_porteur_qui_leve_prend_un_conteneur() {
        let c = catalogue();
        let mut d = depot(1.0, 600.0, 0.0);
        finir(&mut d, &c, EAU);
        let f = Fret { masse: 16_000.0, volume: 38_500.0, citerne: 0.0, debit: 10.0, levage: 120.0 };
        let (vide, plein) = (Cargaison::default(), f32::INFINITY);
        assert_eq!(a_prendre(&d, &vide, &c, &f, EAU, plein), Some(0));
        assert_eq!(a_prendre(&d, &vide, &c, &f, RATIONS, plein), None, "il n'en contient pas");
        assert_eq!(a_prendre(&d, &vide, &c, &f, EAU, 100.0), None, "plus que voulu");
        assert_eq!(a_prendre(&d, &vide, &c, &Fret { levage: 0.0, ..f }, EAU, plein), None);
        assert_eq!(a_prendre(&d, &vide, &c, &Fret { masse: 8000.0, ..f }, EAU, plein), None, "8,3 t");
        // Un seul conteneur par porteur : il prend tout le plateau.
        let charge = Cargaison {
            stock: Stock { conteneurs: d.stock.conteneurs.clone(), ..Stock::default() },
            ..Cargaison::default()
        };
        assert_eq!(a_prendre(&d, &charge, &c, &f, EAU, plein), None);
        assert_eq!((a_poser(&charge, EAU), a_poser(&charge, RATIONS)), (Some(0), None));
        assert_eq!((charge.masse(&c), charge.volume(&c)), (8300.0, 38_500.0));
    }
}
