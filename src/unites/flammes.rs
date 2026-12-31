//! **Les humains face au feu** (A-06, A-18, D-02).
//!
//! - **Réflexe de fuite** : une unité qui tient sa place s'écarte d'un feu trop proche (`distance_feu`,
//!   au catalogue) vers la place la plus proche où rien ne peut plus brûler (terre nue, route, sol déjà
//!   brûlé), sinon là où le feu est encore loin, sans traverser les flammes. Rien à portée : elle est
//!   **cernée**, et une alerte le dit. Celle qui a une lance et de l'eau tient tête ([`super::lances`]) :
//!   elle ne s'écarte que des flammes qui la touchent presque.
//! - **Évacuation** : les occupants d'un bâtiment en feu en sortent. Ceux qui y sont encore quand il est
//!   perdu ([`BatimentPerdu`]) meurent ; s'il s'effondre, ceux qui sont dehors contre ses murs peuvent
//!   être blessés.
//! - **Halte** : une unité en marche s'arrête devant les flammes, avec une alerte, et repart quand elles
//!   sont passées ; si elles viennent à elle, elle s'en écarte comme les autres.
//! - **Brûlures** : une personne à pied dans une case en feu est brûlée d'un moment à l'autre ; un blessé
//!   grave qui y reste meurt. Un véhicule protège ceux qu'il porte.
//! - **Fumée** : sous le vent d'un incendie, qui respire à pied une fumée trop épaisse ([`Voiles`]) s'y
//!   intoxique d'un moment à l'autre : une blessure légère ; un pompier a son appareil respiratoire. Une
//!   alerte le dit ; à lui d'en sortir, sur ordre.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::rng::{hash3, uniform};

use super::refuge::{self, Autour, Groupes, Menacee, Tenue};
use super::trajet::Trajet;
use super::{Dedans, Feu, Intention, Mobile, Ordre, Unite, croisement, lances, maree, traitement};
use crate::app::{Phase, ScenarioEnCours, Tick, a_son_tour, secondes};
use crate::batiments::{self, BatimentPerdu, Degats, FeuDesBatiments, FeuxBatiments};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::horaire;
use crate::incendies::fumee::Voiles;
use crate::incendies::{AUCUN, Incendies, Propagation, table_combustibles};
use crate::sante::{Blesse, Blessure, Deces, Sante};
use crate::tiles::TileActive;
use crate::tiles::terrain::{Terrain, a_pied, case};

/// Période du réflexe (ticks) : 5 s, où le feu le plus vif avance de quelques mètres.
const PERIODE: u64 = secondes(5);
/// Période des brûlures et du relevé des unités arrêtées (ticks) : 1 s.
const PERIODE_BRULURES: u64 = secondes(1);
/// Période de la fumée respirée (ticks) : 10 s, où un voile se refait.
const PERIODE_FUMEE: u64 = secondes(10);
/// Rayon de la recherche d'une place à l'abri du feu (m).
const RAYON: f32 = 200.0;
/// Pas du regard sur une ligne droite (m) : une case.
const REGARD: f32 = 2.0;
/// Distance des flammes où une unité en marche s'arrête (m), en plus de sa demi-longueur.
const HALTE: f32 = 4.0;
/// Une unité arrêtée devant les flammes s'en écarte quand elles sont à moins que cela (m) : la case
/// d'à côté.
const RECUL: f32 = 3.0;
/// Distance des flammes que tient une unité qui les arrose (m).
const TETE: f32 = 8.0;
/// Tirages : brûlure, sa gravité, blessure par un effondrement, sa gravité, fumée.
const TIRAGES: [u64; 5] = [0x6665_7501, 0x6665_7502, 0x6665_7503, 0x6665_7504, 0x6665_7505];

/// Unités que le feu a surprises, par numéro.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Flammes {
    /// Le feu approche, et rien à l'abri n'est à leur portée.
    pub cernees: BTreeSet<u32>,
    /// Personnes dans une case en feu.
    pub prises: BTreeSet<u32>,
    /// En marche, arrêtées devant les flammes.
    pub arretees: BTreeSet<u32>,
    /// Personnes à pied dans une fumée trop épaisse.
    pub enfumees: BTreeSet<u32>,
}

impl Flammes {
    /// L'unité `numero` est cernée, prise dans les flammes, ou arrêtée devant.
    pub fn touchent(&self, numero: u32) -> bool {
        [&self.cernees, &self.prises, &self.arretees].iter().any(|x| x.contains(&numero))
    }
}

crate::etat::format::sauver_struct!(Flammes { cernees, prises, arretees, enfumees });

pub(super) fn brancher(app: &mut App) {
    app.inscrire_ressource::<Flammes>("unites.flammes")
        .init_resource::<Flammes>()
        .add_systems(FixedUpdate, fuir.in_set(Phase::Decision).after(maree::fuir).before(traitement::traiter))
        .add_systems(
            FixedUpdate,
            faire_halte.in_set(Phase::Decision).after(croisement::regler).before(crate::aeronefs::Pilotage),
        )
        .add_systems(
            FixedUpdate,
            (ensevelir, bruler, enfumer).chain().in_set(Phase::Combat).after(FeuDesBatiments).after(Propagation),
        );
}

/// Ce qui brûle et ce qui peut brûler, autour des unités.
struct Foyers<'a> {
    incendies: &'a Incendies,
    batiments: (&'a FeuxBatiments, &'a Degats),
    terrains: BTreeMap<TileId, &'a Terrain>,
    /// Combustible de chaque classe de végétation.
    combustibles: [u8; 16],
}

impl Foyers<'_> {
    /// Un feu, de végétation, d'objet ou de bâtiment, à moins de `d` m de `p`.
    fn proche(&self, p: Pos, d: f32) -> bool {
        self.incendies.proche(p, d) || batiments::feu_proche(self.batiments.0, self.batiments.1, p, d)
    }

    /// On marche en `p`.
    fn praticable(&self, p: Pos) -> bool {
        let x = self.terrains.get(&p.tile).zip(case(p.local)).and_then(|(t, k)| t.passage.get(k));
        x.is_some_and(|x| a_pied(*x))
    }

    /// Le sol de `p` peut encore brûler.
    fn combustible(&self, p: Pos) -> bool {
        let Some((t, k)) = self.terrains.get(&p.tile).zip(case(p.local)) else { return false };
        let classe = t.occupation.get(k).and_then(|&o| self.combustibles.get(usize::from(o & 15)));
        classe.is_some_and(|c| *c != AUCUN) && self.incendies.tuile(p.tile).is_none_or(|f| !f.brulee(k as u32))
    }

    /// Le bâtiment où l'unité est, ou veut entrer, brûle ou est perdu.
    fn inhabitable(&self, tile: TileId, batiment: u64) -> bool {
        !batiments::habitable(self.batiments.0, self.batiments.1, tile, batiment)
    }

    /// La ligne droite de `de` à `a` traverse des flammes, celles où est `de` à part.
    fn en_travers(&self, de: Pos, a: Pos) -> bool {
        let v = de.vector_to(a);
        let n = (v[0].hypot(v[1]) / REGARD).ceil().max(1.0) as u32;
        let en = |k: u32| de.offset([v[0] * k as f32 / n as f32, v[1] * k as f32 / n as f32]);
        (0..=n).map(en).map(|p| self.incendies.brule(p)).skip_while(|b| *b).any(|b| b)
    }
}

/// Ce que le réflexe lit et écrit d'une unité.
type Etats = (
    Entity,
    &'static Unite,
    &'static Mobile,
    &'static Trajet,
    &'static mut Ordre,
    Option<&'static Sante>,
    Option<&'static Dedans>,
    Option<&'static Feu>,
);

/// Les unités que le feu menace : celles qui tiennent une place à moins de `distance` m d'un feu, les
/// occupants d'un bâtiment en feu, celles des `arretees` que les flammes rejoignent. Celles qui
/// voulaient entrer dans un bâtiment en feu ou perdu tiennent là où elles sont.
fn menacees(
    (catalogue, foyers): (&Catalogue, &Foyers),
    distance: f32,
    arretees: &BTreeSet<u32>,
    unites: &mut Query<Etats>,
) -> Groupes {
    let mut groupes = Groupes::new();
    for (_, u, m, trajet, mut ordre, sante, dedans, feu) in unites {
        let arrose = feu.is_some_and(|f| lances::a_de_l_eau(catalogue, u.genre, f));
        let distance = if arrose { distance.min(TETE) } else { distance };
        let sans_chemin = match dedans {
            Some(d) if foyers.inhabitable(d.tile, d.batiment) => None,
            Some(_) => continue,
            None => {
                if let Ordre::Entrer { tile, batiment, .. } = *ordre
                    && foyers.inhabitable(tile, batiment)
                {
                    *ordre = Ordre::Tenir;
                }
                match Tenue::de(&ordre, trajet, sante) {
                    Some(tenue) if foyers.proche(m.pos, distance) => tenue.sans_chemin,
                    None if arretees.contains(&u.numero) && foyers.proche(m.pos, RECUL) => None,
                    _ => continue,
                }
            }
        };
        let x = Menacee { pos: m.pos, genre: u.genre, sans_chemin };
        groupes.entry(u.formation).or_default().insert(u.numero, x);
    }
    groupes
}

/// Réflexe de fuite, toutes les 5 s : les unités menacées vont là où rien ne peut plus brûler, sinon là
/// où le feu est deux fois plus loin, chacune à sa place autour de celle qu'on trouve depuis la première
/// de son groupe. Les occupants d'un bâtiment en feu en sortent, même cernés.
pub(super) fn fuir(
    (tick, catalogue, incendies): (Res<Tick>, Res<Catalogue>, Res<Incendies>),
    (feux, degats): (Res<FeuxBatiments>, Res<Degats>),
    terrains: Query<&TileActive>,
    mut unites: Query<Etats>,
    mut flammes: ResMut<Flammes>,
    mut commands: Commands,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::FUITE) {
        return;
    }
    let distance = catalogue.sante().map_or(0.0, |r| r.distance_feu);
    let mut cernees = BTreeSet::new();
    let mut places: BTreeMap<u32, Pos> = BTreeMap::new();
    if distance > 0.0 && (!degats.tiles.is_empty() || !incendies.aucun()) {
        let foyers = Foyers {
            incendies: &incendies,
            batiments: (&feux, &degats),
            terrains: terrains.iter().map(|t| (t.id, t.terrain.as_ref())).collect(),
            combustibles: table_combustibles(&catalogue),
        };
        let groupes = menacees((&catalogue, &foyers), distance, &flammes.arretees, &mut unites);
        if !groupes.is_empty() {
            let (foyers, autour) = (&foyers, Autour::new(RAYON));
            let loin = move |p: Pos, d: f32| {
                move |q: Pos| foyers.praticable(q) && !foyers.en_travers(p, q) && !foyers.proche(q, d)
            };
            let a_l_abri = |p: Pos| {
                let loin = loin(p, distance);
                move |q: Pos| !foyers.combustible(q) && loin(q)
            };
            let restent = refuge::repartir(&catalogue, &autour, &groupes, a_l_abri, &mut places);
            let restent = refuge::repartir(&catalogue, &autour, &restent, |p| loin(p, 2.0 * distance), &mut places);
            cernees = refuge::numeros(&restent).collect();
        }
    }
    if !places.is_empty() {
        info!("le feu approche : {} unités s'en écartent", places.len());
    }
    for (e, u, _, _, mut ordre, _, dedans, _) in &mut unites {
        let place = places.get(&u.numero);
        if place.is_none() && !cernees.contains(&u.numero) {
            continue;
        }
        if dedans.is_some() {
            commands.entity(e).remove::<Dedans>();
        }
        match place {
            Some(&but) => *ordre = Ordre::Rejoindre { but },
            None if dedans.is_some() => *ordre = Ordre::Tenir,
            None => {}
        }
    }
    if flammes.cernees != cernees {
        flammes.cernees = cernees;
    }
}

/// Une unité en marche ne s'avance pas dans les flammes : elle attend devant. Celle qui y est déjà en
/// sort. Celles qui attendent sont relevées une fois par seconde.
fn faire_halte(
    (tick, catalogue, incendies): (Res<Tick>, Res<Catalogue>, Res<Incendies>),
    mut unites: Query<(&Unite, &Mobile, &mut Intention)>,
    mut flammes: ResMut<Flammes>,
) {
    let mut arretees = BTreeSet::new();
    let feu = incendies.nb_en_feu() > 0;
    for (u, m, mut intention) in unites.iter_mut().filter(|_| feu) {
        let v = intention.vitesse;
        let n = v[0].hypot(v[1]);
        if n <= 0.0 || incendies.brule(m.pos) {
            continue;
        }
        let demi = super::Gabarit::de(&catalogue, u.genre).map_or(0.0, |g| g.longueur / 2.0);
        let devant = |d: f32| m.pos.offset([v[0] / n * d, v[1] / n * d]);
        if incendies.brule(devant(demi + HALTE)) || incendies.brule(devant(demi + HALTE / 2.0)) {
            intention.vitesse = [0.0; 2];
            arretees.insert(u.numero);
        }
    }
    if tick.0.is_multiple_of(PERIODE_BRULURES) && flammes.arretees != arretees {
        flammes.arretees = arretees;
    }
}

/// Graine des tirages du feu sur les unités.
fn graine(scenario: &ScenarioEnCours) -> u64 {
    scenario.0.as_ref().map_or(0, |s| s.graine)
}

/// Une fois par seconde, le feu sur les personnes à pied dans une case en feu : brûlées avec la chance
/// `risque_brulure`, gravement ou non ; un blessé grave en meurt.
fn bruler(
    (tick, scenario): (Res<Tick>, Res<ScenarioEnCours>),
    (catalogue, incendies): (Res<Catalogue>, Res<Incendies>),
    personnes: Query<(&Unite, &Mobile, &Sante), Without<Dedans>>,
    mut flammes: ResMut<Flammes>,
    (mut deces, mut blesses): (MessageWriter<Deces>, MessageWriter<Blesse>),
) {
    if !tick.0.is_multiple_of(PERIODE_BRULURES) {
        return;
    }
    let mut prises: BTreeMap<u32, Blessure> = BTreeMap::new();
    if incendies.nb_en_feu() > 0 {
        let dans_le_feu = personnes.iter().filter(|(_, m, _)| incendies.brule(m.pos));
        prises.extend(dans_le_feu.map(|(u, _, s)| (u.numero, s.blessure)));
    }
    if let Some(r) = catalogue.sante() {
        let graine = graine(&scenario);
        for (&unite, blessure) in &prises {
            let alea = |k: usize| uniform(hash3(graine ^ TIRAGES[k], u64::from(unite), tick.0));
            if alea(0) >= r.risque_brulure {
                continue;
            }
            if matches!(blessure, Blessure::Grave { .. }) {
                info!(numero = unite, "unité : morte dans les flammes");
                deces.write(Deces { unite });
            } else {
                blesses.write(Blesse { unite, grave: alea(1) < r.part_grave });
            }
        }
    }
    let prises: BTreeSet<u32> = prises.into_keys().collect();
    if flammes.prises != prises {
        flammes.prises = prises;
    }
}

/// Qui respire à pied une fumée trop épaisse s'y intoxique, avec la chance `risque_fumee` par minute : une
/// blessure légère. Un blessé n'y est pas plus mal.
fn enfumer(
    (tick, scenario): (Res<Tick>, Res<ScenarioEnCours>),
    (catalogue, voiles): (Res<Catalogue>, Res<Voiles>),
    personnes: Query<(&Unite, &Mobile, &Sante), Without<Dedans>>,
    mut flammes: ResMut<Flammes>,
    mut blesses: MessageWriter<Blesse>,
) {
    let Some(r) = catalogue.sante().filter(|_| tick.0.is_multiple_of(PERIODE_FUMEE)) else { return };
    let mut enfumees: BTreeMap<u32, Blessure> = BTreeMap::new();
    if !voiles.est_vide() {
        let respire = |u: &Unite| !catalogue.unite(u.genre).is_some_and(|t| t.respirateur);
        let dense = |p: Pos| voiles.en(p).is_some_and(|v| v < r.fumee_dense);
        let sous_la_fumee = personnes.iter().filter(|(u, m, _)| dense(m.pos) && respire(u));
        enfumees.extend(sous_la_fumee.map(|(u, _, s)| (u.numero, s.blessure)));
    }
    let graine = graine(&scenario) ^ TIRAGES[4];
    let risque = r.risque_fumee * PERIODE_FUMEE as f32 / secondes(60) as f32;
    for (&unite, _) in enfumees.iter().filter(|(_, b)| matches!(b, Blessure::Aucune)) {
        if uniform(hash3(graine, u64::from(unite), tick.0)) < risque {
            blesses.write(Blesse { unite, grave: false });
        }
    }
    let enfumees: BTreeSet<u32> = enfumees.into_keys().collect();
    if flammes.enfumees != enfumees {
        flammes.enfumees = enfumees;
    }
}

/// Les bâtiments perdus à ce tick : ceux qui y sont encore meurent ; un effondrement blesse ceux qui
/// sont dehors contre ses murs, de moins en moins jusqu'à `rayon_effondrement`.
fn ensevelir(
    (catalogue, scenario): (Res<Catalogue>, Res<ScenarioEnCours>),
    mut lus: MessageReader<BatimentPerdu>,
    unites: Query<(&Unite, &Mobile, Option<&Dedans>)>,
    (mut deces, mut blesses): (MessageWriter<Deces>, MessageWriter<Blesse>),
) {
    let mut perdus: BTreeMap<TileId, Vec<BatimentPerdu>> = BTreeMap::new();
    for b in lus.read() {
        perdus.entry(b.tile).or_default().push(*b);
    }
    let Some(r) = catalogue.sante().filter(|_| !perdus.is_empty()) else { return };
    let graine = graine(&scenario);
    let mut personnes: Vec<_> = unites.iter().filter(|(u, ..)| !catalogue.est_vehicule(u.genre)).collect();
    personnes.sort_unstable_by_key(|(u, ..)| u.numero);
    for (u, m, dedans) in personnes {
        let unite = u.numero;
        if let Some(d) = dedans {
            if perdus.get(&d.tile).is_some_and(|v| v.iter().any(|b| b.batiment == d.batiment)) {
                info!(numero = unite, "unité : morte dans un bâtiment perdu");
                deces.write(Deces { unite });
            }
            continue;
        }
        let voisines = crate::tiles::autour(m.pos.tile).filter_map(|t| perdus.get(&t)).flatten();
        let blesse = voisines.filter(|b| b.effondre).find_map(|b| {
            let part = 1.0 - (b.centre.distance(m.pos) - b.rayon).max(0.0) / r.rayon_effondrement.max(0.1);
            let alea = |k: usize| uniform(hash3(graine ^ TIRAGES[k], u64::from(unite), b.batiment));
            (alea(2) < r.risque_effondrement * part).then(|| Blesse { unite, grave: alea(3) < r.part_grave })
        });
        if let Some(b) = blesse {
            blesses.write(b);
        }
    }
}
