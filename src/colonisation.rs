//! Installation des colons (A-15) : du navire qui les amène au logement où ils vivent.
//!
//! Un seul ordre, `Installer` autour d'un point : le navire fait route vers le port **repris** le plus
//! proche que la route relie à ce point ([`convois`]) ; mouillé devant, il débarque ses colons, et
//! chacun marche jusqu'à un logement libre, le plus près du point d'abord ([`debarquer`]). Comme un
//! ordonnanceur qui place des pods : le joueur donne une zone, pas un bâtiment. Vide, il fait la navette
//! avec l'outre-mer.
//!
//! - **Un port est repris** quand il a sa garnison ([`Tenue`](crate::lieux::Tenue)) et qu'aucun zombie n'est à moins de
//!   `rayon_tenu` de lui (tile active), ou que sa tile est sûre (tile inerte).
//! - **On ne loge que dans une tile sûre** (A-14 : ni elle ni ses voisines n'ont de zombie), dans un bâtiment
//!   d'habitation encore debout, un colon pour `surface` m² de plancher. Sans place, ils restent à bord.
//! - **Un logement qui brûle** est évacué vers les logements libres les plus proches ; sans place, on se serre chez
//!   les voisins ([`evacuer`]), au risque d'y tomber malade. Dès que des logements se libèrent dans les tiles sûres
//!   d'alentour, ceux qui sont de trop s'y répartissent ([`desserrer`]).
//! - Les tiles habitées dont une voisine a des zombies sont tenues **actives** ([`veiller`]) : la chute
//!   d'une colonie est simulée, zombie par zombie, sans qu'aucune règle n'en décide.

use std::collections::{BTreeMap, BTreeSet};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::EtapeConvoi;

use crate::app::{Phase, Tick, secondes, ticks_de};
use crate::batiments::{Degats, FeuxBatiments, brulent, habitable};
use crate::catalogue::Catalogue;
use crate::colons::{Cle, Colonies, Demenager, Installes, Logement, Vie};
use crate::etat::Inscrire;
use crate::navigation::escales::Escales;
use crate::navires::{DeploiementNavires, Navire};
use crate::quais::Debarquements;
use crate::tiles::{ActiverTile, PERIODE_DEMANDE, Terrain, Terrains, autour};
use crate::unites::{ReceptionOrdres, tiles_autour};
use crate::zombies::presence::Presence;

pub mod convois;

use convois::ColonsABord;

/// Période de l'escale et de la lecture des logements (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Période de l'embarquement et du débarquement (ticks) : 10 s.
const PERIODE_ECHANGE: u64 = secondes(10);
/// Tick où l'on desserre les logements trop pleins, dans la même période : ni évacuation ni débarquement à ce tick,
/// qui prendraient les mêmes places.
const PHASE_DESSERRER: u64 = PERIODE / 2;
/// Passages pour voir tous les logements trop pleins : une minute.
const TOURS: u64 = 6;
/// Tiles dont on lit les logements en même temps, au plus.
const LECTURES: usize = 9;
/// Une route à moins de cela du port et du point choisi les relie (m).
const ACCROCHE: f64 = 500.0;
/// Distance où l'on évacue les colons d'un bâtiment qui brûle (m) : les tiles voisines.
const EVACUATION: f32 = 1000.0;

/// Logements des tiles où l'on cherche à loger des colons ; oubliés quand plus personne n'en cherche.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Logements(BTreeMap<TileId, Vec<Logement>>);

crate::etat::format::sauver_newtype!(Logements);

/// Communes dont des logements ont des zombies dans leur tile ou une voisine, et l'un d'eux ; hors de
/// l'état : relevé chaque seconde.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Menaces(pub BTreeMap<u32, Pos>);

/// Du navire au logement (phase Logistique, avant [`Vie`]).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Colonisation;

/// Plugin de la colonisation.
pub struct ColonisationPlugin;

impl Plugin for ColonisationPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_composant::<Navire, ColonsABord>("colonisation.a_bord")
            .inscrire_ressource::<Logements>("colonisation.logements");
        app.init_resource::<Logements>()
            .init_resource::<Menaces>()
            .add_systems(FixedUpdate, convois::deployer.in_set(Phase::Tiles).after(DeploiementNavires))
            .add_systems(FixedUpdate, convois::ordonner.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(FixedUpdate, veiller.in_set(Phase::Perception).before(crate::zombies::chasse::percevoir))
            .add_systems(
                FixedUpdate,
                (lire, convois::faire_route, convois::embarquer, evacuer, desserrer, debarquer)
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(Colonisation)
                    .after(Debarquements)
                    .before(Vie),
            );
    }
}

/// Logements d'une tile : ses bâtiments d'habitation où l'on peut entrer, dans une commune.
fn logements(t: TileId, terrain: &Terrain, surface: f32) -> Vec<Logement> {
    let Some(communes) = terrain.communes.as_ref() else { return Vec::new() };
    let habitations = terrain.batiments.iter().filter(|b| b.plancher > 0);
    habitations
        .filter_map(|b| {
            let places = ((b.plancher as f32 / surface) as u32).max(1);
            Some(Logement { cle: (t, b.id), porte: b.porte, commune: communes.code_en(b.porte)?, places })
        })
        .collect()
}

/// Ce qu'il faut pour trouver un logement libre.
#[derive(SystemParam)]
struct Vacances<'w> {
    logements: Res<'w, Logements>,
    colonies: Res<'w, Colonies>,
    feux: Res<'w, FeuxBatiments>,
    degats: Res<'w, Degats>,
}

impl Vacances<'_> {
    /// Places pour `nombre` colons au plus, à moins de `rayon` m de `centre`, dans les tiles que `permise`
    /// accepte : les plus proches d'abord ; on y vit à `serres` colons par place au plus. `pris` : ce que ce tick a
    /// déjà donné, complété.
    fn loger(
        &self,
        (centre, rayon, serres): (Pos, f32, f32),
        mut nombre: u32,
        permise: impl Fn(TileId) -> bool,
        pris: &mut BTreeMap<Cle, u32>,
    ) -> Vec<(Logement, u32)> {
        let tiles = tiles_autour(centre, rayon).into_iter().filter(|t| permise(*t));
        let mut offres: Vec<(f32, Logement, u32)> = tiles
            .filter_map(|t| self.logements.0.get(&t))
            .flatten()
            .filter_map(|l| {
                let occupes = self.colonies.foyer(l.cle).map_or(0, |f| f.presents + f.attendus);
                let places = (l.places as f32 * serres) as u32;
                let libres = places.saturating_sub(occupes + pris.get(&l.cle).copied().unwrap_or(0));
                let d = centre.distance(l.devant());
                (libres > 0 && d <= rayon).then_some((d, *l, libres))
            })
            .collect();
        offres.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cle.cmp(&b.1.cle)));
        let mut choisis = Vec::new();
        for (_, l, libres) in offres {
            if nombre == 0 {
                break;
            }
            if !habitable(&self.feux, &self.degats, l.cle.0, l.cle.1) {
                continue;
            }
            let k = libres.min(nombre);
            nombre -= k;
            *pris.entry(l.cle).or_insert(0) += k;
            choisis.push((l, k));
        }
        choisis
    }
}

/// Logements habités en feu : le bâtiment, devant sa porte, ses colons.
fn sinistres(colonies: &Colonies, feux: &FeuxBatiments, degats: &Degats) -> Vec<(Cle, Pos, u32)> {
    if feux.en_feu == 0 {
        return Vec::new();
    }
    let habitees = colonies.tiles().map(|(t, _)| t);
    habitees
        .flat_map(|t| brulent(feux, degats, t).map(move |b| (t, b)))
        .filter_map(|cle| Some((cle, colonies.porte(cle)?, colonies.presents(cle))))
        .collect()
}

/// Lit les logements des tiles où l'on va loger des colons, quelques tiles à la fois ; oublie les autres.
fn lire(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    navires: Query<&ColonsABord>,
    (colonies, feux, degats): (Res<Colonies>, Res<FeuxBatiments>, Res<Degats>),
    mut terrains: Terrains,
    mut connus: ResMut<Logements>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let Some(r) = catalogue.colons() else { return };
    let zones = navires.iter().filter_map(|x| x.convoi?.installe()).flat_map(|z| tiles_autour(z, r.rayon));
    let mut voulues: BTreeSet<TileId> = zones.collect();
    voulues.extend(sinistres(&colonies, &feux, &degats).into_iter().flat_map(|(cle, ..)| autour(cle.0)));
    voulues.extend(colonies.serres().flat_map(|((t, _), _)| autour(t)));
    if connus.0.keys().any(|t| !voulues.contains(t)) {
        connus.0.retain(|t, _| voulues.contains(t));
    }
    let manquantes: Vec<TileId> = voulues.into_iter().filter(|t| !connus.0.contains_key(t)).take(LECTURES).collect();
    for t in manquantes {
        match terrains.terrain(t) {
            Some(x) => {
                let v = logements(t, x, r.surface);
                connus.0.insert(t, v);
            }
            None => terrains.demander(t),
        }
    }
}

/// Les colons d'un bâtiment qui brûle passent dans les logements libres les plus proches, puis se serrent chez les
/// voisins ; sans place, ils y restent.
fn evacuer((tick, catalogue): (Res<Tick>, Res<Catalogue>), vacances: Vacances, mut departs: MessageWriter<Demenager>) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let Some(r) = catalogue.colons() else { return };
    let mut pris = BTreeMap::new();
    for (de, porte, mut nombre) in sinistres(&vacances.colonies, &vacances.feux, &vacances.degats) {
        for serres in [1.0, r.entassement] {
            let choisis = vacances.loger((porte, EVACUATION, serres), nombre, |_| true, &mut pris);
            nombre -= choisis.iter().map(|(_, k)| k).sum::<u32>();
            departs.write_batch(choisis.into_iter().map(|(vers, nombre)| Demenager { de, vers, nombre }));
        }
    }
}

/// Les colons de trop d'un logement passent dans les logements libres les plus proches, en tile sûre comme le leur.
/// Chacun son tour, d'un passage à l'autre : la recherche s'étale sur [`TOURS`] passages.
fn desserrer(tick: Res<Tick>, vacances: Vacances, presence: Presence, mut departs: MessageWriter<Demenager>) {
    if tick.0 % PERIODE_ECHANGE != PHASE_DESSERRER {
        return;
    }
    let tour = tick.0 / PERIODE_ECHANGE % TOURS;
    let mut pris = BTreeMap::new();
    for (de, f) in vacances.colonies.serres().filter(|(cle, _)| cle.1 % TOURS == tour && presence.sure(cle.0)) {
        let choisis = vacances.loger((f.devant(de.0), EVACUATION, 1.0), f.surnombre(), |t| presence.sure(t), &mut pris);
        departs.write_batch(choisis.into_iter().map(|(vers, nombre)| Demenager { de, vers, nombre }));
    }
}

/// Un navire à quai dans son port débarque ses colons, au débit du catalogue : chacun part à pied vers son logement.
fn debarquer(
    (tick, catalogue, escales): (Res<Tick>, Res<Catalogue>, Escales),
    vacances: Vacances,
    presence: Presence,
    mut navires: Query<(&Navire, &mut ColonsABord)>,
    mut installes: MessageWriter<Installes>,
) {
    if !tick.0.is_multiple_of(PERIODE_ECHANGE) {
        return;
    }
    let Some(r) = catalogue.colons() else { return };
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, _)| n.numero);
    let mut pris = BTreeMap::new();
    for (n, mut x) in liste {
        let Some(mut c) = x.convoi else { continue };
        if !matches!(c.etape, EtapeConvoi::Debarque | EtapeConvoi::SansLogement) {
            continue;
        }
        let port = c.port.and_then(|k| Some((k, escales.escale(k)?.0)));
        let (Some(zone), Some((k, port))) = (c.installe(), port) else { continue };
        // Les plus proches d'abord : il faut les connaître tous.
        if !tiles_autour(zone, r.rayon).iter().all(|t| vacances.logements.0.contains_key(t)) {
            continue;
        }
        // Au mouillage, les chalands en portent moins que la passerelle d'un quai.
        let part = catalogue.navire(n.genre).map_or(0.0, |t| escales.part(k, t));
        let nombre = c.passent(r.debit * part).min(x.nombre);
        let choisis = vacances.loger((zone, r.rayon, 1.0), nombre, |t| presence.sure(t), &mut pris);
        let partis: u32 = choisis.iter().map(|(_, k)| k).sum();
        c.credit -= partis as f32;
        if nombre > 0 {
            c.etape = if partis == 0 { EtapeConvoi::SansLogement } else { EtapeConvoi::Debarque };
        }
        installes.write_batch(choisis.into_iter().map(|(logement, nombre)| {
            let trajet = ticks_de(port.distance(logement.devant()) * r.detour / r.marche);
            Installes { logement, nombre, depuis: tick.0, arrivee: tick.0 + trajet.max(1) }
        }));
        x.nombre -= partis;
        x.convoi = if x.nombre > 0 { Some(c) } else { c.debarques() };
        if x.nombre == 0 {
            info!(numero = n.numero, "navire : tous ses colons sont à terre");
        }
    }
}

/// Tient actives les tiles habitées qui ont des zombies chez elles ou à côté, celles de ces zombies, et
/// celles où des mordus vont se relever ; relève les communes menacées.
fn veiller(
    tick: Res<Tick>,
    colonies: Res<Colonies>,
    presence: Presence,
    mut menaces: ResMut<Menaces>,
    mut activer: MessageWriter<ActiverTile>,
) {
    if !tick.0.is_multiple_of(PERIODE_DEMANDE) {
        return;
    }
    let mut voulues: BTreeSet<TileId> = colonies.tiles_des_mordus().collect();
    let mut menacees: BTreeMap<u32, Pos> = BTreeMap::new();
    for (t, h) in colonies.tiles() {
        if h.habites().next().is_none() {
            continue;
        }
        let hostiles: Vec<TileId> = autour(t).filter(|v| !presence.vide(*v)).collect();
        if hostiles.is_empty() {
            continue;
        }
        voulues.insert(t);
        voulues.extend(hostiles);
        for (_, f) in h.habites() {
            menacees.entry(f.commune).or_insert(Pos { tile: t, local: f.porte });
        }
    }
    activer.write_batch(voulues.into_iter().map(ActiverTile));
    menaces.set_if_neq(Menaces(menacees));
}
