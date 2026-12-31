//! Dépôts envoyés aux clients : les ouverts, relevés une fois par seconde, et les fermés, des dizaines de milliers qui ne
//! changent presque jamais : un bloc de tiles n'est relevé de nouveau que si l'un des siens a changé. La vue d'un client ne
//! regarde que les blocs de sa portée.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::protocol::{DepotVue, FosseVue, MAX_DEPOTS_VUS, MAX_STOCKS_DEPOT, RAYON_UNITES, ServerMessage};

use super::{Instantane, PERIODE_DEPOTS};
use crate::app::{Tick, a_son_tour};
use crate::horaire;
use crate::logistique::{Depot, Ferme, conteneurs_vus, emballes_vus, lots_vus};
use crate::mairies::Ruines;

/// Côté d'un bloc (tiles) : quelques dizaines de dépôts fermés dans chacun, sur la métropole entière.
const BLOC: i32 = 32;

/// Un bloc de tiles.
type Bloc = (i32, i32);

/// Le bloc d'une tile.
fn bloc(t: TileId) -> Bloc {
    (t.ix.div_euclid(BLOC), t.iy.div_euclid(BLOC))
}

/// Des dépôts, rangés par bloc : quand l'un d'eux change, seul le sien est refait.
#[derive(Debug, Default, Clone)]
struct Ranges {
    /// Dans chacun, numéros croissants.
    blocs: BTreeMap<Bloc, Arc<Vec<DepotVue>>>,
    /// Combien ils sont en tout.
    total: usize,
    /// Un rayon qu'aucun ne dépasse (m).
    rayon: f32,
}

impl Ranges {
    fn new(liste: impl IntoIterator<Item = DepotVue>) -> Ranges {
        let mut rangs = Ranges::default();
        rangs.refaire(liste);
        rangs
    }

    /// Ajoute la `liste` ; aucun de ses blocs n'est déjà là.
    fn refaire(&mut self, liste: impl IntoIterator<Item = DepotVue>) {
        let mut blocs: BTreeMap<Bloc, Vec<DepotVue>> = BTreeMap::new();
        for d in liste {
            self.rayon = self.rayon.max(d.rayon);
            self.total += 1;
            blocs.entry(bloc(d.pos.tile)).or_default().push(d);
        }
        self.blocs.extend(blocs.into_iter().map(|(b, mut v)| {
            v.sort_unstable_by_key(|d| d.numero);
            (b, Arc::new(v))
        }));
    }

    /// Oublie un bloc.
    fn retirer(&mut self, b: Bloc) {
        self.total -= self.blocs.remove(&b).map_or(0, |v| v.len());
    }

    fn iter(&self) -> impl Iterator<Item = &DepotVue> {
        self.blocs.values().flat_map(|v| v.iter())
    }

    /// Ceux dont l'emprise est à moins de `portee` de `centre`.
    fn autour(&self, centre: Pos, portee: f32) -> impl Iterator<Item = &DepotVue> {
        let n = ((portee + self.rayon) / TILE_SIZE).ceil() as i32 + 1;
        let coin = |n: i32| bloc(TileId { ix: centre.tile.ix + n, iy: centre.tile.iy + n });
        let ((x0, y0), (x1, y1)) = (coin(-n), coin(n));
        (x0..=x1)
            .flat_map(move |x| self.blocs.range((x, y0)..=(x, y1)))
            .flat_map(|(_, v)| v.iter())
            .filter(move |d| centre.distance(d.pos) <= portee + d.rayon)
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
        let (fermes, ouverts): (Vec<_>, Vec<_>) = liste.into_iter().partition(|d: &DepotVue| d.ferme);
        DepotsVus { ouverts: Arc::new(Ranges::new(ouverts)), fermes: Arc::new(Ranges::new(fermes)) }
    }

    /// Chacun d'eux.
    pub fn iter(&self) -> impl Iterator<Item = &DepotVue> {
        self.ouverts.iter().chain(self.fermes.iter())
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
    /// Les blocs où l'un d'eux a changé depuis.
    changes: BTreeSet<Bloc>,
}

/// Les fermés qui viennent de fermer, ou dont les stocks ont changé.
type FermesChanges<'w, 's> = Query<'w, 's, &'static Depot, (With<Ferme>, Or<(Added<Ferme>, Changed<Depot>)>)>;

/// Refait les blocs de `fermes` où un dépôt a changé (`changes`), a fermé ou a rouvert. `tous` : les fermés d'aujourd'hui.
fn rafraichir<'a, I: Iterator<Item = &'a Depot>>(
    fermes: &Ranges,
    mut changes: BTreeSet<Bloc>,
    tous: impl Fn() -> I,
    voir: impl Fn(&Depot) -> DepotVue,
) -> Ranges {
    // Un dépôt rouvert n'est plus parmi eux : son bloc en compte un de moins.
    let mut comptes: BTreeMap<Bloc, usize> = BTreeMap::new();
    for d in tous() {
        *comptes.entry(bloc(d.pos.tile)).or_default() += 1;
    }
    changes.extend(comptes.iter().filter(|(b, n)| fermes.blocs.get(*b).map_or(0, |v| v.len()) != **n).map(|(b, _)| *b));
    changes.extend(fermes.blocs.keys().filter(|b| !comptes.contains_key(*b)));
    let mut suite = fermes.clone();
    changes.iter().for_each(|&b| suite.retirer(b));
    suite.refaire(tous().filter(|d| changes.contains(&bloc(d.pos.tile))).map(voir));
    suite
}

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
    if ruines.is_changed() {
        vue.fermes = None;
    }
    vue.changes.extend(changes.iter().map(|d| bloc(d.pos.tile)));
    if !a_son_tour(tick.0, PERIODE_DEPOTS, horaire::DEPOTS) {
        return;
    }
    // Une soute en haute mer avec son navire n'est nulle part.
    let a_voir = || fermes.iter().filter(|d| d.navire.is_none());
    let changes = std::mem::take(&mut vue.changes);
    let fermes = match vue.fermes.take() {
        None => Arc::new(Ranges::new(a_voir().map(|d| voir(d, true)))),
        // Le même nombre et aucun changement : personne n'a fermé ni rouvert.
        Some(x) if changes.is_empty() && x.total == a_voir().count() => x,
        Some(x) => Arc::new(rafraichir(&x, changes, a_voir, |d| voir(d, true))),
    };
    vue.fermes = Some(fermes.clone());
    let ouverts = Arc::new(Ranges::new(ouverts.iter().map(|d| voir(d, false))));
    vue.depots = Some(DepotsVus { ouverts, fermes });
}

#[cfg(test)]
mod tests {
    use super::*;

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
        app.insert_resource(Tick(horaire::DEPOTS)).init_resource::<Ruines>().init_resource::<VueDepots>();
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

    /// Un dépôt qui rouvre ne fait refaire que son bloc.
    #[test]
    fn seul_le_bloc_d_un_depot_qui_change_est_refait() {
        let mut app = App::new();
        app.insert_resource(Tick(horaire::DEPOTS)).init_resource::<Ruines>().init_resource::<VueDepots>();
        app.add_systems(Update, voir_depots);
        let mut poser = |n: u32| {
            let d = Depot::fixe(n, a(n as i32 * 2 * BLOC), 50.0, vec![]);
            app.world_mut().spawn((d, Ferme)).id()
        };
        let ids = [0, 1, 2].map(&mut poser);
        let voir = |app: &mut App| {
            app.update();
            app.world().resource::<VueDepots>().depots.clone().unwrap()
        };
        let avant = voir(&mut app);
        // L'un ferme pendant qu'un autre rouvre : leur nombre ne change pas.
        app.world_mut().entity_mut(ids[1]).remove::<Ferme>();
        app.world_mut().spawn((Depot::fixe(3, a(6 * BLOC), 50.0, vec![]), Ferme));
        let apres = voir(&mut app);
        assert_eq!(apres.fermes.iter().map(|d| d.numero).collect::<Vec<_>>(), [0, 2, 3]);
        assert_eq!((apres.fermes.total, apres.ouverts.total), (3, 1));
        for n in [0, 2] {
            let b = bloc(a(n * 2 * BLOC).tile);
            assert!(Arc::ptr_eq(&avant.fermes.blocs[&b], &apres.fermes.blocs[&b]), "bloc {b:?} refait");
        }
    }
}
