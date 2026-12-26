//! **Réflexe de ravitaillement** (D-02) : une unité qui tient sa place, au calme, à court de munitions ou de carburant,
//! va seule se refaire au dépôt ouvert le plus proche qui a ce qui lui manque, puis revient à sa place
//! ([`Ordre::SeRavitailler`]). La distance où elle va est au catalogue, par type d'unité.
//!
//! - **La place reste tenue** : la moitié du groupe au moins y reste, son chef part le dernier ; qui garde un lieu ne le
//!   quitte pas.
//! - **On ne va pas chercher ce qui vient** : un groupe qu'un camion ravitaille, ou à qui l'on livre, attend.
//! - Tout ordre l'annule. Partie pour rien (aucun chemin, un dépôt vidé entre-temps), elle revient, et n'y retourne pas
//!   avant [`REPIT`].

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::Destination;

use super::combat::Feu;
use super::trajet::Trajet;
use super::{
    Attelages, AuSol, Mobile, Mordue, Motorises, Ordre, SansConducteur, Unite, en_place, flammes, garnisons,
    traitement, trajet_fini,
};
use crate::app::{Phase, Tick, secondes};
use crate::catalogue::{Catalogue, IdRessource, IdUnite};
use crate::etat::Inscrire;
use crate::lieux::Lieux;
use crate::logistique::{Cargaison, Depot, Depots, RAYON_MOBILE};
use crate::sante::Sante;
use crate::vehicules::{Avaries, Carburant, a_l_arret};

/// Période du réflexe (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Un groupe regarde ce qui lui manque une fois par tour de tant de périodes, chacun à la sienne.
const TOUR: u64 = 60;
/// Au calme : ni tir ni morsure dans le groupe depuis ce temps (ticks), 1 min.
const CALME: u64 = secondes(60);
/// Partie pour rien, une unité n'y retourne pas avant ce temps (ticks), 10 min.
const REPIT: u64 = secondes(600);
/// Places autour du centre d'un dépôt, et leur distance au plus (m).
const PLACES: u32 = 8;
const CERCLE: f32 = 6.0;

/// Unités revenues sans ce qui leur manquait, et le tick où elles pourront y retourner.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Bredouilles(BTreeMap<u32, u64>);

crate::etat::format::sauver_newtype!(Bredouilles);

pub(super) fn brancher(app: &mut App) {
    app.inscrire_ressource::<Bredouilles>("unites.bredouilles").init_resource::<Bredouilles>().add_systems(
        FixedUpdate,
        (revenir, partir).chain().in_set(Phase::Decision).after(flammes::fuir).before(traitement::traiter),
    );
}

/// Ce qui manque à une unité du type `genre` : pour partir (`a_court`), les munitions de ses armes et le carburant sous
/// leurs seuils d'alerte ; une fois au dépôt, tout ce qui n'est pas plein. L'eau d'une lance vient de son engin.
fn manques(
    catalogue: &Catalogue,
    genre: IdUnite,
    (feu, carburant): (Option<&Feu>, Option<&Carburant>),
    a_court: bool,
) -> Vec<IdRessource> {
    let Some(t) = catalogue.unite(genre) else { return Vec::new() };
    let bas = |reste: f32, plein: f32, seuil: f32| reste < if a_court { seuil * plein } else { plein };
    let mut v = Vec::new();
    for (d, e) in feu.into_iter().flat_map(|f| t.armes.iter().zip(&f.armes)) {
        let Some(a) = catalogue.arme(d.arme).filter(|a| !a.lance()) else { continue };
        if bas(e.restant() as f32, d.total() as f32, t.seuil_alerte) {
            let munitions = a.munitions.iter().zip(&d.coups).zip(&e.munitions);
            v.extend(munitions.filter(|((_, plein), porte)| porte < plein).map(|((m, _), _)| m.ressource));
        }
    }
    if let (Some(c), Some(m)) = (carburant, &t.vehicule)
        && bas(c.litres, m.reservoir, m.seuil_alerte)
    {
        v.extend(std::iter::once(m.carburant).chain(m.secours));
    }
    v
}

/// Le dépôt a l'une de ces ressources.
fn sert(d: &Depot, manques: &[IdRessource]) -> bool {
    manques.iter().any(|&r| d.disponible(r) > 0.0)
}

/// Ce que l'on lit et écrit d'une unité au sol.
type Etats = (
    &'static Unite,
    &'static Mobile,
    &'static Trajet,
    &'static mut Ordre,
    (Option<&'static Feu>, Option<&'static Carburant>),
    Option<&'static Sante>,
    Option<&'static Mordue>,
);

/// Une fois par seconde, celles qui sont au dépôt et ont tout refait, ou n'y trouveront plus rien, reviennent à leur
/// place.
fn revenir(
    (tick, catalogue, depots): (Res<Tick>, Res<Catalogue>, Depots),
    mut unites: Query<Etats, AuSol>,
    mut bredouilles: ResMut<Bredouilles>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    if bredouilles.0.values().any(|t| *t <= tick.0) {
        bredouilles.0.retain(|_, t| *t > tick.0);
    }
    for (u, m, trajet, mut ordre, porte, ..) in &mut unites {
        let Ordre::SeRavitailler { depot, but, place } = *ordre else { continue };
        let reste = manques(&catalogue, u.genre, porte, false);
        let sien = depots.ouverts().find(|d| d.numero == depot && sert(d, &reste));
        // En route, ou à portée du dépôt, où elle se sert.
        let occupee = |d: &Depot| !trajet_fini(trajet, but) || (!trajet.echec && m.pos.distance(d.pos) <= d.rayon);
        if sien.is_some_and(occupee) {
            continue;
        }
        let bredouille = !manques(&catalogue, u.genre, porte, true).is_empty();
        if bredouille {
            bredouilles.0.insert(u.numero, tick.0 + REPIT);
        }
        info!(numero = u.numero, "unité : revient du dépôt {depot}{}", if bredouille { ", bredouille" } else { "" });
        *ordre = Ordre::Rejoindre { but: place };
    }
}

/// Ce qui empêche une unité de partir.
#[derive(SystemParam)]
struct Empechements<'w> {
    avaries: Res<'w, Avaries>,
    attelages: Res<'w, Attelages>,
    sans_conducteur: Res<'w, SansConducteur>,
    motorises: Res<'w, Motorises>,
    lieux: Res<'w, Lieux>,
}

impl Empechements<'_> {
    /// Elle est en état de tenir sa place, ou de la quitter.
    fn valide(&self, u: &Unite, carburant: Option<&Carburant>, sante: Option<&Sante>, mordue: bool) -> bool {
        let roule = !carburant.is_some_and(|c| c.immobile())
            && !self.avaries.immobilise(u.numero)
            && !self.sans_conducteur.0.contains(&u.numero);
        roule && !mordue && sante.is_none_or(|s| s.debandade.is_none() && !s.inapte())
    }

    /// Quelque chose la retient où elle est : le lieu qu'elle garde, un attelage, des passagers.
    fn retenue(&self, catalogue: &Catalogue, u: &Unite, p: Pos, sante: Option<&Sante>) -> bool {
        self.motorises.attend(u.numero)
            || self.attelages.0.contains_key(&u.numero)
            || self.attelages.est_remorquee(u.numero)
            || garnisons::gardes((catalogue, &self.lieux), u, p, sante).next().is_some()
    }
}

/// Une unité à court.
struct ACourt {
    rang: u16,
    numero: u32,
    pos: Pos,
    /// Où elle reviendra.
    place: Pos,
    /// Jusqu'où elle va (m).
    portee: f32,
    manques: Vec<IdRessource>,
}

/// Un groupe dont c'est le tour.
#[derive(Default)]
struct Groupe {
    /// Membres valides, où qu'ils soient.
    effectif: usize,
    /// Ceux d'entre eux qui sont à leur place.
    presents: usize,
    /// Il s'est battu il y a peu, ou on lui apporte ce qui lui manque.
    reste: bool,
    a_court: Vec<ACourt>,
}

/// Une fois par tour, chaque groupe au calme envoie au dépôt ceux des siens qui sont à court, la moitié au plus à la fois.
fn partir(
    (tick, catalogue, depots): (Res<Tick>, Res<Catalogue>, Depots),
    empechements: Empechements,
    camions: Query<(&Unite, &Mobile, &Cargaison)>,
    mut unites: Query<Etats, AuSol>,
    bredouilles: Res<Bredouilles>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let tour = tick.0 / PERIODE % TOUR;
    let mut groupes: BTreeMap<u32, Groupe> = BTreeMap::new();
    let (mut suivis, mut livrees) = (BTreeSet::new(), BTreeSet::new());
    for (u, m, trajet, ordre, porte, sante, mordue) in &unites {
        match *ordre {
            Ordre::Ravitailler { groupe, .. } => {
                suivis.insert(groupe);
            }
            Ordre::Charger { vers: Destination::Unite(n), .. } => {
                livrees.insert(n);
            }
            _ => {}
        }
        if u64::from(u.formation) % TOUR != tour {
            continue;
        }
        let g = groupes.entry(u.formation).or_default();
        g.reste |= porte.0.is_some_and(|f| f.total() > 0 && f.dernier() + CALME > tick.0) || mordue.is_some();
        if !empechements.valide(u, porte.1, sante, mordue.is_some()) {
            continue;
        }
        g.effectif += 1;
        if !en_place(ordre, trajet) {
            continue;
        }
        g.presents += 1;
        let portee = catalogue.unite(u.genre).map_or(0.0, |t| t.ravitaillement);
        if portee <= 0.0 || bredouilles.0.contains_key(&u.numero) {
            continue;
        }
        let manques = manques(&catalogue, u.genre, porte, true);
        if manques.is_empty() || empechements.retenue(&catalogue, u, m.pos, sante) {
            continue;
        }
        // Sans chemin vers là où on l'a envoyée, sa place est où elle est.
        let place = ordre.but().filter(|_| !trajet.echec).unwrap_or(m.pos);
        g.a_court.push(ACourt { rang: u.rang, numero: u.numero, pos: m.pos, place, portee, manques });
    }
    groupes.retain(|n, g| !g.reste && !suivis.contains(n) && !g.a_court.is_empty());
    let mut ordres: BTreeMap<u32, Ordre> = BTreeMap::new();
    for g in groupes.values_mut().filter(|g| !g.a_court.iter().any(|x| livrees.contains(&x.numero))) {
        // La moitié reste à sa place ; une unité seule n'a personne pour la garder.
        let restent = if g.effectif == 1 { 0 } else { g.effectif.div_ceil(2) };
        let places = g.presents.saturating_sub(restent);
        g.a_court.sort_unstable_by_key(|x| (Reverse(x.rang), x.numero));
        let partent = g.a_court.iter().filter_map(|x| Some((x.numero, vers_un_depot(x, &depots, &camions)?)));
        ordres.extend(partent.take(places));
    }
    if ordres.is_empty() {
        return;
    }
    for (u, _, _, mut ordre, ..) in &mut unites {
        if let Some(&x) = ordres.get(&u.numero) {
            *ordre = x;
        }
    }
}

/// L'ordre d'aller au dépôt ouvert le plus proche qui a ce qui manque à `x` ; `None` : aucun à sa portée, ou elle se
/// refait déjà là où elle est.
fn vers_un_depot(x: &ACourt, depots: &Depots, camions: &Query<(&Unite, &Mobile, &Cargaison)>) -> Option<Ordre> {
    let camion = camions.iter().any(|(u, m, c)| {
        let porte = || x.manques.iter().any(|&r| c.disponible(r) > 0.0);
        u.numero != x.numero && m.pos.distance(x.pos) <= RAYON_MOBILE && a_l_arret(m) && porte()
    });
    let ouverts = depots.ouverts().filter(|d| d.navire.is_none() && d.traites.is_none() && sert(d, &x.manques));
    let (distance, d) = ouverts
        .map(|d| (d.pos.distance(x.pos), d))
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.numero.cmp(&b.1.numero)))
        .filter(|_| !camion)?;
    if distance <= d.rayon || distance > x.portee {
        return None;
    }
    let angle = std::f32::consts::TAU * (x.numero % PLACES) as f32 / PLACES as f32;
    let r = (d.rayon / 2.0).min(CERCLE);
    let but = d.pos.offset([r * angle.cos(), r * angle.sin()]).normalized();
    info!(numero = x.numero, "unité : à court, va au dépôt {} à {distance:.0} m", d.numero);
    Some(Ordre::SeRavitailler { depot: d.numero, but, place: x.place })
}
