//! État publié aux clients à 10 Hz ([`Instantane`]), un système par vue.
//!
//! Chaque vue (unités et itinéraires, aéronefs et navires, ce qui est à bord, logistique,
//! munitions et bâtiments) a son système, qui tourne aux ticks de l'état ([`PERIODE_ETAT`]) et
//! range ce qu'il voit dans sa ressource. L'assemblage ([`broadcast_state`]) les réunit dans
//! l'instantané, que les threads des clients filtrent. Ce qui change rarement (ce qui est à bord, les cargaisons)
//! n'est recalculé que s'il a changé, d'après la détection de changement de Bevy : comme un
//! cache invalidé par événement plutôt que reconstruit à chaque requête. Chaque système ne
//! tournant qu'aux ticks de l'état, ses `Changed` voient tout ce qui a changé depuis le
//! précédent ; un retrait, qui ne laisse pas de trace, se voit à la baisse d'un effectif.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use bevy::prelude::*;

use beta1_common::catalogue::Charge;
use beta1_common::geo::{Pos, TILE_SIZE, TileId};
use beta1_common::protocol::{
    AeronefVue, AlerteVue, BatimentVue, CaleVue, CargaisonVue, CorpsTile, DegatsTile, EtapeFret, ExplosionVue, FeuTile,
    FretVue, GroupementVue, HabitantsTile, MAX_CALES, MAX_LOGEMENTS_TILE, MAX_LOTS, MAX_PASSAGERS_VUS, MAX_TRAVERSEES,
    MunitionVue, NavireVue, ObjetEnFeu, PassagerVue, PhaseVol, PlateformeVue, RAYON_FEUX, ServerMessage, TirVue,
    Tournee, TrainVue, TraverseeVue, cap_octet,
};

use super::depots::{VueDepots, voir_depots};
use super::{
    CorpsVus, Feux, HabitantsVus, Instantane, PERIODE_DEPOTS, ParTile, Regards, SharedRes, ZombieInst, au_lointain,
    ecarts, suivi,
};
use crate::aeronefs::avion::Avion;
use crate::aeronefs::entretien::Potentiel;
use crate::aeronefs::epaves::Epaves;
use crate::aeronefs::heliportage::Heliportage;
use crate::aeronefs::navette::NavetteLargage;
use crate::aeronefs::pont::{SurPont, en_haute_mer};
use crate::aeronefs::service::VuePistes;
use crate::aeronefs::{Aeronef, Cellule, Emport, MissionFret, OrdreVol, Reservoir, Soute, Vol};
use crate::alertes::Alertes;
use crate::app::{Phase, Tick, a_son_tour, secondes};
use crate::arbres::Abattis;
use crate::batiments::Degats;
use crate::catalogue::Catalogue;
use crate::colonisation::convois::ColonsABord;
use crate::colons::Colonies;
use crate::commandement::OrganigrammeVu;
use crate::commandement::parcours::Suites;
use crate::constructions::VueConstructions;
use crate::constructions::installations::VueInstallations;
use crate::corps::Corps;
use crate::energie::{Courant, EnergieVue};
use crate::explosions::Eclair;
use crate::frappes::{BombeEnVol, BombesEnVol};
use crate::horaire;
use crate::incendies::Incendies;
use crate::lieux::Lieux;
use crate::logistique::{Cargaison, conteneurs_vus, emballes_vus, lots_vus};
use crate::lumieres::FuseeOuverte;
use crate::navires::fret::{LiaisonFret, cale_vue};
use crate::navires::soutes::Soutes;
use crate::navires::traversee::{Traversee, traversee_vue};
use crate::navires::{Cale, Embarquee, Embarques, Navire};
use crate::paquets::en_parallele;
use crate::passants::Passants;
use crate::poches::Poches;
use crate::production::Production;
use crate::rails::Reseau;
use crate::sante::Sante;
use crate::tiles::{Donnees, Gravats, TilesActives};
use crate::trains::fret::{Wagons, wagons_vus};
use crate::trains::{Roulage, Train, VueTrain, train_vu};
use crate::unites::{ABord, Dedans, Feu, Mobile, TirEffectue, Unite};
use crate::vehicules::Passagers;
use crate::zombies::batiments::ZombiesDedans;
use crate::zombies::veille::{Eveil, Rythme};
use crate::zombies::{Stocks, Zombie, Zombies};

mod unites;

use unites::voir_unites;
pub use unites::{VueUnites, vue_complete};

/// Période de l'état (ticks) : 10 Hz.
pub const PERIODE_ETAT: u64 = crate::app::fraction(1, 10);
/// Période au plus courte de ce qui est à bord (ticks) : 2 Hz ; leurs listes changent rarement,
/// et les unités à bord des navires sont des milliers.
const PERIODE_BORD: u64 = crate::app::fraction(1, 2);
/// Période au plus du recalcul de qui est à bord des navires : toute la force y est au départ.
const PERIODE_BORD_NAVIRES: u64 = crate::app::secondes(2);

/// Un tick où l'état est publié.
pub fn a_l_etat(tick: Res<Tick>) -> bool {
    tick.0.is_multiple_of(PERIODE_ETAT)
}

/// Vues de l'état, calculées avant son assemblage.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Vues;

/// Tirs et explosions de chaque tick, gardés jusqu'à l'état suivant.
#[derive(Resource, Debug, Default)]
pub struct Evenements {
    /// Tirs.
    tirs: Vec<TirVue>,
    /// Explosions.
    explosions: Vec<ExplosionVue>,
}

/// Aéronefs et navires à flot, numéros croissants.
#[derive(Resource, Debug, Default)]
pub struct VueFlotte {
    /// Aéronefs.
    aeronefs: Vec<AeronefVue>,
    /// Navires.
    navires: Vec<NavireVue>,
}

/// Traversées de la haute mer (G-01), relevées quand l'une change, ou ce qu'un navire y a à bord : entre-temps, le
/// client les fait avancer.
#[derive(Resource, Debug, Default)]
pub struct VueTraversees {
    /// Navires qui traversent, et ce qu'ils ont à bord.
    a_bord: Vec<(u32, Embarques)>,
    /// Tick du relevé, et leurs vues, numéros croissants.
    vues: Arc<(u64, Vec<TraverseeVue>)>,
}

/// Trains, numéros croissants.
#[derive(Resource, Debug, Default)]
pub struct VueTrains(Arc<Vec<TrainVue>>);

/// Cales, wagons et liaisons de fret des navires et des trains (D-03), numéros croissants, au tick où ils ont changé.
#[derive(Resource, Debug, Default)]
pub struct VueCales(Arc<(u64, Vec<CaleVue>)>);

/// Ce qui est à bord : ce que porte chaque véhicule ou navire, passagers des véhicules et des
/// aéronefs. Recalculé à [`PERIODE_BORD`] au plus, quand un embarquement, un débarquement, une
/// liste de passagers ou l'état de santé d'une personne à bord a changé.
#[derive(Resource, Debug, Default)]
pub struct VueBord {
    /// Véhicule ou navire → (unités à bord, embarcations à bord).
    charges: BTreeMap<u32, (usize, usize)>,
    /// Passagers des véhicules et des aéronefs qui en ont : numéro → unités, croissantes.
    passagers: Arc<BTreeMap<u32, Vec<PassagerVue>>>,
    /// Ceux des navires et des trains, dans leurs véhicules compris ; refaits quand quelqu'un monte ou descend.
    des_navires: Arc<BTreeMap<u32, Vec<PassagerVue>>>,
    /// Quelqu'un est monté ou descendu depuis.
    navires_sales: bool,
    /// Effectifs au dernier passage : à bord, embarcations, listes de passagers, soutes.
    effectifs: [usize; 4],
    /// Quelque chose a changé depuis le dernier calcul.
    sale: bool,
}

impl VueBord {
    /// Ce que le navire `n` a à bord, `colons` compris.
    fn embarques(&self, n: u32, colons: Option<&ColonsABord>) -> Embarques {
        let (unites, embarcations) = self.charges.get(&n).copied().unwrap_or_default();
        let (colons, convoi) = colons.map_or((0, None), |x| (x.nombre, x.convoi.map(|c| c.etape)));
        Embarques { unites, embarcations, colons, convoi }
    }
}

/// Cargaisons des véhicules logistiques et des aéronefs.
#[derive(Resource, Debug, Default)]
pub struct VueLogistique {
    /// Numéro → lots (plateau et citerne réunis), recalculés quand une cargaison a changé.
    cargaisons: Arc<BTreeMap<u32, CargaisonVue>>,
    /// Porteurs d'une cargaison au dernier passage.
    effectif: usize,
    /// Véhicules logistiques et engins de débarquement embarqués : numéro → celui qui les porte.
    embarques: Arc<BTreeMap<u32, u32>>,
}

/// Munitions en vol, plateformes sous voile, bâtiments occupés.
#[derive(Resource, Debug, Default)]
pub struct VueArmes {
    /// Bombes en vol, numéros croissants.
    munitions: Vec<MunitionVue>,
    /// Plateformes de largage, numéros croissants.
    plateformes: Vec<PlateformeVue>,
    /// Bâtiments occupés, (tile, bâtiment) croissants, avec la position de leur porte.
    batiments: Vec<(Pos, BatimentVue)>,
}

/// Les ressources de l'état et leurs systèmes, en phase Sortie : les vues aux ticks de l'état,
/// puis l'assemblage, après ce qu'il lit des autres plugins (organigramme, actions).
pub fn brancher(app: &mut App) {
    let phase = Phase::Sortie;
    app.init_resource::<Evenements>()
        .init_resource::<VueUnites>()
        .init_resource::<VueFlotte>()
        .init_resource::<VueTrains>()
        .init_resource::<VueTraversees>()
        .init_resource::<VueCales>()
        .init_resource::<VueBord>()
        .init_resource::<VueLogistique>()
        .init_resource::<VueDepots>()
        .init_resource::<VueArmes>()
        .add_systems(FixedUpdate, noter.in_set(phase))
        .add_systems(
            FixedUpdate,
            (
                voir_unites,
                voir_bord,
                (voir_flotte, voir_trains, voir_traversees).after(voir_bord),
                voir_cales,
                voir_logistique,
                voir_depots,
                voir_armes,
            )
                .in_set(phase)
                .in_set(Vues)
                .run_if(a_l_etat),
        )
        .add_systems(
            FixedUpdate,
            broadcast_state
                .after(Vues)
                .after(crate::aeronefs::service::relever)
                .after(noter)
                .after(crate::commandement::VueSet)
                .after(crate::actions::Observation)
                .after(crate::transports::Releves)
                .in_set(phase)
                .run_if(a_l_etat),
        );
}

/// Chaque tick : le tick aux threads des clients, ses tirs et ses explosions.
fn noter(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    shared: Res<SharedRes>,
    (mut tirs, mut explosions): (MessageReader<TirEffectue>, MessageReader<Eclair>),
    mut evenements: ResMut<Evenements>,
) {
    shared.0.publish_tick(tick.0);
    let e = &mut *evenements;
    e.tirs.extend(tirs.read().filter_map(|t| TirVue::new(t.de, t.hauteur, t.vers, t.abat, t.arme.0, t.munition)));
    // Les explosions nucléaires partent à part, gardées toute la partie ; celles des autres armes, à
    // leur distance de sécurité (éclats, souffle qui blesse).
    let leger = crate::explosions::seuils_victimes(&catalogue).map(|s| s.souffle_leger);
    let eclats = |c: &Charge| c.eclats.map_or(0.0, |e| e.rayon);
    let rayon = |c: &Charge| leger.map_or_else(|| eclats(c), |l| c.securite(l));
    e.explosions.extend(explosions.read().filter(|x| x.0.nucleaire.is_none()).map(|x| ExplosionVue {
        pos: x.0.pos,
        rayon: rayon(&x.0.charge).round().clamp(0.0, f32::from(u16::MAX)) as u16,
        incendiaire: x.0.charge.incendiaire.is_some(),
    }));
}

/// Ce qui est à bord ([`VueBord`]).
#[allow(clippy::type_complexity)]
fn voir_bord(
    tick: Res<Tick>,
    a_bord: Query<(&Unite, &ABord, Option<&Sante>)>,
    embarquees: Query<&Embarquee>,
    (listes, soutes): (Query<(&Unite, &Passagers)>, Query<(&Aeronef, &Soute)>),
    changements: (
        Query<(), Changed<ABord>>,
        Query<(), Changed<Embarquee>>,
        Query<(), Changed<Passagers>>,
        Query<(), Changed<Soute>>,
        Query<(), (With<ABord>, Changed<Sante>)>,
    ),
    mut vue: ResMut<VueBord>,
) {
    let effectifs = [a_bord.iter().len(), embarquees.iter().len(), listes.iter().len(), soutes.iter().len()];
    let (a, b, c, d, e) = &changements;
    let change = !(a.is_empty() && b.is_empty() && c.is_empty() && d.is_empty() && e.is_empty());
    let v = &mut *vue;
    v.sale |= change || effectifs != v.effectifs;
    v.navires_sales |= !a.is_empty() || !c.is_empty() || effectifs != v.effectifs;
    v.effectifs = effectifs;
    if v.navires_sales && a_son_tour(tick.0, PERIODE_BORD_NAVIRES, horaire::BORD) {
        v.navires_sales = false;
        v.des_navires = Arc::new(a_bord_des_navires(&a_bord, &listes));
    }
    if !v.sale || !a_son_tour(tick.0, PERIODE_BORD, horaire::BORD) {
        return;
    }
    v.sale = false;
    v.charges.clear();
    for (_, b, _) in &a_bord {
        v.charges.entry(b.vehicule).or_default().0 += 1;
    }
    for e in &embarquees {
        v.charges.entry(e.0).or_default().1 += 1;
    }
    let passagers = passagers(&a_bord, &listes, &soutes);
    if *v.passagers != passagers {
        v.passagers = Arc::new(passagers);
    }
}

/// Unités à bord de chaque navire et de chaque train, numéros croissants : les siennes, et les passagers des véhicules qu'il
/// porte.
fn a_bord_des_navires(
    a_bord: &Query<(&Unite, &ABord, Option<&Sante>)>,
    listes: &Query<(&Unite, &Passagers)>,
) -> BTreeMap<u32, Vec<PassagerVue>> {
    // Véhicules, et ce qui porte ceux qui ont des passagers.
    let vehicules: BTreeSet<u32> = listes.iter().map(|(u, _)| u.numero).collect();
    let occupes: BTreeSet<u32> = listes.iter().filter(|(_, p)| !p.liste.is_empty()).map(|(u, _)| u.numero).collect();
    let embarques: BTreeMap<u32, u32> =
        a_bord.iter().filter(|(u, ..)| occupes.contains(&u.numero)).map(|(u, b, _)| (u.numero, b.vehicule)).collect();
    let mut tous: Vec<(u32, PassagerVue)> = a_bord
        .iter()
        .filter_map(|(u, b, s)| {
            let porteur = if vehicules.contains(&b.vehicule) { *embarques.get(&b.vehicule)? } else { b.vehicule };
            Some((porteur, PassagerVue { numero: u.numero, genre: u.genre.0, etat: s.map_or(0, Sante::drapeaux) }))
        })
        .collect();
    tous.sort_unstable_by_key(|(porteur, p)| (*porteur, p.numero));
    let par_porteur = tous.chunk_by(|x, y| x.0 == y.0);
    par_porteur.map(|v| (v[0].0, v.iter().take(MAX_PASSAGERS_VUS).map(|x| x.1).collect())).collect()
}

/// Passagers des véhicules et des aéronefs qui en ont : numéro → unités à bord, croissantes.
fn passagers(
    a_bord: &Query<(&Unite, &ABord, Option<&Sante>)>,
    listes: &Query<(&Unite, &Passagers)>,
    soutes: &Query<(&Aeronef, &Soute)>,
) -> BTreeMap<u32, Vec<PassagerVue>> {
    let mut contenants: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    contenants.extend(listes.iter().filter(|(_, p)| !p.liste.is_empty()).map(|(u, p)| (u.numero, p.liste.clone())));
    contenants.extend(soutes.iter().filter(|(_, s)| s.nombre() > 0).map(|(a, s)| (a.numero, s.tous().collect())));
    if contenants.is_empty() {
        return BTreeMap::new();
    }
    let infos: BTreeMap<u32, (u16, u8)> = a_bord
        .iter()
        .filter(|(_, b, _)| contenants.contains_key(&b.vehicule))
        .map(|(u, _, s)| (u.numero, (u.genre.0, s.map_or(0, Sante::drapeaux))))
        .collect();
    contenants
        .into_iter()
        .map(|(v, liste)| {
            let mut unites: Vec<PassagerVue> = liste
                .iter()
                .filter_map(|n| infos.get(n).map(|&(genre, etat)| PassagerVue { numero: *n, genre, etat }))
                .collect();
            unites.sort_unstable_by_key(|p| p.numero);
            unites.truncate(MAX_PASSAGERS_VUS);
            (v, unites)
        })
        .collect()
}

/// Ce que l'état lit d'un aéronef.
type VueAeronef = (
    &'static Aeronef,
    &'static Vol,
    &'static Reservoir,
    &'static Soute,
    &'static OrdreVol,
    &'static Emport,
    Option<&'static Avion>,
    (
        &'static SurPont,
        (&'static MissionFret, &'static NavetteLargage, &'static Heliportage),
        Option<&'static Feu>,
        (&'static Potentiel, &'static Cellule),
    ),
);

/// Aéronefs et navires à flot ([`VueFlotte`]), avec ce que chaque navire a à bord, colons compris. Un aéronef posé
/// sur un navire qui traverse la haute mer n'est nulle part.
fn voir_flotte(
    catalogue: Res<Catalogue>,
    aeronefs: Query<VueAeronef>,
    navires: Query<crate::navires::VueNavire>,
    (bord, colons): (Res<VueBord>, Query<(&Navire, &ColonsABord)>),
    mut vue: ResMut<VueFlotte>,
) {
    let colons: BTreeMap<u32, &ColonsABord> = colons.iter().map(|(n, x)| (n.numero, x)).collect();
    let a_flot: BTreeSet<u32> = navires.iter().map(|x| x.0.numero).collect();
    let ici = aeronefs.iter().filter(|x| !en_haute_mer(x.1, x.7.0, |n| a_flot.contains(&n)));
    let mut a: Vec<AeronefVue> = ici.map(|x| aeronef_vu(&catalogue, x)).collect();
    a.sort_unstable_by_key(|a| a.numero);
    let mut n: Vec<NavireVue> = navires
        .iter()
        .map(|x| {
            let n = x.0.numero;
            crate::navires::navire_vu(&catalogue, x, bord.embarques(n, colons.get(&n).copied()))
        })
        .collect();
    n.sort_unstable_by_key(|n| n.numero);
    *vue = VueFlotte { aeronefs: a, navires: n };
}

/// Traversées de la haute mer ([`VueTraversees`]).
fn voir_traversees(
    (tick, catalogue, bord): (Res<Tick>, Res<Catalogue>, Res<VueBord>),
    navires: Query<(&Navire, Ref<Traversee>, &Cale, Option<&ColonsABord>)>,
    mut vue: ResMut<VueTraversees>,
) {
    let mut liste: Vec<_> = navires.iter().filter(|(_, x, ..)| !x.route.is_empty()).collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let a_bord: Vec<_> = liste.iter().map(|(n, .., c)| (n.numero, bord.embarques(n.numero, *c))).collect();
    // Un navire qui commence ou finit change la liste.
    if a_bord == vue.a_bord && !liste.iter().any(|(_, x, ..)| x.is_changed()) {
        return;
    }
    let paires = liste.iter().zip(&a_bord);
    let vues = paires.filter_map(|((n, x, cale, _), b)| traversee_vue(&catalogue, (n, x, cale), b.1, tick.0));
    vue.vues = Arc::new((tick.0.max(1), vues.take(MAX_TRAVERSEES).collect()));
    vue.a_bord = a_bord;
}

/// Trains ([`VueTrains`]) ; les attelages de ceux qui n'ont pas bougé sont repris de la vue d'avant.
fn voir_trains(
    (catalogue, lieux, reseau, bord): (Res<Catalogue>, Res<Lieux>, Res<Reseau>, Res<VueBord>),
    trains: Query<VueTrain>,
    bouges: Query<&Train, Changed<Roulage>>,
    mut vue: ResMut<VueTrains>,
) {
    let bouges: BTreeSet<u32> = bouges.iter().map(|n| n.numero).collect();
    let mut nouvelle: Vec<TrainVue> = trains
        .iter()
        .filter_map(|x| {
            let (n, r) = (x.0, x.1);
            let avant =
                vue.0.binary_search_by_key(&n.numero, |t| t.numero).ok().filter(|_| !bouges.contains(&n.numero));
            let attaches = match avant {
                Some(k) => vue.0[k].attaches.clone(),
                None => r.attaches(&reseau, catalogue.train(n.genre)?),
            };
            let unites = bord.charges.get(&n.numero).map_or(0, |c| c.0);
            Some(train_vu((&catalogue, &lieux), x, (attaches, unites as u32)))
        })
        .collect();
    nouvelle.sort_unstable_by_key(|t| t.numero);
    if nouvelle != *vue.0 {
        vue.0 = Arc::new(nouvelle);
    }
}

/// Navires dont les cales ou la liaison de fret ont changé.
type CalesChangees = Or<(Changed<Cale>, Changed<LiaisonFret>)>;

/// Cales, liaisons de fret et soutes ([`VueCales`]) : quand une cale ou une liaison a changé, et chaque seconde pour
/// les soutes, dont le carburant baisse à chaque tick.
fn voir_cales(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    navires: Query<(&Navire, &Cale, &LiaisonFret, &Soutes, Option<&Feu>)>,
    trains: Query<(&Train, &Wagons)>,
    (changees, wagons_changes): (Query<(), CalesChangees>, Query<(), Changed<Wagons>>),
    mut vue: ResMut<VueCales>,
) {
    if changees.is_empty() && wagons_changes.is_empty() && !tick.0.is_multiple_of(secondes(1)) {
        return;
    }
    let mut cales: Vec<CaleVue> = navires.iter().filter_map(|x| cale_vue(&catalogue, x)).collect();
    cales.extend(trains.iter().filter_map(|(n, w)| wagons_vus(n, w)));
    cales.sort_unstable_by_key(|c| c.numero);
    cales.truncate(MAX_CALES);
    if cales != vue.0.1 {
        vue.0 = Arc::new((tick.0.max(1), cales));
    }
}

/// Un aéronef tel que le client le voit.
fn aeronef_vu(
    catalogue: &Catalogue,
    (a, v, r, s, o, e, avion, (pont, (mission, navette, heliportage), feu, (potentiel, cellule))): <VueAeronef as bevy::ecs::query::QueryData>::Item<'_, '_>,
) -> AeronefVue {
    let plein = catalogue.aeronef(a.genre).map_or(1.0, |t| t.reservoir);
    let munitions = feu.zip(catalogue.aeronef(a.genre)).and_then(|(f, t)| f.jauge(&t.armes)).unwrap_or(0);
    let fret = match (&navette.0, heliportage.0, mission.0) {
        (Some(r), ..) => Some(FretVue { etape: r.vue(), tournee: Tournee::Largage }),
        (None, Some(r), _) => Some(r.vue()),
        (None, None, Some(m)) => Some(FretVue {
            etape: match m.etape {
                crate::unites::Etape::VersA => EtapeFret::VersDepot,
                crate::unites::Etape::Chargement => EtapeFret::Chargement,
                crate::unites::Etape::VersB => EtapeFret::VersDestination,
                crate::unites::Etape::Dechargement => EtapeFret::Dechargement,
            },
            tournee: Tournee::Simple,
        }),
        (None, None, None) => None,
    };
    // Un avion posé qui a un point où aller attend la piste : le client le montre.
    let but = match *o {
        OrdreVol::Poser { but } if v.phase != PhaseVol::Pose || avion.is_some() => {
            Some(v.poser.map_or(but, |(c, _)| c))
        }
        OrdreVol::Treuiller { but, .. } | OrdreVol::Passer { but, .. } => Some(but),
        _ => None,
    };
    let patrouille = match *o {
        OrdreVol::Patrouiller { circuit, .. } => Some(circuit),
        _ => None,
    };
    AeronefVue {
        numero: a.numero,
        genre: a.genre.0,
        pos: v.pos,
        hauteur: (v.hauteur * 10.0).round().clamp(0.0, f32::from(u16::MAX)) as u16,
        cap: cap_octet(v.cap),
        phase: v.phase,
        carburant: (r.0 / plein * 255.0).round().clamp(0.0, 255.0) as u8,
        passagers: s.nombre().min(255) as u8,
        but,
        patrouille,
        emport: e.nombre.min(255) as u8,
        chargement: e.voulu,
        // L'axe d'une navette de largage se voit pendant toute la rotation.
        frappe: match (*o, &navette.0) {
            (OrdreVol::Frapper { de, a } | OrdreVol::Larguer { de, a, .. }, _) => Some((de, a)),
            (_, Some(r)) => Some((r.de, r.a)),
            _ => None,
        },
        emplacement: avion.and_then(|x| x.emplacement),
        // Posé sur un pont, ou en route vers lui.
        pont: match *o {
            OrdreVol::Apponter { navire } => Some(navire),
            _ => pont.0.map(|p| p.navire),
        },
        munitions,
        fret,
        potentiel: potentiel.octet(catalogue.aeronef(a.genre).and_then(|t| t.entretien.as_ref())),
        perte: cellule.0.perte(),
        charge: catalogue.aeronef(a.genre).and_then(|t| crate::aeronefs::treuil::charge(t, s)).map(|g| g.0),
    }
}

/// Cargaisons, recalculées quand l'une a changé, et ceux qui les portent ([`VueLogistique`]).
#[allow(clippy::type_complexity)]
fn voir_logistique(
    tick: Res<Tick>,
    cargaisons: (Query<(&Unite, &Cargaison)>, Query<(&Aeronef, &Cargaison)>),
    changees: Query<(), Changed<Cargaison>>,
    a_bord: (Query<(&Unite, &ABord), With<Cargaison>>, Query<(&Navire, &Embarquee)>),
    mut vue: ResMut<VueLogistique>,
) {
    let effectif = cargaisons.0.iter().len() + cargaisons.1.iter().len();
    if effectif != vue.effectif || !changees.is_empty() {
        vue.effectif = effectif;
        vue.cargaisons = Arc::new(
            (cargaisons.0.iter().map(|(u, c)| (u.numero, c)))
                .chain(cargaisons.1.iter().map(|(a, c)| (a.numero, c)))
                .map(|(numero, c)| {
                    let lots = lots_vus(&c.tout(), MAX_LOTS);
                    let emballes = emballes_vus(&c.stock.emballes, MAX_LOTS);
                    (numero, CargaisonVue { numero, lots, emballes, conteneurs: conteneurs_vus(&c.stock.conteneurs) })
                })
                .collect(),
        );
    }
    if a_son_tour(tick.0, PERIODE_DEPOTS, horaire::DEPOTS) {
        let vehicules = a_bord.0.iter().map(|(u, b)| (u.numero, b.vehicule));
        let embarques: BTreeMap<u32, u32> = vehicules.chain(a_bord.1.iter().map(|(n, e)| (n.numero, e.0))).collect();
        if *vue.embarques != embarques {
            vue.embarques = Arc::new(embarques);
        }
    }
}

/// Bombes en vol, fusées éclairantes, plateformes sous voile, bâtiments occupés ([`VueArmes`]).
fn voir_armes(
    tick: Res<Tick>,
    (bombes, lumieres): (Res<BombesEnVol>, Res<crate::lumieres::Lumieres>),
    plateformes: Res<crate::largages::PlateformesEnVol>,
    occupants: Query<(&Unite, &Mobile, &Dedans)>,
    (colonies, zombies_dedans): (Res<Colonies>, Res<ZombiesDedans>),
    mut vue: ResMut<VueArmes>,
) {
    // Bombes en vol : position au tick de l'état, déduite du largage.
    let dm = |h: f32| (h * 10.0).round().clamp(0.0, f32::from(u16::MAX)) as u16;
    let bombe = |b: &BombeEnVol| {
        let (pos, h, cap) = b.position(tick.0);
        MunitionVue {
            numero: b.numero,
            bombe: b.bombe.0,
            pos,
            hauteur: dm(h),
            cap: cap_octet(cap),
            tireur: b.tireur,
            but: b.pos,
            reste: b.impact.saturating_sub(tick.0).min(u64::from(u16::MAX)) as u16,
        }
    };
    // Une fusée ouverte n'a plus de temps de vol : elle brûle (A-11).
    let fusee = |f: &FuseeOuverte| MunitionVue {
        numero: f.numero,
        bombe: f.bombe.0,
        pos: f.eclaire.pos,
        hauteur: dm(f.hauteur(tick.0)),
        cap: 0,
        tireur: f.tireur,
        but: f.eclaire.pos,
        reste: 0,
    };
    let mut munitions: Vec<MunitionVue> = bombes.0.iter().map(bombe).collect();
    munitions.extend(lumieres.fusees().iter().map(fusee));
    munitions.sort_unstable_by_key(|m| m.numero);
    let mut sous_voile: Vec<PlateformeVue> = plateformes.0.iter().map(|p| p.vue(tick.0)).collect();
    sous_voile.sort_unstable_by_key(|p| p.numero);
    // Bâtiments occupés : leurs occupants, leurs zombies, devant la porte. Des logements de colons, seuls
    // ceux où des zombies sont entrés : les autres sont dans la vue des habitants.
    let mut batiments: BTreeMap<(TileId, u64), (Pos, BatimentVue)> = BTreeMap::new();
    for (u, m, d) in &occupants {
        let (_, b) = batiments.entry((d.tile, d.batiment)).or_insert_with(|| {
            let zombies = zombies_dedans.nombre(d.tile, d.batiment);
            (m.pos, BatimentVue { tile: d.tile, batiment: d.batiment, occupants: Vec::new(), zombies })
        });
        b.occupants.push(u.numero);
    }
    for (&(tile, batiment), entres) in zombies_dedans.0.iter().filter(|(_, v)| !v.is_empty()) {
        if let Some(p) = colonies.porte((tile, batiment)) {
            let zombies = entres.len() as u32;
            let vue = BatimentVue { tile, batiment, occupants: Vec::new(), zombies };
            batiments.entry((tile, batiment)).or_insert((p, vue));
        }
    }
    let batiments = batiments
        .into_values()
        .map(|(p, mut b)| {
            b.occupants.sort_unstable();
            (p, b)
        })
        .collect();
    *vue = VueArmes { munitions, plateformes: sous_voile, batiments };
}

/// Ce que l'assemblage reprend tel quel des autres plugins, à leur version.
#[derive(Debug, Default)]
struct Versions {
    /// Alertes, à leur version.
    alertes: Arc<(u64, Vec<AlerteVue>)>,
    /// Dégâts des bâtiments : version, et chaque tile à la sienne.
    degats: (u64, Arc<ParTile<DegatsTile>>),
    /// Votes en cours et récents.
    votes: Arc<crate::dissuasion::Votes>,
    /// Dissuasion, à sa version.
    dissuasion: Arc<(u64, beta1_common::protocol::EtatDissuasion)>,
    /// Poches de survivants, à leur version.
    poches: Arc<(u64, Vec<beta1_common::protocol::PocheVue>)>,
    /// Garnisons des lieux, à leur version.
    garnisons: Arc<(u64, Vec<beta1_common::protocol::GarnisonVue>)>,
    /// Électricité, à sa version.
    energie: Arc<(u64, EnergieVue)>,
    /// Production, à sa version.
    production: Arc<(u64, Vec<beta1_common::protocol::ProductionVue>)>,
    /// Épaves des aéronefs, au tick où elles ont changé ; 0 tant qu'il n'y en a pas eu.
    epaves: Arc<(u64, Vec<beta1_common::protocol::EpaveVue>)>,
    /// Consignes de tir, au tick où l'une d'elles a changé ; 0 tant qu'il n'y en a pas eu.
    consignes_tir: Arc<(u64, Vec<beta1_common::protocol::ConsigneTirVue>)>,
    /// Groupements tactiques, à leur version.
    groupements: Arc<(u64, Vec<GroupementVue>)>,
    /// Feu des tiles où il est passé, à portée d'une vue.
    feux: Feux,
    /// Corps des tiles qui en ont eu.
    corps: CorpsVus,
    /// Logements des colons des tiles qui en ont eu.
    habitants: HabitantsVus,
}

/// Dégâts et feu des bâtiments, cases dégagées de leurs gravats, souffles qui ont abattu des arbres, par
/// tile à sa version.
fn degats_vus(degats: &Degats, gravats: &Gravats, abattis: &Abattis) -> ParTile<DegatsTile> {
    let touchees = degats.tiles.keys().chain(gravats.tiles.keys()).chain(abattis.tiles.keys());
    let tiles: BTreeSet<TileId> = touchees.copied().collect();
    let vue = |tile: TileId| {
        let (e, g) = (degats.tiles.get(&tile), gravats.tiles.get(&tile));
        let (etats, feux) = e.map(|e| (e.etats.clone(), e.feux.clone())).unwrap_or_default();
        let deblayees = g.map(|g| g.deblayees.clone()).unwrap_or_default();
        let a = abattis.tiles.get(&tile);
        let souffles = a.map(|a| a.souffles.clone()).unwrap_or_default();
        let versions = [e.map(|e| e.version), g.map(|g| g.version), a.map(|a| a.version)];
        let version = versions.into_iter().flatten().max().unwrap_or(0);
        (tile, (version, Arc::new(DegatsTile { tile, etats, feux, deblayees, souffles })))
    };
    tiles.into_iter().map(vue).collect()
}

/// L'état : les vues réunies dans l'instantané, avec les zombies des tiles actives, et toutes
/// les 2 s ([`au_lointain`]) le feu, les corps, les colons et les écarts de population, avec les densités et les
/// positions, que le premier joueur calcule pour tous ; publié aux threads des clients.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn broadcast_state(
    (tick, cadence): (Res<Tick>, Res<crate::app::Cadence>),
    shared: Res<SharedRes>,
    (catalogue, donnees): (Res<Catalogue>, Res<Donnees>),
    (stocks, actives, zombies): (Res<Stocks>, Res<TilesActives>, Query<&Zombies>),
    (mut unites, (mut flotte, trains, traversees, cales), bord, (logistique, mut depots), mut armes, mut evenements): (
        ResMut<VueUnites>,
        (ResMut<VueFlotte>, Res<VueTrains>, Res<VueTraversees>, Res<VueCales>),
        Res<VueBord>,
        (Res<VueLogistique>, ResMut<VueDepots>),
        ResMut<VueArmes>,
        ResMut<Evenements>,
    ),
    ((constructions, installations, coupures, pistes), alertes, (organigramme, suites), (actions, transports)): (
        (Res<VueConstructions>, Res<VueInstallations>, Res<crate::routes::vue::VueCoupures>, Res<VuePistes>),
        Res<Alertes>,
        (Res<OrganigrammeVu>, Res<Suites>),
        (Res<crate::actions::ActionsEnCours>, Res<crate::transports::Transports>),
    ),
    ((nucleaires, epaves, consignes_tir), (degats, gravats, abattis), votes, dissuasion, votants): (
        (Res<crate::explosions::Nucleaires>, Res<Epaves>, Res<crate::unites::ConsignesTir>),
        (Res<Degats>, Res<Gravats>, Res<Abattis>),
        Res<crate::dissuasion::Votes>,
        Res<crate::dissuasion::Dissuasion>,
        Res<crate::dissuasion::Votants>,
    ),
    (incendies, corps, (colonies, passants), poches): (
        Res<Incendies>,
        Res<Corps>,
        (Res<Colonies>, Res<Passants>),
        Res<Poches>,
    ),
    (courant, production, groupements): (Courant, Res<Production>, Res<crate::groupements::Groupements>),
    mut versions: Local<Versions>,
) {
    let v = &mut *versions;
    if v.alertes.0 != alertes.version {
        v.alertes = Arc::new((alertes.version, alertes.liste.clone()));
    }
    if v.votes.version != votes.version || v.votes.liste.len() != votes.liste.len() {
        v.votes = Arc::new(votes.clone());
    }
    if v.dissuasion.0 != dissuasion.version || v.dissuasion.1.missiles.len() != dissuasion.missiles.len() {
        v.dissuasion = Arc::new((dissuasion.version, dissuasion.vue()));
    }
    if v.poches.0 != poches.version {
        v.poches = Arc::new((poches.version, poches.vue()));
    }
    if epaves.is_changed() && !(epaves.0.is_empty() && v.epaves.1.is_empty()) {
        v.epaves = Arc::new((tick.0.max(1), epaves.vues()));
    }
    if consignes_tir.is_changed() && !(consignes_tir.est_vide() && v.consignes_tir.1.is_empty()) {
        v.consignes_tir = Arc::new((tick.0.max(1), consignes_tir.vues()));
    }
    let tenue = &courant.tenue;
    if v.garnisons.0 != tenue.version() {
        v.garnisons = Arc::new((tenue.version(), tenue.vue()));
    }
    if v.energie.0 != courant.version() {
        v.energie = Arc::new((courant.version(), courant.vue()));
    }
    if v.production.0 != production.version() {
        v.production = Arc::new((production.version(), production.vue(&tenue.lieux)));
    }
    if v.groupements.0 != groupements.version() {
        v.groupements = Arc::new((groupements.version(), groupements.vues()));
    }
    let version = degats.version.max(gravats.version).max(abattis.version);
    if version != v.degats.0 {
        v.degats = (version, Arc::new(degats_vus(&degats, &gravats, &abattis)));
    }
    let (u, f, a, e) = (&mut *unites, &mut *flotte, &mut *armes, &mut *evenements);
    let mesure = crate::mesure!("etat:zombies");
    let vues = (!au_lointain(tick.0, 1)).then(|| shared.0.vues());
    let tiles = zombies_vus(&actives, &zombies, (&catalogue, tick.0), vues.as_ref());
    drop(mesure);
    let mut inst = Instantane {
        tick: tick.0,
        tiles,
        densites: None,
        ecarts: None,
        unites: u.unites().clone(),
        aeronefs: std::mem::take(&mut f.aeronefs),
        navires: std::mem::take(&mut f.navires),
        trains: trains.0.clone(),
        tirs: std::mem::take(&mut e.tirs),
        explosions: std::mem::take(&mut e.explosions),
        munitions: std::mem::take(&mut a.munitions),
        plateformes: std::mem::take(&mut a.plateformes),
        batiments: std::mem::take(&mut a.batiments),
        feux: None,
        corps: None,
        constructions: constructions.0.clone(),
        depots: depots.depots.take(),
        itineraires: u.itineraires().clone(),
        suites: Suites::clone(&suites),
        cargaisons: logistique.cargaisons.clone(),
        embarques: logistique.embarques.clone(),
        passagers: bord.passagers.clone(),
        des_navires: bord.des_navires.clone(),
        alertes: v.alertes.clone(),
        organigramme: organigramme.0.clone(),
        actions: actions.0.clone(),
        transports: transports.0.clone(),
        positions: None,
        rangs: super::Rangs::default(),
        nucleaires: Arc::new(nucleaires.0.clone()),
        votants: votants.0.len().min(usize::from(u16::MAX)) as u16,
        votes: v.votes.clone(),
        dissuasion: v.dissuasion.clone(),
        poches: v.poches.clone(),
        garnisons: v.garnisons.clone(),
        energie: v.energie.clone(),
        production: v.production.clone(),
        traversees: traversees.vues.clone(),
        cales: cales.0.clone(),
        installations: installations.0.clone(),
        pistes: pistes.vues.clone(),
        epaves: v.epaves.clone(),
        consignes_tir: v.consignes_tir.clone(),
        groupements: v.groupements.clone(),
        degats: v.degats.1.clone(),
        coupures: coupures.0.clone(),
        habitants: None,
        passants: passants.0.clone(),
    };
    if au_lointain(tick.0, 1) {
        let mesure = crate::mesure!("etat:feux");
        inst.feux = feux_vus(&shared, &incendies, &mut v.feux);
        drop(mesure);
        inst.corps = corps_vus(&corps, &mut v.corps);
        inst.habitants = habitants_vus(&colonies, &mut v.habitants);
        // Faites par le premier joueur qui les lit.
        inst.densites = Some(OnceLock::new());
        inst.positions = Some(OnceLock::new());
        let _mesure = crate::mesure!("etat:ecarts");
        inst.ecarts = Some(ecarts(&donnees, &stocks, &actives, &zombies));
    }
    let joueurs = shared.0.client_count().min(usize::from(u16::MAX)) as u16;
    shared.0.publier_charge(cadence.pourcent(), actives.0.len());
    let etat = ServerMessage::State { tick: tick.0, joueurs, cadence: cadence.pourcent() };
    shared.0.broadcast_etat(etat.encode(), Arc::new(inst));
}

/// Zombies en deçà desquels un seul thread les prépare.
const SEUIL_ZOMBIES: usize = 4_000;

/// Distance du centre d'une tile à une vue (m) au-delà de laquelle ses zombies n'y paraissent pas : jusqu'à son coin, et de
/// quoi laisser la caméra avancer le temps que l'état parte.
const PRES_D_UNE_VUE: f32 = suivi::PORTEE + TILE_SIZE * std::f32::consts::FRAC_1_SQRT_2 + 500.0;

/// Zombies de chaque tile active, là où un observateur les voit au tick `tick` : en veille profonde, en chemin (A-01).
/// D'après ces `vues`, une tile que personne ne regarde reste vide.
fn zombies_vus(
    actives: &TilesActives,
    zombies: &Query<&Zombies>,
    (catalogue, tick): (&Catalogue, u64),
    vues: Option<&Regards>,
) -> BTreeMap<TileId, Vec<ZombieInst>> {
    let rythmes = Rythme::tous(catalogue.zombies());
    let vu = |z: &Zombie, eveil: Eveil| {
        let local = rythmes[usize::from(z.genre.0)].montre(z, eveil, tick);
        ZombieInst::new(z.id, local, z.cap, z.vitesse, z.etat != crate::zombies::Etat::Errance)
    };
    let mut tiles: Vec<(TileId, &Zombies, Vec<ZombieInst>)> =
        actives.0.iter().filter_map(|(&t, &e)| Some((t, zombies.get(e).ok()?, Vec::new()))).collect();
    let mut regardees: Vec<_> =
        tiles.iter_mut().filter(|(t, ..)| vues.is_none_or(|v| v.autour(*t, PRES_D_UNE_VUE))).collect();
    en_parallele(
        &mut regardees,
        SEUIL_ZOMBIES,
        |(_, tile, _)| tile.liste.len(),
        |(_, tile, vus)| *vus = tile.liste.iter().map(|z| vu(z, tile.eveil)).collect(),
    );
    tiles.into_iter().map(|(t, _, vus)| (t, vus)).collect()
}

/// Feu des tiles où il est passé, à portée d'une vue ; seules celles qui ont changé depuis le
/// dernier envoi (`vus`) sont recodées.
fn feux_vus(shared: &SharedRes, incendies: &Incendies, vus: &mut Feux) -> Option<Arc<Feux>> {
    let vues = shared.0.vues();
    for (t, f) in incendies.iter() {
        if f.version == 0 {
            continue;
        }
        if vus.get(&t).is_none_or(|(v, _)| *v != f.version) && vues.autour(t, RAYON_FEUX + 1500.0) {
            let etat = FeuTile {
                tile: t,
                en_feu: f.en_feu.plages(),
                brulees: f.brulees.plages(),
                mouillees: f.mouillees.plages(false),
                retardant: f.mouillees.plages(true),
                objets: f.objets.iter().map(|(&case, &rayon)| ObjetEnFeu { case, rayon }).collect(),
            };
            vus.insert(t, (f.version, Arc::new(etat)));
        }
    }
    (!vus.is_empty()).then(|| Arc::new(vus.clone()))
}

/// Logements des colons des tiles qui en ont eu ; seules celles qui ont changé (`vus`) sont recodées.
fn habitants_vus(colonies: &Colonies, vus: &mut HabitantsVus) -> Option<Arc<HabitantsVus>> {
    for (tile, h) in colonies.tiles().filter(|(_, h)| h.version > 0) {
        if vus.get(&tile).is_none_or(|(v, _)| *v != h.version) {
            let logements = h.habites().map(|(b, f)| (b, f.presents)).take(MAX_LOGEMENTS_TILE).collect();
            vus.insert(tile, (h.version, Arc::new(HabitantsTile { tile, logements })));
        }
    }
    (!vus.is_empty()).then(|| Arc::new(vus.clone()))
}

/// Corps des tiles qui en ont eu ; seules celles qui ont changé (`vus`) sont recodées.
fn corps_vus(corps: &Corps, vus: &mut CorpsVus) -> Option<Arc<CorpsVus>> {
    for (t, c) in &corps.tiles {
        if vus.get(t).is_none_or(|(v, _)| *v != c.version) {
            let etat = CorpsTile { tile: *t, cases: c.cases.iter().map(|(&k, &n)| (k, n)).collect() };
            vus.insert(*t, (c.version, Arc::new(etat)));
        }
    }
    (!vus.is_empty()).then(|| Arc::new(vus.clone()))
}
