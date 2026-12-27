//! Dépôts envoyés aux clients : les ouverts, relevés une fois par seconde, et les fermés, des dizaines de milliers qui ne
//! changent presque jamais, relevés seulement quand l'un d'eux a changé. Rangés par tile : la vue d'un client ne regarde
//! que ceux de sa portée.

use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::{DepotVue, FosseVue, MAX_DEPOTS_VUS, MAX_STOCKS_DEPOT, RAYON_UNITES, ServerMessage};

use super::{Instantane, PERIODE_DEPOTS};
use crate::app::Tick;
use crate::logistique::{Depot, Ferme, ParTile, conteneurs_vus, emballes_vus, lots_vus};
use crate::mairies::Ruines;

/// Des dépôts, rangés par tile.
#[derive(Debug, Default)]
struct Ranges {
    /// Numéros croissants.
    liste: Vec<DepotVue>,
    /// Leurs rangs dans la liste.
    par_tile: ParTile,
    /// Le plus grand de leurs rayons (m).
    rayon: f32,
}

impl Ranges {
    fn new(mut liste: Vec<DepotVue>) -> Ranges {
        liste.sort_unstable_by_key(|d| d.numero);
        Ranges {
            par_tile: ParTile::new(liste.iter().map(|d| d.pos)),
            rayon: liste.iter().map(|d| d.rayon).fold(0.0, f32::max),
            liste,
        }
    }

    /// Ceux dont l'emprise est à moins de `portee` de `centre`, par numéro.
    fn autour(&self, centre: Pos, portee: f32) -> impl Iterator<Item = &DepotVue> {
        let rangs = self.par_tile.autour(centre, portee + self.rayon).into_iter();
        rangs.map(|k| &self.liste[k]).filter(move |d| centre.distance(d.pos) <= portee + d.rayon)
    }
}

/// Tous les dépôts d'un instantané.
#[derive(Debug, Clone, Default)]
pub struct DepotsVus {
    ouverts: Arc<Ranges>,
    fermes: Arc<Ranges>,
}

impl DepotsVus {
    /// Ceux d'une liste.
    pub fn new(liste: Vec<DepotVue>) -> DepotsVus {
        let (fermes, ouverts) = liste.into_iter().partition(|d: &DepotVue| d.ferme);
        DepotsVus { ouverts: Arc::new(Ranges::new(ouverts)), fermes: Arc::new(Ranges::new(fermes)) }
    }

    /// Chacun d'eux.
    pub fn iter(&self) -> impl Iterator<Item = &DepotVue> {
        self.ouverts.liste.iter().chain(&self.fermes.liste)
    }
}

/// Dépôts de l'instantané à portée de la vue (`centre`), s'ils diffèrent de ceux déjà envoyés.
pub fn depots_vus(inst: &Instantane, centre: Pos, envoyes: &mut Option<Vec<DepotVue>>) -> Option<ServerMessage> {
    let depots = inst.depots.as_ref()?;
    let mut proches: Vec<&DepotVue> =
        depots.ouverts.autour(centre, RAYON_UNITES).chain(depots.fermes.autour(centre, RAYON_UNITES)).collect();
    proches.sort_unstable_by_key(|d| d.numero);
    proches.truncate(MAX_DEPOTS_VUS);
    if envoyes.as_ref().is_some_and(|x| x.iter().eq(proches.iter().copied())) {
        return None;
    }
    let depots: Vec<DepotVue> = proches.into_iter().cloned().collect();
    *envoyes = Some(depots.clone());
    Some(ServerMessage::Depots { tick: inst.tick, depots })
}

/// Les dépôts, aux ticks où ils sont envoyés.
#[derive(Resource, Debug, Default)]
pub struct VueDepots {
    /// Ceux de ce tick.
    pub(super) depots: Option<DepotsVus>,
    /// Les fermés, tels qu'au dernier relevé.
    fermes: Option<Arc<Ranges>>,
}

/// Les fermés qui viennent de fermer, ou dont les stocks ont changé.
type FermesChanges<'w, 's> = Query<'w, 's, (), (With<Ferme>, Or<(Added<Ferme>, Changed<Depot>)>)>;

/// Relève les dépôts ([`VueDepots`]).
pub(super) fn voir_depots(
    (tick, ruines): (Res<Tick>, Res<Ruines>),
    ouverts: Query<&Depot, Without<Ferme>>,
    fermes: Query<&Depot, With<Ferme>>,
    changes: FermesChanges,
    mut vue: ResMut<VueDepots>,
) {
    let vue = &mut *vue;
    vue.depots = None;
    let voir = |d: &Depot, ferme: bool| DepotVue {
        numero: d.numero,
        // Une soute d'aviation bouge avec son navire : le client la trouve par celui-ci,
        // et sa tile suffit (la liste ne change pas à chaque seconde de route).
        pos: if d.navire.is_some() { Pos { tile: d.pos.tile, local: [0.0; 2] } } else { d.pos },
        rayon: d.rayon,
        mairie: d.mairie,
        ferme,
        ruine: ruines.mairies.get(&d.numero).map(|r| r.porte),
        navire: d.navire,
        fosse: d.traites.and_then(|x| Some(FosseVue { corps: x.corps, capacite: x.capacite? })),
        stocks: lots_vus(&d.stock.lots, MAX_STOCKS_DEPOT),
        emballes: emballes_vus(&d.stock.emballes, MAX_STOCKS_DEPOT),
        conteneurs: conteneurs_vus(&d.stock.conteneurs),
    };
    if ruines.is_changed() || !changes.is_empty() {
        vue.fermes = None;
    }
    if !tick.0.is_multiple_of(PERIODE_DEPOTS) {
        return;
    }
    // Une soute en haute mer avec son navire n'est nulle part.
    let a_voir = || fermes.iter().filter(|d| d.navire.is_none());
    // L'un d'eux a rouvert ?
    let combien = a_voir().count();
    let fermes = match vue.fermes.take().filter(|x| x.liste.len() == combien) {
        Some(x) => x,
        None => Arc::new(Ranges::new(a_voir().map(|d| voir(d, true)).collect())),
    };
    vue.fermes = Some(fermes.clone());
    let ouverts = Arc::new(Ranges::new(ouverts.iter().map(|d| voir(d, false)).collect()));
    vue.depots = Some(DepotsVus { ouverts, fermes });
}

#[cfg(test)]
mod tests {
    use super::*;

    use beta1_common::geo::TileId;

    /// À `km` tiles à l'est.
    fn a(km: i32) -> Pos {
        Pos { tile: TileId { ix: 146 + km, iy: 6837 }, local: [0.0; 2] }
    }

    /// Les mêmes qu'en les regardant tous, par numéro, ouverts et fermés mêlés.
    #[test]
    fn la_vue_ne_prend_que_les_depots_a_portee() {
        let vue = |numero: u32, ferme| {
            let d = Depot::fixe(numero, a(numero as i32 * 2 - 20), if numero == 18 { 9_000.0 } else { 50.0 }, vec![]);
            DepotVue {
                numero,
                pos: d.pos,
                rayon: d.rayon,
                stocks: vec![],
                emballes: vec![],
                conteneurs: vec![],
                mairie: ferme,
                ferme,
                navire: None,
                fosse: None,
                ruine: None,
            }
        };
        let tous: Vec<DepotVue> = (0..20).map(|n| vue(n, n % 3 == 0)).collect();
        let inst = Instantane { depots: Some(DepotsVus::new(tous.clone())), ..Default::default() };
        let mut envoyes = None;
        let Some(ServerMessage::Depots { depots, .. }) = depots_vus(&inst, a(0), &mut envoyes) else {
            panic!("des dépôts attendus")
        };
        let attendus: Vec<DepotVue> =
            tous.into_iter().filter(|d| a(0).distance(d.pos) <= RAYON_UNITES + d.rayon).collect();
        assert!(attendus.len() > 2 && attendus.len() < 20 && attendus.iter().any(|d| d.ferme), "{attendus:?}");
        assert_eq!(depots, attendus);
        assert!(depots_vus(&inst, a(0), &mut envoyes).is_none(), "inchangés");
    }

    /// Les fermés ne sont relevés de nouveau que si l'un d'eux change, ferme ou rouvre.
    #[test]
    fn les_fermes_ne_sont_relus_que_s_ils_changent() {
        let mut app = App::new();
        app.insert_resource(Tick(0)).init_resource::<Ruines>().init_resource::<VueDepots>();
        app.add_systems(Update, voir_depots);
        let depot = |n, q| Depot::fixe(n, a(0), 50.0, vec![(beta1_common::catalogue::IdRessource(0), q)]);
        let ouvert = app.world_mut().spawn(depot(0, 1.0)).id();
        let ferme = app.world_mut().spawn((depot(1, 2.0), Ferme)).id();
        let voir = |app: &mut App| {
            app.update();
            app.world().resource::<VueDepots>().depots.clone().unwrap()
        };
        let stocks = |v: &DepotsVus| v.iter().map(|d| (d.numero, d.ferme, d.stocks[0].1)).collect::<Vec<_>>();
        let premier = voir(&mut app);
        assert_eq!(stocks(&premier), [(0, false, 1.0), (1, true, 2.0)]);
        app.world_mut().get_mut::<Depot>(ouvert).unwrap().stock.lots[0].1 = 3.0;
        let v = voir(&mut app);
        assert!(Arc::ptr_eq(&v.fermes, &premier.fermes), "aucun fermé n'a changé");
        assert_eq!(stocks(&v), [(0, false, 3.0), (1, true, 2.0)]);
        app.world_mut().get_mut::<Depot>(ferme).unwrap().stock.lots[0].1 = 4.0;
        assert_eq!(stocks(&voir(&mut app)), [(0, false, 3.0), (1, true, 4.0)]);
        app.world_mut().entity_mut(ouvert).insert(Ferme);
        assert_eq!(stocks(&voir(&mut app)), [(0, true, 3.0), (1, true, 4.0)]);
        app.world_mut().entity_mut(ferme).remove::<Ferme>();
        assert_eq!(stocks(&voir(&mut app)), [(1, false, 4.0), (0, true, 3.0)]);
    }
}
