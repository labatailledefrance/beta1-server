//! Installation des colons (A-15) : du navire qui les amène au logement où ils vivent.
//!
//! Un seul ordre, `Installer` autour d'un point : le navire fait route vers le port **repris** le plus
//! proche que la route relie à ce point ([`faire_route`]) ; mouillé devant, il débarque ses colons, et
//! chacun marche jusqu'à un logement libre, le plus près du point d'abord ([`debarquer`]). Comme un
//! ordonnanceur qui place des pods : le joueur donne une zone, pas un bâtiment.
//!
//! - **Un port est repris** quand aucun zombie n'est à moins de `rayon_tenu` de lui (tile active), ou quand
//!   sa tile est sûre (tile inerte).
//! - **On ne loge que dans une tile sûre** (A-14 : ni elle ni ses voisines n'ont de zombie), dans un bâtiment
//!   d'habitation encore debout, un colon pour `surface` m² de plancher. Sans place, ils restent à bord.
//! - **Un logement qui brûle** est évacué vers les logements libres les plus proches ([`evacuer`]).
//! - Les tiles habitées dont une voisine a des zombies sont tenues **actives** ([`veiller`]) : la chute
//!   d'une colonie est simulée, zombie par zombie, sans qu'aucune règle n'en décide.

use std::collections::{BTreeMap, BTreeSet};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;

use crate::app::{Phase, ScenarioEnCours, Tick, secondes, ticks_de};
use crate::batiments::{Degats, FeuxBatiments, brulent, habitable};
use crate::catalogue::Catalogue;
use crate::colons::{Cle, Colonies, Demenager, Installes, Logement, Vie};
use crate::etat::Inscrire;
use crate::navigation::{Carte, Gabarit, route::mouillage};
use crate::navires::{Appareiller, Debarquements, DeploiementNavires, ECART_MOUILLAGE, Nage, Navire, OrdreNavire};
use crate::routes::Routes;
use crate::tiles::{ActiverTile, Donnees, PERIODE_DEMANDE, Terrain, Terrains, autour};
use crate::unites::{OrdreJoueur, ReceptionOrdres, tiles_autour};
use crate::zombies::presence::Presence;

/// Période de l'escale et de la lecture des logements (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Période du débarquement (ticks) : 10 s.
const PERIODE_DEBARQUEMENT: u64 = secondes(10);
/// Tiles dont on lit les logements en même temps, au plus.
const LECTURES: usize = 9;
/// Une route à moins de cela du port et du point choisi les relie (m).
const ACCROCHE: f64 = 500.0;
/// Distance où l'on évacue les colons d'un bâtiment qui brûle (m) : les tiles voisines.
const EVACUATION: f32 = 1000.0;

/// Colons à bord d'un navire, et où les installer.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct ColonsABord {
    /// Combien.
    pub nombre: u32,
    /// Ordre `Installer` en cours.
    pub installation: Option<Installation>,
}

/// Un navire va installer ses colons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Installation {
    /// Point autour duquel les loger.
    pub zone: Pos,
    /// Port repris où il les débarque ; `None` : il en attend un.
    pub port: Option<Pos>,
    /// Part de colon déjà débarquée : le débit ne tombe pas juste.
    credit: f32,
}

/// Un logement et ce qu'il contient.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Offre {
    logement: Logement,
    /// Colons au plus.
    places: u32,
}

/// Logements des tiles où l'on cherche à loger des colons ; oubliés quand plus personne n'en cherche.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Logements(BTreeMap<TileId, Vec<Offre>>);

crate::etat::format::sauver_struct!(ColonsABord { nombre, installation });
crate::etat::format::sauver_struct!(Installation { zone, port, credit });
crate::etat::format::sauver_struct!(Offre { logement, places });
crate::etat::format::sauver_newtype!(Logements);

/// Ports de la publication (lieux de la catégorie « ports »).
#[derive(Resource, Debug, Clone, Default)]
pub struct Ports(pub Vec<Pos>);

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
            .init_resource::<Ports>()
            .init_resource::<Menaces>()
            .add_systems(FixedUpdate, embarquer.in_set(Phase::Tiles).after(DeploiementNavires))
            .add_systems(FixedUpdate, ordonner.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(FixedUpdate, veiller.in_set(Phase::Perception).before(crate::zombies::chasse::percevoir))
            .add_systems(
                FixedUpdate,
                (lire, faire_route, evacuer, debarquer)
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(Colonisation)
                    .after(Debarquements)
                    .before(Vie),
            );
    }

    fn finish(&self, app: &mut App) {
        if let Some(p) = app.world().get_resource::<Donnees>().and_then(|d| d.0.clone()) {
            app.insert_resource(Ports(p.lieux("ports")));
        }
    }
}

/// Un navire du scénario qui vient d'être mis à flot embarque ses colons.
fn embarquer(
    scenario: Res<ScenarioEnCours>,
    nouveaux: Query<(Entity, &Navire, Has<ColonsABord>), Added<Navire>>,
    mut commands: Commands,
) {
    let Some(s) = scenario.0.as_ref() else { return };
    // Un navire repris d'un instantané a déjà les siens.
    for (e, n, _) in nouveaux.iter().filter(|(.., deja)| !deja) {
        let nombre = s.navires.get(usize::from(n.rang)).map_or(0, |x| u32::from(x.colons));
        if nombre > 0 {
            commands.entity(e).insert(ColonsABord { nombre, installation: None });
        }
    }
}

/// `Installer` lance l'installation ; tout autre ordre donné au navire l'arrête.
fn ordonner(mut lus: MessageReader<OrdreJoueur>, mut navires: Query<(&Navire, &mut ColonsABord)>) {
    for o in lus.read() {
        for (_, mut x) in navires.iter_mut().filter(|(n, _)| o.unites.contains(&n.numero)) {
            let voulue = match o.consigne {
                Consigne::Installer { zone } if x.nombre > 0 => Some(Installation { zone, port: None, credit: 0.0 }),
                _ => None,
            };
            if x.installation != voulue {
                x.installation = voulue;
            }
        }
    }
}

/// Logements d'une tile : ses bâtiments d'habitation où l'on peut entrer, dans une commune.
fn logements(t: TileId, terrain: &Terrain, surface: f32) -> Vec<Offre> {
    let Some(communes) = terrain.communes.as_ref() else { return Vec::new() };
    let habitations = terrain.batiments.iter().filter(|b| b.plancher > 0);
    habitations
        .filter_map(|b| {
            let logement = Logement { cle: (t, b.id), porte: b.porte, commune: communes.code_en(b.porte)? };
            Some(Offre { logement, places: ((b.plancher as f32 / surface) as u32).max(1) })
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
    /// accepte : les plus proches d'abord. `pris` : ce que ce tick a déjà donné, complété.
    fn loger(
        &self,
        (centre, rayon): (Pos, f32),
        mut nombre: u32,
        permise: impl Fn(TileId) -> bool,
        pris: &mut BTreeMap<Cle, u32>,
    ) -> Vec<(Logement, u32)> {
        let tiles = tiles_autour(centre, rayon).into_iter().filter(|t| permise(*t));
        let mut offres: Vec<(f32, Logement, u32)> = tiles
            .filter_map(|t| self.logements.0.get(&t))
            .flatten()
            .filter_map(|o| {
                let l = o.logement;
                let occupes = self.colonies.foyer(l.cle).map_or(0, |f| f.presents + f.attendus);
                let libres = o.places.saturating_sub(occupes + pris.get(&l.cle).copied().unwrap_or(0));
                let d = centre.distance(l.devant());
                (libres > 0 && d <= rayon).then_some((d, l, libres))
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
    let zones = navires.iter().filter_map(|x| x.installation).flat_map(|i| tiles_autour(i.zone, r.rayon));
    let mut voulues: BTreeSet<TileId> = zones.collect();
    voulues.extend(sinistres(&colonies, &feux, &degats).into_iter().flat_map(|(cle, ..)| autour(cle.0)));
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

/// Un navire qui installe ses colons choisit son port, et le garde tant qu'il est repris.
fn faire_route(
    (tick, catalogue, carte, routes): (Res<Tick>, Res<Catalogue>, Res<Carte>, Res<Routes>),
    ports: Res<Ports>,
    presence: Presence,
    mut navires: Query<(&Navire, &Nage, Option<&mut ColonsABord>)>,
    mut appareiller: MessageWriter<Appareiller>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let (Some(r), Some(s)) = (catalogue.colons(), catalogue.sante()) else { return };
    let repris = |p: Pos| presence.repris(p, s.rayon_tenu);
    let attend = |x: &ColonsABord| x.installation.is_some_and(|i| !i.port.is_some_and(repris));
    if !navires.iter().any(|(.., x)| x.is_some_and(attend)) {
        return;
    }
    let flotte: Vec<(u32, Pos)> = navires.iter().map(|(n, nage, _)| (n.numero, nage.pos)).collect();
    let mut liste: Vec<_> = navires.iter_mut().filter_map(|(n, nage, x)| Some((*n, nage.pos, x?))).collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let mut choisis: Vec<Pos> = Vec::new();
    for (n, pos, mut x) in liste {
        let Some(i) = x.installation.filter(|_| attend(&x)) else { continue };
        let Some(genre) = catalogue.navire(n.genre) else { continue };
        let ecart = f64::from(genre.longueur * ECART_MOUILLAGE);
        let mut pris: Vec<Pos> = flotte.iter().filter(|(k, _)| *k != n.numero).map(|(_, p)| *p).collect();
        pris.extend(&choisis);
        let zone = pos.tile.zone();
        let mut possibles: Vec<Pos> =
            ports.0.iter().copied().filter(|p| p.tile.zone() == zone && i.zone.tile.zone() == zone).collect();
        possibles.sort_by(|a, b| a.distance(i.zone).total_cmp(&b.distance(i.zone)));
        let escale = possibles.into_iter().filter(|p| repris(*p)).find_map(|p| {
            let relie = routes.0.as_ref().is_none_or(|x| x.relies(p, i.zone, ACCROCHE));
            let m = mouillage(&carte.0, Gabarit::de(genre), p, &pris, ecart).filter(|_| relie)?;
            (m.distance(p) <= r.rayon_port).then_some((p, m))
        });
        let port = escale.map(|(p, _)| p);
        if i.port != port {
            x.installation = Some(Installation { port, ..i });
        }
        if let Some((_, but)) = escale {
            info!("navire {} : {} colons à installer, il rejoint un port", n.numero, x.nombre);
            choisis.push(but);
            appareiller.write(Appareiller { navire: n.numero, but });
        }
    }
}

/// Les colons d'un bâtiment qui brûle passent dans les logements libres les plus proches ; sans place, ils
/// y restent.
fn evacuer(tick: Res<Tick>, vacances: Vacances, mut departs: MessageWriter<Demenager>) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut pris = BTreeMap::new();
    for (de, porte, nombre) in sinistres(&vacances.colonies, &vacances.feux, &vacances.degats) {
        let choisis = vacances.loger((porte, EVACUATION), nombre, |_| true, &mut pris);
        departs.write_batch(choisis.into_iter().map(|(vers, nombre)| Demenager { de, vers, nombre }));
    }
}

/// Un navire mouillé devant son port débarque ses colons, au débit du catalogue : chacun part à pied vers
/// son logement.
fn debarquer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    vacances: Vacances,
    presence: Presence,
    mut navires: Query<(&Navire, &Nage, &OrdreNavire, &mut ColonsABord)>,
    mut installes: MessageWriter<Installes>,
) {
    if !tick.0.is_multiple_of(PERIODE_DEBARQUEMENT) {
        return;
    }
    let Some(r) = catalogue.colons() else { return };
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let debit = r.debit * PERIODE_DEBARQUEMENT as f32 / secondes(60) as f32;
    let mut pris = BTreeMap::new();
    for (n, nage, ordre, mut x) in liste {
        let Some((mut i, port)) = x.installation.and_then(|i| Some((i, i.port?))) else { continue };
        let a_quai = *ordre == OrdreNavire::Tenir && nage.vitesse == 0.0 && nage.pos.distance(port) <= r.rayon_port;
        // Les plus proches d'abord : il faut les connaître tous.
        let connus = || tiles_autour(i.zone, r.rayon).iter().all(|t| vacances.logements.0.contains_key(t));
        if !a_quai || !connus() {
            continue;
        }
        // Faute de place, le débit ne s'accumule pas.
        i.credit = (i.credit + debit).min(debit + 1.0);
        let nombre = (i.credit as u32).min(x.nombre);
        let choisis = vacances.loger((i.zone, r.rayon), nombre, |t| presence.sure(t), &mut pris);
        let partis: u32 = choisis.iter().map(|(_, k)| k).sum();
        i.credit -= partis as f32;
        installes.write_batch(choisis.into_iter().map(|(logement, nombre)| {
            let trajet = ticks_de(port.distance(logement.devant()) * r.detour / r.marche);
            Installes { logement, nombre, depuis: tick.0, arrivee: tick.0 + trajet.max(1) }
        }));
        x.nombre -= partis;
        x.installation = (x.nombre > 0).then_some(i);
        if x.nombre == 0 {
            info!("navire {} : tous ses colons sont à terre", n.numero);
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
