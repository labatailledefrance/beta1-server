//! Ajustements des stocks par l'administrateur ([`crate::admin`]) : ajouter, retirer ou fixer ce qu'un dépôt a d'une
//! ressource.
//!
//! Un stock changé change la partie : un ajustement y entre donc comme l'ordre d'un joueur, à un tick, et s'enregistre et
//! se rejoue avec elle ([`crate::enregistrement`]).

use bevy::prelude::*;

use beta1_common::catalogue::IdRessource;

use super::Depot;
use crate::catalogue::Catalogue;

/// Ce qu'un ajustement peut laisser au plus d'une ressource dans un dépôt : au-delà, un flottant ne compte plus les petites
/// quantités. Un dépôt qui en a déjà davantage le garde.
pub const QUANTITE_MAX: f32 = 100_000_000.0;

/// L'administrateur change ce qu'un dépôt a d'une ressource (phase Entrees) ; fait au même tick, avant le
/// [`Service`](super::Service).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct AjustementStock {
    /// Numéro du dépôt, ouvert ou fermé.
    pub depot: u32,
    /// Ressource.
    pub ressource: IdRessource,
    /// Ce qu'il en change.
    pub geste: Geste,
}

/// Ce qu'on change d'une quantité, conteneurs pleins à part.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Geste {
    /// En ajouter autant, en vrac.
    Ajouter(f32),
    /// En retirer autant, ou tout ce qu'il y a ; les palettes en dernier.
    Retirer(f32),
    /// N'en laisser que cela, ni plus ni moins.
    Fixer(f32),
}

impl Geste {
    /// Quantité donnée.
    pub fn quantite(self) -> f32 {
        let (Geste::Ajouter(q) | Geste::Retirer(q) | Geste::Fixer(q)) = self;
        q
    }

    /// Une quantité finie, jamais négative.
    pub fn valide(self) -> bool {
        self.quantite().is_finite() && self.quantite() >= 0.0
    }

    /// Ce qu'il reste après ce geste là où il y a `avant` et où tient `place` : ni moins que rien, ni plus que la place.
    fn applique(self, avant: f32, place: f32) -> f32 {
        let voulu = match self {
            Geste::Ajouter(q) => avant + q,
            Geste::Retirer(q) => avant - q,
            Geste::Fixer(q) => q,
        };
        voulu.min(place.max(avant)).max(0.0)
    }
}

/// Fait les ajustements de ce tick, dans leur ordre. Un dépôt n'a pas de limite, sauf une fosse commune : elle ne reçoit
/// que les corps qu'elle peut encore mettre en terre.
pub(super) fn ajuster(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<AjustementStock>,
    mut depots: Query<&mut Depot>,
) {
    for &AjustementStock { depot, ressource, geste } in lus.read() {
        let Some(t) = catalogue.ressource(ressource).filter(|_| geste.valide()) else { continue };
        let Some(mut d) = depots.iter_mut().find(|d| d.numero == depot) else {
            warn!(depot, "stock non ajusté : ce dépôt n'existe plus");
            continue;
        };
        let corps = catalogue.sante().is_some_and(|s| s.corps == ressource);
        let fosse = d.traites.filter(|_| corps).and_then(|x| x.reste());
        let avant = d.quantite(ressource);
        let apres = geste.applique(avant, fosse.map_or(QUANTITE_MAX, |n| n as f32));
        if apres > avant {
            d.ajouter(ressource, apres - avant);
        } else if apres < avant {
            d.stock.retirer(ressource, avant - apres);
        }
        info!(depot, "stock ajusté par l'administrateur : {} de {avant} à {apres}", t.id);
    }
}

#[cfg(test)]
mod tests {
    use super::super::stock::tests::base;
    use super::super::{Parts, Traites};
    use super::*;
    use beta1_common::geo::{Pos, TileId};

    const ICI: Pos = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [0.0; 2] };

    #[test]
    fn un_geste_reste_dans_ses_bornes() {
        for (geste, apres) in [
            (Geste::Ajouter(5.0), 15.0),
            (Geste::Ajouter(500.0), 100.0),
            (Geste::Retirer(4.0), 6.0),
            (Geste::Retirer(400.0), 0.0),
            (Geste::Fixer(0.0), 0.0),
            (Geste::Fixer(42.0), 42.0),
            (Geste::Fixer(420.0), 100.0),
        ] {
            assert_eq!(geste.applique(10.0, 100.0), apres, "{geste:?}");
        }
        // Déjà au-delà : rien ne s'ajoute, rien ne se perd.
        assert_eq!(Geste::Ajouter(1.0).applique(150.0, 100.0), 150.0);
        for q in [f32::NAN, f32::INFINITY, -1.0] {
            assert!(!Geste::Ajouter(q).valide() && !Geste::Fixer(q).valide());
        }
    }

    /// Les gestes d'un tick, dans leur ordre, sur ces dépôts ; ce qu'il y reste.
    fn apres(depots: Vec<Depot>, gestes: &[(u32, &str, Geste)]) -> Vec<Depot> {
        let catalogue = base();
        let ajustements: Vec<_> = gestes
            .iter()
            .map(|&(depot, r, geste)| AjustementStock { depot, ressource: catalogue.id_ressource(r).unwrap(), geste })
            .collect();
        let mut app = App::new();
        app.insert_resource(catalogue).add_message::<AjustementStock>().add_systems(Update, ajuster);
        app.world_mut().spawn_batch(depots);
        app.world_mut().write_message_batch(ajustements);
        app.update();
        let mut d: Vec<Depot> = app.world_mut().query::<&Depot>().iter(app.world()).cloned().collect();
        d.sort_unstable_by_key(|d| d.numero);
        d
    }

    #[test]
    fn seul_le_depot_vise_change() {
        let c = base();
        let r = |nom| c.id_ressource(nom).unwrap();
        let (gazole, bois) = (r("gazole-routier"), r("bois"));
        let depot = |n| Depot::fixe(n, ICI, 50.0, vec![(gazole, 100.0)]);
        let mut palettes = depot(1);
        palettes.stock.ajouter_parts(bois, Parts { vrac: 10.0, caisses: 0.0, palettes: 90.0 });
        let gestes = [
            (1, "gazole-routier", Geste::Ajouter(50.0)),
            (1, "gazole-routier", Geste::Retirer(20.0)),
            (1, "bois", Geste::Retirer(40.0)),
            (1, "acier", Geste::Fixer(7.0)),
            (9, "bois", Geste::Fixer(7.0)),
            (2, "gazole-routier", Geste::Fixer(0.0)),
        ];
        let d = apres(vec![depot(0), palettes, depot(2)], &gestes);
        assert_eq!(d[0], depot(0));
        assert_eq!((d[1].quantite(gazole), d[1].quantite(r("acier"))), (130.0, 7.0));
        // Les palettes en dernier.
        assert_eq!(d[1].parts(bois), Parts { vrac: 0.0, caisses: 0.0, palettes: 60.0 });
        assert!(d[2].stock.lots.is_empty(), "une ressource vidée n'a plus de ligne : {:?}", d[2]);
    }

    #[test]
    fn une_fosse_ne_recoit_que_ce_qu_elle_peut_enterrer() {
        let c = base();
        let corps = c.sante().unwrap().corps;
        let nom = &c.ressource(corps).unwrap().id;
        let traites = Some(Traites { corps: 480, ..Traites::neuf(Some(500)) });
        let fosse = Depot { traites, ..Depot::fixe(0, ICI, 15.0, vec![]) };
        let d = apres(vec![fosse], &[(0, nom, Geste::Ajouter(300.0)), (0, "bois", Geste::Ajouter(300.0))]);
        assert_eq!((d[0].quantite(corps), d[0].quantite(c.id_ressource("bois").unwrap())), (20.0, 300.0));
    }
}
