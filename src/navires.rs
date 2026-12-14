//! Navires (UNITS.md, naval), version minimale : navigation, échouage, débarquement.
//!
//! Le joueur ne pilote pas : il donne un ordre, le navire le poursuit (D-02).
//! `Rejoindre` : il met le cap sur le point, vire à son taux de virage et y va
//! en ligne droite, sans chercher de chemin ; il s'arrête là où la mer, devant
//! son étrave, devient moins profonde que son tirant d'eau. Une **embarcation**
//! (engin de débarquement) qui s'arrête ainsi est **échouée** : elle a touché la
//! grève, elle peut débarquer. `Patrouiller` : il parcourt le circuit sans fin,
//! là où la mer le porte. `Tenir` : il stoppe.
//!
//! La profondeur vient du relief de la tile et de la marée (G-02) : une case de
//! mer sans relief est au large, profonde ; une case de mer ou d'estran couvert
//! a pour profondeur la hauteur d'eau moins son altitude. Une tile pas encore
//! active arrête le navire, le temps qu'elle le devienne (il la demande).
//!
//! Un navire est un **contenant**, comme un aéronef ([`crate::aeronefs`]) : les
//! unités à bord n'ont pas de position ([`ABord`], écrit par le plugin des
//! unités) ; les embarcations à bord d'un navire à radier n'ont pas de [`Nage`]
//! ([`Embarquee`]). `Debarquer` : un navire à radier met ses embarcations à
//! l'eau derrière lui ; une embarcation échouée débarque ses unités devant son
//! étrave, sur les seules cases découvertes ([`Debarque`]) ; il n'y en a pas
//! assez à portée, les autres restent à bord.
//!
//! En marche, ses moteurs s'entendent : les zombies vont vers le bruit. Encore
//! simplifié : ni carburant, ni armes, ni avions, ni rembarquement, ni zombies à
//! l'abordage d'une embarcation échouée.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{IdNavire, NavireInitial};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, NavireVue, Patrouille, cap_octet};
use beta1_common::tile::codes::OCC_SEA;
use beta1_common::tile::passage::altitude_case;

use crate::aeronefs::{BruitRotor, Debarque, SoutesAeronefs};
use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::meteo::Horloge;
use crate::tiles::terrain::{Terrain, case};
use crate::tiles::{ActiverTile, Donnees, MiseEnService, PERIODE_DEMANDE, TileActive, TilesActives, hauteur_maree};
use crate::unites::{ABord, Deploiement, OrdreJoueur, ProchaineUnite, ReceptionOrdres, Unite, places_espacees};
use crate::zombies::DT;

/// Profondeur d'une case de mer sans relief (cm) : le large.
pub const PROFOND: i32 = 100_000;
/// Distance sous laquelle le point est atteint (m).
const ARRIVEE: f32 = 5.0;
/// Il ralentit à l'approche : sa vitesse est au plus la distance au point divisée par cela (s).
const FREINAGE: f32 = 20.0;
/// Sur le circuit à moins de cela du point courant (m), il avance sur le circuit.
const SUR_LE_CIRCUIT: f32 = 60.0;
/// Débarquement : places cherchées à cette distance devant l'étrave (m).
const DEVANT: f32 = 15.0;
/// Une place de débarquement plus loin que cela de l'étrave est refusée (m).
const PORTEE_DEBARQUEMENT: f32 = 80.0;
/// Écart entre deux places de débarquement (m) : des véhicules.
const ECART_DEBARQUEMENT: f32 = 6.0;
/// Écart latéral entre deux embarcations mises à l'eau (m).
const ECART_MISE_A_L_EAU: f32 = 25.0;
/// Embarcations mises à l'eau à cette distance derrière la poupe (m).
const DERRIERE: f32 = 20.0;
/// Écart en travers de la route entre les buts de navires envoyés ensemble (m) : ils
/// s'échouent côte à côte.
const ECART_REJOINDRE: f32 = 30.0;
/// Période du bruit des moteurs (ticks) : 1 s.
const PERIODE: u64 = 20;

/// Identité d'un navire ; changements rares.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Navire {
    /// Numéro (même suite que les unités et les aéronefs).
    pub numero: u32,
    /// Type.
    pub genre: IdNavire,
}

/// Navire à flot ou échoué : position et marche, mises à jour ensemble.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Nage {
    /// Milieu du navire, à la flottaison.
    pub pos: Pos,
    /// Cap, en radians depuis l'est.
    pub cap: f32,
    /// Vitesse le long du cap (m/s).
    pub vitesse: f32,
    /// Étrave contre le fond ou la grève.
    pub echoue: bool,
    /// Circuit suivi et point courant (paramètre sans borne, comme un aéronef).
    pub circuit: Option<(Patrouille, f32)>,
    /// Point courant sur le circuit.
    pub avance: f32,
}

/// Embarcation à bord d'un navire à radier (son numéro) : elle n'a pas de [`Nage`].
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Embarquee(pub u32);

/// Ordre en cours d'un navire.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub enum OrdreNavire {
    /// Stopper.
    #[default]
    Tenir,
    /// Aller au point.
    Rejoindre {
        /// Point à rejoindre.
        but: Pos,
    },
    /// Parcourir le circuit sans fin, depuis ce point d'entrée.
    Patrouiller {
        /// Circuit.
        circuit: Patrouille,
        /// Point d'entrée (paramètre) : plusieurs navires s'y espacent.
        depart: f32,
    },
    /// Mettre ses embarcations à l'eau, ou débarquer ses unités s'il est échoué.
    Debarquer,
}

crate::sauvegarde::format::sauver_struct!(Navire { numero, genre });
crate::sauvegarde::format::sauver_struct!(Nage { pos, cap, vitesse, echoue, circuit, avance });
crate::sauvegarde::format::sauver_newtype!(Embarquee);

impl crate::sauvegarde::format::Sauver for OrdreNavire {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        match self {
            OrdreNavire::Tenir => w.u8(0),
            OrdreNavire::Rejoindre { but } => {
                w.u8(1);
                but.ecrire(w);
            }
            OrdreNavire::Patrouiller { circuit, depart } => {
                w.u8(2);
                circuit.ecrire(w);
                depart.ecrire(w);
            }
            OrdreNavire::Debarquer => w.u8(3),
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        use crate::sauvegarde::format::Sauver;
        Ok(match r.u8()? {
            0 => OrdreNavire::Tenir,
            1 => OrdreNavire::Rejoindre { but: Sauver::lire(r)? },
            2 => OrdreNavire::Patrouiller { circuit: Sauver::lire(r)?, depart: Sauver::lire(r)? },
            3 => OrdreNavire::Debarquer,
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

/// Navires du scénario pas encore mis à flot : (rang dans le scénario, navire).
#[derive(Resource, Debug, Clone, Default)]
pub struct NaviresEnAttente(pub Vec<(u16, NavireInitial)>);

/// Numéro de chaque navire du scénario, par rang, une fois déployé : les groupes à bord
/// les attendent.
#[derive(Resource, Debug, Clone, Default)]
pub struct NumerosNavires(pub Vec<Option<u32>>);

/// Déploiement des navires du scénario, avant celui des groupes qu'ils portent.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeploiementNavires;

/// Plugin des navires.
pub struct NaviresPlugin;

impl Plugin for NaviresPlugin {
    fn build(&self, app: &mut App) {
        let navires: Vec<(u16, NavireInitial)> = app
            .world()
            .resource::<ScenarioEnCours>()
            .0
            .as_ref()
            .map(|s| s.navires.iter().cloned().enumerate().map(|(k, n)| (k as u16, n)).collect())
            .unwrap_or_default();
        let numeros = NumerosNavires(vec![None; navires.len()]);
        app.insert_resource(NaviresEnAttente(navires))
            .insert_resource(numeros)
            .add_systems(FixedUpdate, appliquer_ordres.in_set(Phase::Entrees).after(ReceptionOrdres))
            .add_systems(
                FixedUpdate,
                deployer
                    .in_set(Phase::Tiles)
                    .after(MiseEnService)
                    .after(crate::constructions::DeploiementConstructions)
                    .in_set(DeploiementNavires)
                    .before(Deploiement),
            )
            .add_systems(FixedUpdate, naviguer.in_set(Phase::Mouvement).after(crate::aeronefs::Vols))
            .add_systems(FixedUpdate, debarquer.in_set(Phase::Logistique).before(SoutesAeronefs));
    }
}

/// Tiles où le scénario met des navires à flot : à activer dès le départ.
pub fn tiles_des_navires(navires: &[NavireInitial]) -> Vec<TileId> {
    navires.iter().filter(|n| n.porteur.is_none()).map(|n| n.position.tile).collect()
}

/// Cap du scénario (1/256 de tour depuis le nord, sens horaire) en radians depuis l'est.
fn cap_radians(cap: u8) -> f32 {
    std::f32::consts::FRAC_PI_2 - f32::from(cap) / 256.0 * std::f32::consts::TAU
}

/// Profondeur d'eau (cm) au point `local` de la tile sous la hauteur d'eau `hauteur` (cm,
/// système du relief) ; `None` à terre. Hors des données : le large.
pub fn profondeur(terrain: &Terrain, local: [f32; 2], hauteur: i32) -> Option<i32> {
    if !terrain.dans_les_donnees {
        return Some(PROFOND);
    }
    let k = case(local)?;
    let altitude = terrain.relief.as_ref().and_then(|r| altitude_case(r, k));
    if terrain.occupation.get(k).is_some_and(|o| o & OCC_SEA != 0) {
        return Some(altitude.map_or(PROFOND, |a| hauteur - a));
    }
    // Estran couvert : sous l'eau et relié à la mer (rangé par altitude, puis par case).
    let a = altitude?;
    let estran = terrain.estran.binary_search_by_key(&(a, k as u32), |c| (c.altitude, c.case)).is_ok();
    (estran && a < hauteur).then_some(hauteur - a)
}

/// Met à flot les navires du scénario, par rang ; une embarcation à bord prend
/// [`Embarquee`] à la place de [`Nage`]. Ils n'attendent aucune tile : celles où ils sont
/// à flot sont actives dès le départ ([`tiles_des_navires`]).
fn deployer(
    catalogue: Res<Catalogue>,
    mut attente: ResMut<NaviresEnAttente>,
    mut numeros: ResMut<NumerosNavires>,
    mut prochain: ResMut<ProchaineUnite>,
    mut commands: Commands,
) {
    if attente.0.is_empty() {
        return;
    }
    for (rang, n) in std::mem::take(&mut attente.0) {
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let numero = prochain.0;
        prochain.0 += 1;
        if let Some(x) = numeros.0.get_mut(usize::from(rang)) {
            *x = Some(numero);
        }
        let porteur = n.porteur.and_then(|p| numeros.0.get(usize::from(p)).copied().flatten());
        let mut e = commands.spawn((Navire { numero, genre: n.genre }, OrdreNavire::Tenir));
        match porteur {
            Some(p) => {
                e.insert(Embarquee(p));
                info!("navire {numero} ({}) à bord du navire {p}", t.id);
            }
            None => {
                e.insert(Nage {
                    pos: n.position,
                    cap: cap_radians(n.cap),
                    vitesse: 0.0,
                    echoue: false,
                    circuit: None,
                    avance: 0.0,
                });
                info!("navire {numero} ({}) à flot en ({}, {})", t.id, n.position.tile.ix, n.position.tile.iy);
            }
        }
    }
}

/// Applique les ordres reçus aux navires, dans l'ordre de réception ; le reste est aux unités.
/// Plusieurs navires envoyés au même point s'y rangent côte à côte, en travers de leur route
/// (de leur centre au point), dans l'ordre de leurs numéros.
fn appliquer_ordres(
    mut lus: MessageReader<OrdreJoueur>,
    mut navires: Query<(&Navire, &mut OrdreNavire, Option<&Nage>)>,
) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if ordres.is_empty() {
        return;
    }
    let mut liste: Vec<_> = navires.iter_mut().collect();
    let index: BTreeMap<u32, usize> = liste.iter().enumerate().map(|(k, (n, ..))| (n.numero, k)).collect();
    for o in ordres {
        let concernes: Vec<usize> = o.unites.iter().filter_map(|n| index.get(n).copied()).collect();
        let n = concernes.len().max(1) as f32;
        // Travers de la route du groupe : perpendiculaire au trajet de son centre au point.
        let a_flot: Vec<Pos> = concernes.iter().filter_map(|&k| liste[k].2.map(|x| x.pos)).collect();
        let travers = match (&o.consigne, a_flot.first()) {
            (&Consigne::Rejoindre { but }, Some(&p0)) => {
                let k = a_flot.len() as f32;
                let s = a_flot.iter().fold([0.0f32; 2], |s, p| {
                    let v = p0.vector_to(*p);
                    [s[0] + v[0] / k, s[1] + v[1] / k]
                });
                let v = p0.offset(s).vector_to(but);
                let d = (v[0] * v[0] + v[1] * v[1]).sqrt();
                if d > 1.0 { [-v[1] / d, v[0] / d] } else { [0.0; 2] }
            }
            _ => [0.0; 2],
        };
        for (rang, k) in concernes.into_iter().enumerate() {
            let nouveau = match o.consigne {
                Consigne::Tenir => OrdreNavire::Tenir,
                Consigne::Rejoindre { but } => {
                    let e = (rang as f32 - (n - 1.0) / 2.0) * ECART_REJOINDRE;
                    OrdreNavire::Rejoindre { but: but.offset([travers[0] * e, travers[1] * e]) }
                }
                Consigne::Patrouiller(circuit) => OrdreNavire::Patrouiller { circuit, depart: rang as f32 / n },
                Consigne::Debarquer => OrdreNavire::Debarquer,
                _ => continue,
            };
            let ordre = &mut liste[k].1;
            if **ordre != nouveau {
                **ordre = nouveau;
            }
        }
    }
}

/// Mouvement des navires à flot, par numéro : cap sur le point voulu, virage borné,
/// arrêt devant la mer trop peu profonde (échouage d'une embarcation), bruit des moteurs.
#[allow(clippy::too_many_arguments)]
fn naviguer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    donnees: Res<Donnees>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut navires: Query<(&Navire, &mut Nage, &mut OrdreNavire)>,
    mut activer: MessageWriter<ActiverTile>,
    mut bruit: MessageWriter<BruitRotor>,
) {
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let publication = donnees.0.as_deref();
    // Hauteur d'eau par tile, calculée une fois par tick.
    let mut hauteurs: BTreeMap<TileId, i32> = BTreeMap::new();
    let mut demandees: Vec<TileId> = Vec::new();
    // Tiles lues ce tick : redemandées chaque seconde, leur bail court tant qu'il y navigue (A-01).
    let mut lues: BTreeSet<TileId> = BTreeSet::new();
    let renouveler = tick.0.is_multiple_of(PERIODE_DEMANDE);
    for (n, nage, ordre) in &mut liste {
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let tirant = (t.tirant_eau * 100.0).round() as i32;
        let mut eau = |p: Pos| -> Option<i32> {
            let p = p.normalized();
            if renouveler {
                lues.insert(p.tile);
            }
            let Some(terrain) = actives.0.get(&p.tile).and_then(|&e| tiles.get(e).ok()) else {
                if !demandees.contains(&p.tile) {
                    demandees.push(p.tile);
                }
                return None;
            };
            let h = *hauteurs
                .entry(p.tile)
                .or_insert_with(|| hauteur_maree(publication, &horloge, tick.0, p.tile).unwrap_or(0));
            profondeur(&terrain.terrain, p.local, h)
        };
        // Point voulu.
        let cible = match **ordre {
            OrdreNavire::Tenir | OrdreNavire::Debarquer => None,
            OrdreNavire::Rejoindre { but } => Some(but),
            OrdreNavire::Patrouiller { circuit, depart } => {
                if nage.circuit != Some((circuit, depart)) {
                    nage.circuit = Some((circuit, depart));
                    nage.avance = depart;
                }
                if nage.pos.distance(circuit.point(nage.avance)) < SUR_LE_CIRCUIT {
                    nage.avance += t.vitesse * DT / circuit.longueur();
                }
                Some(circuit.point(nage.avance))
            }
        };
        if !matches!(**ordre, OrdreNavire::Patrouiller { .. }) && nage.circuit.is_some() {
            nage.circuit = None;
        }
        let Some(cible) = cible else {
            nage.vitesse = 0.0;
            continue;
        };
        let v = nage.pos.vector_to(cible);
        let distance = (v[0] * v[0] + v[1] * v[1]).sqrt();
        if distance < ARRIVEE {
            nage.vitesse = 0.0;
            if matches!(**ordre, OrdreNavire::Rejoindre { .. }) {
                **ordre = OrdreNavire::Tenir;
            }
            continue;
        }
        // Virage borné vers le point.
        let voulu = v[1].atan2(v[0]);
        let ecart = (voulu - nage.cap + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        let pas = t.virage * DT;
        nage.cap = (nage.cap + ecart.clamp(-pas, pas)).rem_euclid(std::f32::consts::TAU);
        // Il n'avance que le cap à peu près sur le point (moins de 60° d'écart) : il vire d'abord.
        let vitesse = if ecart.abs() < std::f32::consts::FRAC_PI_3 { t.vitesse.min(distance / FREINAGE) } else { 0.0 };
        let dir = [nage.cap.cos(), nage.cap.sin()];
        let avance = vitesse * DT;
        let etrave = nage.pos.offset([dir[0] * (t.longueur / 2.0 + avance), dir[1] * (t.longueur / 2.0 + avance)]);
        let porte = eau(etrave).is_some_and(|d| d >= tirant);
        if porte {
            nage.pos = nage.pos.offset([dir[0] * avance, dir[1] * avance]);
            nage.vitesse = vitesse;
            nage.echoue = false;
        } else {
            nage.vitesse = 0.0;
            // Une embarcation contre la grève (eau trop basse ou terre, pas une tile en attente) est échouée.
            let connue = actives.0.contains_key(&etrave.normalized().tile);
            nage.echoue = t.embarcation && connue && vitesse > 0.0;
            if nage.echoue && matches!(**ordre, OrdreNavire::Rejoindre { .. }) {
                **ordre = OrdreNavire::Tenir;
            }
        }
        if nage.vitesse > 0.0 && tick.0.is_multiple_of(PERIODE) && t.portee_bruit > 0.0 {
            bruit.write(BruitRotor { de: nage.pos, portee: t.portee_bruit });
        }
    }
    lues.extend(demandees);
    activer.write_batch(lues.into_iter().map(ActiverTile));
}

/// `Debarquer` : un navire à radier met ses embarcations à l'eau derrière sa poupe, en
/// travers de son cap ; une embarcation échouée débarque ses unités devant son étrave, sur
/// les cases découvertes à portée. L'ordre fait, il tient.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn debarquer(
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut navires: Query<(&Navire, Option<&Nage>, &mut OrdreNavire), Without<Embarquee>>,
    embarquees: Query<(Entity, &Navire, &Embarquee)>,
    a_bord: Query<(&Unite, &ABord)>,
    mut sortie: MessageWriter<Debarque>,
    mut commands: Commands,
) {
    let mut liste: Vec<_> = navires.iter_mut().filter(|(_, _, o)| **o == OrdreNavire::Debarquer).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    for (n, nage, mut ordre) in liste {
        *ordre = OrdreNavire::Tenir;
        let (Some(t), Some(nage)) = (catalogue.navire(n.genre), nage) else { continue };
        let dir = [nage.cap.cos(), nage.cap.sin()];
        // Embarcations à bord, par numéro : mises à l'eau côte à côte derrière la poupe.
        let mut sur_radier: Vec<_> = embarquees.iter().filter(|(_, _, e)| e.0 == n.numero).collect();
        sur_radier.sort_unstable_by_key(|(_, x, _)| x.numero);
        let k = sur_radier.len() as f32;
        for (rang, (e, x, _)) in sur_radier.into_iter().enumerate() {
            let lateral = (rang as f32 - (k - 1.0) / 2.0) * ECART_MISE_A_L_EAU;
            let recul = t.longueur / 2.0 + DERRIERE;
            let pos = nage.pos.offset([-dir[0] * recul - dir[1] * lateral, -dir[1] * recul + dir[0] * lateral]);
            commands.entity(e).remove::<Embarquee>().insert(Nage {
                pos,
                cap: nage.cap,
                vitesse: 0.0,
                echoue: false,
                circuit: None,
                avance: 0.0,
            });
            info!("navire {} mis à l'eau par le navire {}", x.numero, n.numero);
        }
        // Unités à bord : débarquées devant l'étrave d'une embarcation échouée seulement.
        if !(t.embarcation && nage.echoue) {
            continue;
        }
        let mut unites: Vec<u32> =
            a_bord.iter().filter(|(_, b)| b.vehicule == n.numero).map(|(u, _)| u.numero).collect();
        if unites.is_empty() {
            continue;
        }
        unites.sort_unstable();
        let etrave = nage.pos.offset([dir[0] * t.longueur / 2.0, dir[1] * t.longueur / 2.0]);
        let devant = etrave.offset([dir[0] * DEVANT, dir[1] * DEVANT]);
        let Some(terrain) = actives.0.get(&devant.tile).and_then(|&e| tiles.get(e).ok()) else { continue };
        // Le cap du protocole (vers l'avant) en 1/256 de tour depuis le nord, pour la formation.
        let cap = cap_octet(std::f32::consts::FRAC_PI_2 - nage.cap);
        let places: Vec<Pos> = places_espacees(&terrain.terrain, devant, unites.len(), ECART_DEBARQUEMENT, cap)
            .into_iter()
            .filter(|p| p.distance(etrave) <= PORTEE_DEBARQUEMENT)
            .collect();
        for (&unite, &pos) in unites.iter().zip(&places) {
            sortie.write(Debarque { unite, pos });
        }
        info!("navire {} : {} unités débarquées sur {}", n.numero, places.len().min(unites.len()), unites.len());
    }
}

/// Type des lectures d'un navire pour l'état envoyé au client.
pub type VueNavire = (&'static Navire, &'static Nage, &'static OrdreNavire);

/// Un navire tel que le client le voit ; `a_bord` : (unités, embarcations) à son bord.
pub fn navire_vu((n, nage, o): (&Navire, &Nage, &OrdreNavire), a_bord: (usize, usize)) -> NavireVue {
    NavireVue {
        numero: n.numero,
        genre: n.genre.0,
        pos: nage.pos,
        cap: cap_octet(nage.cap),
        echoue: nage.echoue,
        but: match *o {
            OrdreNavire::Rejoindre { but } => Some(but),
            _ => None,
        },
        patrouille: match *o {
            OrdreNavire::Patrouiller { circuit, .. } => Some(circuit),
            _ => None,
        },
        unites: a_bord.0.min(255) as u8,
        embarcations: a_bord.1.min(255) as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::terrain::CaseEstran;
    use std::sync::Arc;

    #[test]
    fn profondeur_du_large_de_la_mer_et_de_l_estran() {
        let t = TileId { ix: 141, iy: 6829 };
        let large = Terrain::mer(t);
        assert_eq!(profondeur(&large, [0.0, 0.0], 0), Some(PROFOND));
        // Une tile des données : la case 0 (coin sud-ouest) est de la mer sans relief, la
        // case 1 de l'estran à -1 m, la case 2 de la terre.
        let mut terre = Terrain::mer(t);
        terre.dans_les_donnees = true;
        terre.occupation = vec![0; 250_000];
        terre.occupation[0] = OCC_SEA;
        terre.estran = Arc::new(vec![CaseEstran { case: 1, altitude: -100, decouverte: 0 }]);
        let local = |k: usize| [-499.0 + 2.0 * k as f32, -499.0];
        assert_eq!(profondeur(&terre, local(0), 0), Some(PROFOND));
        // Sans relief, l'altitude de l'estran est inconnue : à terre.
        assert_eq!(profondeur(&terre, local(1), 200), None);
        assert_eq!(profondeur(&terre, local(2), 200), None);
    }
}
