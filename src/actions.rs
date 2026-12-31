//! Actions en cours et leur avancement, pour les barres de progression des clients (D-04) :
//! chargement, plein, munitions, mise en batterie, mission de feu, soins, attelage et réparation
//! d'un véhicule, entretien d'un aéronef, corps ramassés ou brûlés, largage, navettes. Celui d'un chantier est déjà dans sa construction.
//!
//! Rien de tout cela n'entre dans la simulation : le plugin **lit** l'état, deux fois par
//! seconde, et en déduit une part. Quand l'état ne dit pas d'où l'action est partie (coups
//! d'une mission, corps d'une zone, cargaison à vider), il retient le plus grand reste qu'il a
//! vu depuis qu'elle a commencé ([`Suivi`]). Comme une supervision qui trace un compteur sans
//! toucher au service : hors du hash d'état et des instantanés ; après une reprise, une barre
//! peut repartir de zéro.

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;

use beta1_common::catalogue::{Colis, Fret};
use beta1_common::geo::Pos;
use beta1_common::protocol::{ActionVue, EtapeNavette, EtatFret, GenreAction, Largage, TICKS_PER_SECOND, ZoneActive};

use crate::aeronefs::entretien::Potentiel;
use crate::aeronefs::heliportage::Heliportage;
use crate::aeronefs::navette::{EtapeRotation, NavetteLargage};
use crate::aeronefs::{Aeronef, Cellule, Emport, MissionFret, OrdreVol, Reservoir, Soute, Vol};
use crate::app::{Phase, Tick};
use crate::catalogue::{Catalogue, IdRessource};
use crate::constructions::RAYON_ZONE;
use crate::corps::Corps;
use crate::fret::Voyage;
use crate::logistique::{Cargaison, Depot, Depots, Traites, conteneurs};
use crate::navires::fret::LiaisonFret;
use crate::navires::soutes::Soutes;
use crate::navires::{Cale, Nage, Navire, OrdreNavire, canon};
use crate::sante::{Blessure, Sante};
use crate::trains::{OrdreTrain, VueTrain};
use crate::unites::combat::Feu;
use crate::unites::depannage::depannage;
use crate::unites::{
    ABord, Eleve, Etape, EtapeAppro, EtapeCorps, EtapeDepannage, EtapeRavitaillement, EtapeTravail, Mobile, Ordre,
    Unite, part_faite,
};
use crate::vehicules::atelier::Reparations;
use crate::vehicules::{Avaries, Carburant};

/// Période du calcul (ticks) : 0,5 s.
pub const PERIODE: u64 = crate::app::fraction(1, 2);
/// Un plein ou un réapprovisionnement se voit encore ce temps après sa dernière hausse (ticks) :
/// les dépôts servent par à-coups.
const TENUE: u64 = 3 * TICKS_PER_SECOND as u64;
/// De même pour un navire, dont les pleins se font toutes les 10 s.
const TENUE_NAVIRE: u64 = crate::app::secondes(25);
/// Une hausse plus petite que cette part de la contenance n'en est pas une.
const HAUSSE: f32 = 0.001;

/// Actions en cours, avec la position de ceux qui les font.
#[derive(Resource, Debug, Clone, Default)]
pub struct ActionsEnCours(pub Arc<Actions>);

/// Contenu de [`ActionsEnCours`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Actions {
    /// Actions des unités, aéronefs, navires et trains, numéros croissants.
    pub unites: Vec<(Pos, ActionVue)>,
    /// Actions des zones et des incinérateurs.
    pub zones: Vec<ZoneActive>,
}

/// Clé d'une zone : une même position a toujours la même.
fn cle_de(p: Pos) -> u64 {
    let tile = beta1_common::rng::hash3(p.tile.ix as u32 as u64, p.tile.iy as u32 as u64, 0);
    tile ^ (u64::from(p.local[0].to_bits()) << 32 | u64::from(p.local[1].to_bits()))
}

/// Plugin des actions en cours.
pub struct ActionsPlugin;

impl Plugin for ActionsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActionsEnCours>()
            .add_systems(FixedUpdate, observer.in_set(Phase::Sortie).in_set(Observation));
    }
}

/// Calcul des actions (phase Sortie) : qui les envoie se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Observation;

/// Part faite (0 à 100) : `reste` à faire sur `total`.
fn part(reste: f32, total: f32) -> u8 {
    if total > 0.0 { ((1.0 - reste / total) * 100.0).clamp(0.0, 100.0) as u8 } else { 0 }
}

/// Mémoire d'une observation à l'autre.
#[derive(Debug, Default)]
struct Suivi {
    /// Plus grand reste vu de l'action (genre, identité) de ce porteur, et dernier tick.
    restes: BTreeMap<(GenreAction, u64), (u64, f32, u64)>,
    /// Dernière contenance vue d'un porteur (genre : carburant ou munitions), et dernière hausse.
    niveaux: BTreeMap<(GenreAction, u32), (f32, Option<u64>)>,
}

impl Suivi {
    /// Avancement d'une action dont on ne connaît que le reste ; `depuis` distingue une action
    /// de la précédente du même porteur `qui`.
    fn avancement(&mut self, t: u64, genre: GenreAction, qui: u64, depuis: u64, reste: f32) -> u8 {
        let e = self.restes.entry((genre, qui)).or_insert((depuis, reste, t));
        if e.0 != depuis || e.2 + 2 * PERIODE < t {
            *e = (depuis, reste, t);
        }
        (e.1, e.2) = (e.1.max(reste), t);
        part(reste, e.1)
    }

    /// Avancement d'un niveau (part de la contenance, 0 à 1) qui monte ; `None` s'il n'a pas
    /// monté depuis `tenue` ticks, ou s'il est plein.
    fn hausse(&mut self, (t, tenue): (u64, u64), genre: GenreAction, numero: u32, niveau: f32) -> Option<u8> {
        let (avant, vue) = self.niveaux.entry((genre, numero)).or_insert((niveau, None));
        if niveau > *avant + HAUSSE {
            *vue = Some(t);
            *avant = niveau;
        } else if niveau < *avant {
            *avant = niveau;
        }
        (vue.is_some_and(|v| v + tenue > t) && niveau < 1.0 - HAUSSE).then(|| part(1.0 - niveau, 1.0))
    }

    /// Avancement d'une mission de feu ordonnée au tick `depuis` : la mise en batterie, de `pose` secondes, puis les
    /// `coups` qui restent.
    fn mission_de_feu(&mut self, t: u64, qui: u64, depuis: u64, coups: u16, pose: f32) -> (GenreAction, u8) {
        let mission = self.avancement(t, GenreAction::MissionDeFeu, qui, depuis, f32::from(coups));
        let reste = pose - t.saturating_sub(depuis) as f32 / TICKS_PER_SECOND as f32;
        if reste > 0.0 {
            (GenreAction::MiseEnBatterie, part(reste, pose))
        } else {
            (GenreAction::MissionDeFeu, mission)
        }
    }

    /// Oublie les actions finies depuis longtemps.
    fn oublier(&mut self, t: u64) {
        self.restes.retain(|_, e| e.2 + crate::app::secondes(10) > t);
    }
}

/// Part d'un plein de fret : la masse, le plateau ou la citerne, le plus rempli des trois.
fn remplissage(catalogue: &Catalogue, f: &Fret, c: &Cargaison) -> u8 {
    let r = |x: f32, max: f32| if max > 0.0 { x / max } else { 0.0 };
    let citerne = c.citerne.map_or(0.0, |x| x.1);
    let p = r(c.masse(catalogue), f.masse).max(r(c.volume(catalogue), f.volume)).max(r(citerne, f.citerne));
    part(1.0 - p, 1.0)
}

/// Part d'un chargement d'une ressource (ordre `Charger`) : ce qui est pris, sur ce qui le sera
/// (la quantité voulue, la place, et ce qu'a le dépôt).
fn chargement(
    catalogue: &Catalogue,
    f: &Fret,
    c: &Cargaison,
    depot: Option<&Depot>,
    (ressource, quantite, depuis): (IdRessource, f32, u64),
) -> u8 {
    let pris = if c.transfert.0 == depuis { c.transfert.1 } else { 0.0 };
    let voulu = if quantite > 0.0 { (quantite - pris).max(0.0) } else { f32::INFINITY };
    let reste = voulu.min(c.place(catalogue, f, ressource)).min(depot.map_or(0.0, |d| d.quantite(ressource)));
    part(reste, pris + reste)
}

/// Travail de l'ordre d'une unité, à cette observation (tick `t`) : son genre et sa part faite.
fn travail<'a>(
    catalogue: &Catalogue,
    suivi: &mut Suivi,
    t: u64,
    u: &Unite,
    ordre: &Ordre,
    fret: Option<(Fret, &Cargaison)>,
    depot: &impl Fn(u32) -> Option<&'a Depot>,
) -> Option<(GenreAction, u8)> {
    use GenreAction::*;
    let qui = u64::from(u.numero);
    match (*ordre, &fret) {
        // Un conteneur qu'il prend ou qu'il pose (D-05) : le temps passé, sur celui qu'il faut.
        (Ordre::Charger { etape: etape @ (Etape::Chargement | Etape::Dechargement), .. }, Some((f, c)))
            if c.geste > 0.0 =>
        {
            let genre = if etape == Etape::Chargement { Chargement } else { Dechargement };
            Some((genre, part(f.levage - c.geste, f.levage)))
        }
        (Ordre::Charger { depot: d, ressource, quantite, etape: Etape::Chargement, depuis, .. }, Some((f, c))) => {
            Some((Chargement, chargement(catalogue, f, c, depot(d), (ressource, quantite, depuis))))
        }
        (Ordre::Charger { ressource, etape: Etape::Dechargement, depuis, vers, .. }, Some((_, c)))
            if !matches!(vers, beta1_common::protocol::Destination::Unite(_)) =>
        {
            // Le compteur du camion cumule chargement et déchargement : on part de ce qu'il a à bord.
            Some((Dechargement, suivi.avancement(t, Dechargement, qui, depuis, c.quantite(ressource))))
        }
        (Ordre::Approvisionner { etape: EtapeAppro::Chargement, .. }, Some((f, c)))
        | (Ordre::Ravitailler { etape: EtapeRavitaillement::Chargement, .. }, Some((f, c))) => {
            Some((Chargement, remplissage(catalogue, f, c)))
        }
        (Ordre::Approvisionner { etape: EtapeAppro::Dechargement, depuis, .. }, Some((_, c)))
        | (Ordre::TraiterCorps { etape: EtapeCorps::Dechargement, depuis, .. }, Some((_, c))) => {
            Some((Dechargement, suivi.avancement(t, Dechargement, qui, depuis, c.masse(catalogue))))
        }
        (Ordre::MissionDeFeu { coups, depuis, .. }, _) => {
            let pose = catalogue
                .unite(u.genre)
                .into_iter()
                .flat_map(|x| &x.armes)
                .find_map(|a| catalogue.arme(a.arme).and_then(|a| a.indirect))
                .map_or(0.0, |i| i.mise_en_batterie);
            Some(suivi.mission_de_feu(t, qui, depuis, coups, pose))
        }
        (
            Ordre::Emballer { depot: d, ressource, quantite, colis, etape: EtapeTravail::Travail, depuis, .. },
            Some((_, c)),
        ) => {
            // Un conteneur qu'il ouvre : la ressource est celle des conteneurs vides.
            if c.geste > 0.0
                && let Some(duree) = depot(d).and_then(|d| conteneurs::duree_ouverture(d, catalogue))
            {
                return Some((Deballage, part(duree - c.geste, duree)));
            }
            let fait = if c.transfert.0 == depuis { c.transfert.1 } else { 0.0 };
            let p = depot(d).map(|d| d.parts(ressource)).unwrap_or_default();
            let (genre, contenu) = match colis {
                Some(Colis::Caisse) => (Emballage, p.vrac),
                Some(Colis::Palette) => (Emballage, p.disponible()),
                Some(Colis::Conteneur) => (Emballage, p.palettes),
                None => (Deballage, p.caisses + p.palettes),
            };
            let reste = if quantite > 0.0 { (quantite - fait).clamp(0.0, contenu) } else { contenu };
            Some((genre, part(reste, fait + reste)))
        }
        (
            Ordre::Transvaser { etape: EtapeTravail::Travail, depuis, .. }
            | Ordre::Decharger { etape: EtapeTravail::Travail, depuis, .. },
            Some((_, c)),
        ) => Some((Dechargement, suivi.avancement(t, Dechargement, qui, depuis, c.masse(catalogue)))),
        (Ordre::Depanner { etape: EtapeDepannage::Attelage, depuis, .. }, _) => {
            let duree = depannage(catalogue, u.genre).map_or(0.0, |d| d.attelage);
            Some((Attelage, part(duree - t.saturating_sub(depuis) as f32 / TICKS_PER_SECOND as f32, duree)))
        }
        (Ordre::RemettreEnRoute { travail: Some((debut, fin)), .. }, _) => {
            Some((RemiseEnRoute, part(fin.saturating_sub(t) as f32, fin.saturating_sub(debut) as f32)))
        }
        _ => None,
    }
}

type VueUnite = (
    &'static Unite,
    &'static Mobile,
    &'static Ordre,
    Option<&'static Cargaison>,
    Option<&'static Carburant>,
    Option<&'static Feu>,
    Option<&'static Sante>,
    Option<&'static Eleve>,
);

type VueAeronef = (
    &'static Aeronef,
    &'static Vol,
    &'static OrdreVol,
    &'static MissionFret,
    (&'static NavetteLargage, &'static Heliportage),
    Option<&'static Cargaison>,
    &'static Reservoir,
    &'static Emport,
    &'static Soute,
    (&'static Potentiel, &'static Cellule),
);

type VueNavire =
    (&'static Navire, &'static Nage, &'static OrdreNavire, &'static Cale, &'static LiaisonFret, &'static Soutes);

/// Un navire ou un train qui charge ou décharge du fret (D-03) : plein, ou vidé ; `masse` : ce qu'il a à bord, et ce
/// qu'il porte au plus (kg).
fn du_fret(
    suivi: &mut Suivi,
    t: u64,
    (numero, voyage): (u32, Option<&Voyage>),
    (masse, pleine): (f32, f32),
) -> Option<(GenreAction, u8)> {
    let v = voyage.filter(|v| v.etat == EtatFret::AuPort)?;
    if v.decharge {
        let part = suivi.avancement(t, GenreAction::Dechargement, u64::from(numero), 0, masse);
        return Some((GenreAction::Dechargement, part));
    }
    Some((GenreAction::Chargement, part(pleine - masse, pleine)))
}

/// Action d'un navire à flot : mission de feu, étape d'une navette, fret, plein. `a_bord` : unités à son bord.
fn d_un_navire(
    catalogue: &Catalogue,
    suivi: &mut Suivi,
    t: u64,
    (n, nage, ordre, cale, fret, soutes): (&Navire, &Nage, &OrdreNavire, &Cale, &LiaisonFret, &Soutes),
    a_bord: u32,
) -> Option<(GenreAction, u8)> {
    use GenreAction::*;
    let qui = u64::from(n.numero);
    let ty = catalogue.navire(n.genre)?;
    // Relevé à chaque fois, même si une autre action passe devant.
    let plein = ty
        .propulsion
        .and_then(|p| suivi.hausse((t, TENUE_NAVIRE), Carburant, n.numero, soutes.carburant as f32 / p.reservoir));
    let ordre = match ordre {
        OrdreNavire::Feu(m) => {
            let pose =
                canon::arme(catalogue, n.genre).and_then(|(_, a)| a.indirect).map_or(0.0, |i| i.mise_en_batterie);
            Some(suivi.mission_de_feu(t, qui, m.depuis, m.coups, pose))
        }
        // Celui qui rembarque y laisse ce qu'il porte ; vide, il attend.
        OrdreNavire::Navette(x)
            if x.etape == EtapeNavette::AuNavire && (!x.retour || a_bord > 0 || !cale.stock.est_vide()) =>
        {
            let fait = t.saturating_sub(x.depuis) as f32 / TICKS_PER_SECOND as f32;
            let genre = if x.retour { Dechargement } else { Chargement };
            Some((genre, part(ty.chargement - fait, ty.chargement)))
        }
        OrdreNavire::Navette(x) if x.etape == EtapeNavette::ATerre && nage.echoue && x.depot.is_some() => {
            let fait = t.saturating_sub(x.depuis) as f32 / TICKS_PER_SECOND as f32;
            Some((Chargement, part(ty.chargement - fait, ty.chargement)))
        }
        OrdreNavire::Navette(x) if x.etape == EtapeNavette::ATerre && nage.echoue && !x.retour => {
            // Une tonne de stocks compte pour une unité.
            let reste = a_bord as f32 + cale.masse(catalogue) / 1000.0;
            Some((Dechargement, suivi.avancement(t, Dechargement, qui, x.depuis, reste)))
        }
        OrdreNavire::MettreATerre { depuis } => {
            Some((Dechargement, suivi.avancement(t, Dechargement, qui, *depuis, a_bord as f32)))
        }
        _ => None,
    };
    let masses = (cale.masse(catalogue), ty.charge);
    ordre.or_else(|| du_fret(suivi, t, (n.numero, fret.0.as_ref()), masses)).or(plein.map(|p| (Carburant, p)))
}

/// Action d'un train : ceux qu'il laisse en gare, son fret. `a_bord` : unités à son bord.
fn d_un_train(
    catalogue: &Catalogue,
    suivi: &mut Suivi,
    t: u64,
    (n, r, ordre, wagons, _): <VueTrain as bevy::ecs::query::QueryData>::Item<'_, '_>,
    a_bord: u32,
) -> Option<(GenreAction, u8)> {
    if let OrdreTrain::Debarquer { depuis } = *ordre {
        let genre = GenreAction::Dechargement;
        let part = |s: &mut Suivi| s.avancement(t, genre, u64::from(n.numero), depuis, a_bord as f32);
        return (r.vitesse == 0.0).then(|| (genre, part(suivi)));
    }
    let masses = (wagons.stock.masse(catalogue), catalogue.train(n.genre)?.charge);
    du_fret(suivi, t, (n.numero, wagons.voyage.as_ref()), masses)
}

/// Ce qu'un avion a encore à larguer : la masse de sa cargaison, ou ses passagers à pied.
fn a_larguer(o: &OrdreVol, cargaison: Option<f32>, soute: &Soute) -> Option<f32> {
    match o {
        OrdreVol::Larguer { quoi: Largage::Fret, .. } => cargaison,
        OrdreVol::Larguer { quoi: Largage::Passagers, .. } => Some(soute.a_pied.len() as f32),
        _ => None,
    }
}

/// Action d'un aéronef : étape d'une mission de fret, d'une navette ou d'un héliportage, largage, plein, munitions,
/// réparation, entretien.
fn d_un_aeronef<'d>(
    catalogue: &Catalogue,
    suivi: &mut Suivi,
    t: u64,
    x: <VueAeronef as bevy::ecs::query::QueryData>::Item<'_, '_>,
    depot: &impl Fn(u32) -> Option<&'d Depot>,
) -> Option<(GenreAction, u8)> {
    use GenreAction::*;
    let (a, _, ordre, mission, (navette, heliportage), cargaison, reservoir, emport, soute, (potentiel, cellule)) = x;
    let ty = catalogue.aeronef(a.genre)?;
    let fret = ty.fret.zip(cargaison);
    let qui = u64::from(a.numero);
    let mission = mission.0.zip(fret).and_then(|(m, (f, c))| match (m.etape, m.prise) {
        (Etape::Chargement, Some(p)) => {
            Some((Chargement, chargement(catalogue, &f, c, depot(p.depot), (p.ressource, p.quantite, m.depuis))))
        }
        (Etape::Dechargement, prise) => {
            let reste = prise.map_or_else(|| c.masse(catalogue), |p| c.quantite(p.ressource));
            Some((Dechargement, suivi.avancement(t, Dechargement, qui, m.depuis, reste)))
        }
        _ => None,
    });
    let rotation = navette
        .0
        .as_ref()
        .filter(|r| r.etape == EtapeRotation::Chargement)
        .zip(fret)
        .map(|(_, (f, c))| (Chargement, remplissage(catalogue, &f, c)));
    // Héliportage : le temps d'un embarquement sur le pont.
    let embarquement = heliportage.0.filter(|r| !r.retour && r.etape == EtapeNavette::AuNavire).zip(ty.heliportage);
    let embarquement = embarquement.map(|(r, h)| {
        let fait = t.saturating_sub(r.depuis) as f32 / TICKS_PER_SECOND as f32;
        (Chargement, part(h.chargement - fait, h.chargement))
    });
    // Largage : dès la première plateforme ou le premier parachutiste sortis.
    let largage = a_larguer(ordre, cargaison.map(|c| c.masse(catalogue)), soute).and_then(|q| {
        let p = suivi.avancement(t, Largage, qui, 0, q);
        (p > 0).then_some((Largage, p))
    });
    let plein = if ty.reservoir > 0.0 { reservoir.0 / ty.reservoir } else { 1.0 };
    let plein = suivi.hausse((t, TENUE), Carburant, a.numero, plein);
    let bombes = ty.emport(emport.chargement).map(|x| f32::from(emport.nombre) / f32::from(x.1.max(1)));
    let bombes = bombes.and_then(|n| suivi.hausse((t, TENUE), Munitions, a.numero, n));
    let niveaux = plein.map(|p| (Carburant, p)).or(bombes.map(|p| (Munitions, p)));
    let entretien = ty.entretien.as_ref().and_then(|e| potentiel.en_entretien(e));
    let entretien = entretien.map(|p| (Reparation, part(1.0 - p, 1.0)));
    let reste = cellule.0.en_reparation().then(|| f32::from(cellule.0.perte()));
    let reparation = reste.map(|r| (Reparation, part(r, f32::from(u8::MAX))));
    mission.or(rotation).or(embarquement).or(largage).or(niveaux).or(reparation).or(entretien)
}

/// Relève les actions en cours, deux fois par seconde.
#[allow(clippy::too_many_arguments)]
fn observer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    corps: Res<Corps>,
    (reparations, avaries): (Res<Reparations>, Res<Avaries>),
    unites: Query<VueUnite>,
    aeronefs: Query<VueAeronef>,
    (navires, trains): (Query<VueNavire>, Query<VueTrain>),
    a_bord: Query<&ABord>,
    depots: Depots,
    mut suivi: Local<Suivi>,
    mut vues: ResMut<ActionsEnCours>,
) {
    let t = tick.0;
    if !t.is_multiple_of(PERIODE) {
        return;
    }
    let depot = |n: u32| depots.de(n);
    let mut actions: Vec<(Pos, ActionVue)> = Vec::new();
    let mut zones: BTreeMap<u64, Pos> = BTreeMap::new();

    for (u, m, ordre, cargaison, carburant, feu, sante, eleve) in &unites {
        use GenreAction::*;
        let ty = catalogue.unite(u.genre);
        let vehicule = ty.and_then(|x| x.vehicule.as_ref());
        let fret = vehicule.and_then(|v| v.fret).zip(cargaison);
        let travail = travail(&catalogue, &mut suivi, t, u, ordre, fret, &depot);
        if let Ordre::Decontaminer { zone, .. } = *ordre {
            zones.insert(cle_de(zone), zone);
        }
        // Les niveaux sont relevés à chaque fois, même si une autre action passe devant.
        let plein = vehicule.zip(carburant).and_then(|(v, c)| {
            suivi.hausse((t, TENUE), Carburant, u.numero, if v.reservoir > 0.0 { c.litres / v.reservoir } else { 1.0 })
        });
        // Munitions : des véhicules seuls, pas une barre par fantassin.
        let munitions = vehicule.and(feu).zip(ty).and_then(|(f, x)| {
            let dotation: u32 = x.armes.iter().map(|a| a.total()).sum();
            (dotation > 0).then(|| f.munitions() as f32 / dotation as f32)
        });
        let munitions = munitions.and_then(|n| suivi.hausse((t, TENUE), Munitions, u.numero, n));
        let soins = match sante.map(|s| s.blessure) {
            Some(Blessure::Operee { fin, .. }) => {
                let duree = catalogue.sante().map_or(0.0, |r| r.duree_chirurgie);
                Some((Soins, part(fin.saturating_sub(t) as f32 / TICKS_PER_SECOND as f32, duree)))
            }
            _ => None,
        };
        let repare = reparations.part(u.numero, avaries.perte(u.numero)).map(|p| (Reparation, part(1.0 - p, 1.0)));
        let niveaux = plein.map(|p| (Carburant, p)).or(munitions.map(|p| (Munitions, p)));
        let instruction = part_faite(&catalogue, ordre, eleve).map(|p| (Instruction, part(1.0 - p, 1.0)));
        let action = travail.or(instruction).or(soins).or(repare).or(niveaux);
        if let Some((genre, part)) = action {
            actions.push((m.pos, ActionVue { numero: u.numero, genre, part }));
        }
    }

    for x in &aeronefs {
        let (a, vol, ..) = x;
        if let Some((genre, part)) = d_un_aeronef(&catalogue, &mut suivi, t, x, &depot) {
            actions.push((vol.pos, ActionVue { numero: a.numero, genre, part }));
        }
    }

    // Ce que les navires et les trains ont à bord n'est compté que si l'un d'eux débarque.
    let mut bords: BTreeMap<u32, u32> = BTreeMap::new();
    if navires.iter().any(|(_, _, o, ..)| matches!(o, OrdreNavire::Navette(_) | OrdreNavire::MettreATerre { .. }))
        || trains.iter().any(|(_, _, o, ..)| matches!(o, OrdreTrain::Debarquer { .. }))
    {
        for b in &a_bord {
            *bords.entry(b.vehicule).or_insert(0) += 1;
        }
    }
    for navire in &navires {
        let (n, nage, ..) = navire;
        let a_bord = bords.get(&n.numero).copied().unwrap_or(0);
        if let Some((genre, part)) = d_un_navire(&catalogue, &mut suivi, t, navire, a_bord) {
            actions.push((nage.pos, ActionVue { numero: n.numero, genre, part }));
        }
    }
    for train in &trains {
        let (n, r, ..) = train;
        let a_bord = bords.get(&n.numero).copied().unwrap_or(0);
        if let Some((genre, part)) = d_un_train(&catalogue, &mut suivi, t, train, a_bord) {
            actions.push((r.milieu, ActionVue { numero: n.numero, genre, part }));
        }
    }
    actions.sort_unstable_by_key(|(_, a)| a.numero);

    // Zones décontaminées : les corps qui y restent à ramasser ; incinérateurs et fosses en marche.
    let mut lieux: Vec<ZoneActive> = Vec::new();
    for (cle, pos) in zones {
        let reste: u32 = corps.autour(pos, RAYON_ZONE).map(|(_, n)| u32::from(n)).sum();
        if reste > 0 {
            let part = suivi.avancement(t, GenreAction::Decontamination, cle, 0, reste as f32);
            lieux.push(ZoneActive { pos, genre: GenreAction::Decontamination, part });
        }
    }
    let mut sites: Vec<(u32, Pos, Traites)> =
        depots.ouverts().filter_map(|d| d.traites.filter(|x| x.progres > 0.0).map(|x| (d.numero, d.pos, x))).collect();
    sites.sort_unstable_by_key(|x| x.0);
    lieux.extend(sites.into_iter().map(|(_, pos, x)| ZoneActive {
        pos,
        genre: if x.capacite.is_some() { GenreAction::Inhumation } else { GenreAction::Incineration },
        part: part(1.0 - x.progres, 1.0),
    }));
    suivi.oublier(t);
    let nouvelles = Actions { unites: actions, zones: lieux };
    if *vues.0 != nouvelles {
        vues.0 = Arc::new(nouvelles);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avancement_depuis_le_plus_grand_reste() {
        let mut s = Suivi::default();
        let mut voir = |t, depuis, reste| s.avancement(t, GenreAction::MissionDeFeu, 7, depuis, reste);
        assert_eq!(voir(10, 3, 8.0), 0);
        assert_eq!(voir(20, 3, 6.0), 25);
        assert_eq!(voir(30, 3, 2.0), 75);
        // Des corps tombent dans la zone : le reste remonte, la barre recule sans passer sous zéro.
        assert_eq!(voir(40, 3, 10.0), 0);
        assert_eq!(voir(50, 3, 5.0), 50);
        // Un autre ordre, ou le même après une longue absence : on repart de zéro.
        assert_eq!(voir(60, 9, 5.0), 0);
        assert_eq!(voir(600, 9, 4.0), 0);
    }

    #[test]
    fn un_plein_se_voit_tant_qu_il_monte() {
        let mut s = Suivi::default();
        let mut voir = |t, niveau| s.hausse((t, TENUE), GenreAction::Carburant, 7, niveau);
        assert_eq!(voir(10, 0.5), None, "jamais monté");
        assert_eq!(voir(20, 0.4), None, "il roule");
        assert_eq!(voir(30, 0.6), Some(60));
        // Entre deux livraisons, la barre tient ; puis elle s'efface.
        assert_eq!(voir(40, 0.6), Some(60));
        assert_eq!(voir(30 + TENUE, 0.6), None);
        assert_eq!(voir(200, 1.0), None, "plein");
    }
}
