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
//! `Transborder` : une embarcation fait la **navette** entre un navire et la grève
//! ([`crate::navettes`] décide de l'étape et de ce qu'elle porte ; ici, elle navigue).
//!
//! En marche, ses moteurs s'entendent : les zombies vont vers le bruit. Encore
//! simplifié : ni carburant, ni armes, ni avions, ni rembarquement depuis la grève, ni
//! zombies à l'abordage d'une embarcation échouée.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{IdNavire, IdRessource, NavireInitial, TypeNavire};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, EtapeNavette, NavetteVue, NavireVue, Patrouille, cap_octet};
use beta1_common::tile::codes::OCC_SEA;
use beta1_common::tile::passage::{P_EAU, P_PIETON, altitude_case};
use beta1_common::tile::sections::GRID;

use crate::aeronefs::{BruitRotor, Debarque, SoutesAeronefs};
use crate::app::{Phase, ScenarioEnCours, Tick};
use crate::catalogue::Catalogue;
use crate::meteo::Horloge;
use crate::tiles::terrain::{CASE, Terrain, case};
use crate::tiles::{ActiverTile, Donnees, MiseEnService, PERIODE_DEMANDE, TileActive, TilesActives, hauteur_maree};
use crate::unites::{ABord, Deploiement, Mobile, OrdreJoueur, ProchaineUnite, ReceptionOrdres, Unite};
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
/// Écart d'un véhicule débarqué à ses voisins (m).
const ECART_VEHICULE: f32 = 6.0;
/// Écart entre deux fantassins débarqués (m) : une case chacun.
const ECART_FANTASSIN: f32 = 2.0;
/// Stocks débarqués : place cherchée sur la terre ferme à cette distance au plus de l'étrave
/// (m), au-dessus des plus hautes mers.
const PORTEE_STOCKS: f32 = 300.0;
/// Écart entre la coque du navire et l'embarcation bord à bord (m).
const BORD_A_BORD: f32 = 2.0;
/// Écart entre deux embarcations le long du même bord (m).
const ECART_LE_LONG: f32 = 10.0;
/// À moins de cela de la grève visée (m), une navette avance droit devant jusqu'à s'échouer.
pub const PRES_DE_LA_GREVE: f32 = 100.0;
/// Vitesse d'une navette qui cherche à s'échouer (m/s).
const VITESSE_ECHOUAGE: f32 = 3.0;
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
    /// Rang dans les navires du scénario (son nom y est).
    pub rang: u16,
}

/// Stocks à bord d'un navire (ses cales), ou d'une embarcation qui les débarque.
#[derive(Component, Debug, Clone, PartialEq, Default)]
pub struct Cale {
    /// (ressource, quantité), ressources strictement croissantes.
    pub stocks: Vec<(IdRessource, f32)>,
}

impl Cale {
    /// Masse (kg).
    pub fn masse(&self, catalogue: &Catalogue) -> f32 {
        self.stocks.iter().map(|&(r, q)| catalogue.ressource(r).map_or(0.0, |t| t.masse * q)).sum()
    }

    /// Prend au plus `charge` kg, la même part de chaque ressource (au moins une unité) : le
    /// premier voyage porte déjà un peu de tout.
    pub fn prendre(&mut self, catalogue: &Catalogue, charge: f32) -> Vec<(IdRessource, f32)> {
        let masse = self.masse(catalogue);
        let part = if masse > charge { charge / masse } else { 1.0 };
        let mut pris = Vec::with_capacity(self.stocks.len());
        for (r, q) in &mut self.stocks {
            let x = if part < 1.0 { (*q * part).ceil().min(*q) } else { *q };
            *q -= x;
            pris.push((*r, x));
        }
        self.stocks.retain(|(_, q)| *q > crate::logistique::VIDE);
        pris
    }
}

/// Navette d'une embarcation : le navire qu'elle vide, la grève, et où elle en est.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Navette {
    /// Numéro du navire à vider.
    pub navire: u32,
    /// Point de débarquement.
    pub plage: Pos,
    /// Étape.
    pub etape: EtapeNavette,
    /// Tick où l'étape a commencé.
    pub depuis: u64,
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
    /// Navette de débarquement (une embarcation seulement).
    Navette(Navette),
}

/// Une unité passe d'un navire à une embarcation bord à bord (phase Logistique) : le plugin
/// des unités l'applique.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transborde {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Numéro de l'embarcation.
    pub navire: u32,
}

/// Une unité vient d'être mise à terre par un navire (phase Logistique) : le commandement lui
/// donne la consigne de sa formation.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MiseATerre {
    /// Numéro de l'unité.
    pub unite: u32,
}

/// Des stocks débarqués sur la grève (phase Logistique) : la logistique en fait un dépôt au sol.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct StocksATerre {
    /// Où.
    pub pos: Pos,
    /// (ressource, quantité), ressources strictement croissantes.
    pub stocks: Vec<(IdRessource, f32)>,
}

crate::sauvegarde::format::sauver_struct!(Navire { numero, genre, rang });
crate::sauvegarde::format::sauver_struct!(Cale { stocks });
crate::sauvegarde::format::sauver_struct!(Navette { navire, plage, etape, depuis });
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
            OrdreNavire::Navette(n) => {
                w.u8(4);
                n.ecrire(w);
            }
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        use crate::sauvegarde::format::Sauver;
        Ok(match r.u8()? {
            0 => OrdreNavire::Tenir,
            1 => OrdreNavire::Rejoindre { but: Sauver::lire(r)? },
            2 => OrdreNavire::Patrouiller { circuit: Sauver::lire(r)?, depart: Sauver::lire(r)? },
            3 => OrdreNavire::Debarquer,
            4 => OrdreNavire::Navette(Sauver::lire(r)?),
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

/// Débarquement et navettes (phase Logistique) : qui lit ce qu'ils mettent à terre se range après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Debarquements;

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
            .add_message::<Transborde>()
            .add_message::<MiseATerre>()
            .add_message::<StocksATerre>()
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
            .add_systems(
                FixedUpdate,
                (debarquer, crate::navettes::navetter)
                    .chain()
                    .in_set(Phase::Logistique)
                    .in_set(Debarquements)
                    .before(SoutesAeronefs),
            );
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
        let cale = Cale { stocks: n.stocks.clone() };
        let mut e = commands.spawn((Navire { numero, genre: n.genre, rang }, OrdreNavire::Tenir, cale));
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
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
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
                // Une navette : les embarcations seules, vers un autre navire qu'elles-mêmes.
                Consigne::Transborder { navire, plage } => {
                    let n = liste[k].0;
                    let embarcation = catalogue.navire(n.genre).is_some_and(|t| t.embarcation);
                    if !embarcation || n.numero == navire || !index.contains_key(&navire) {
                        continue;
                    }
                    match *liste[k].1 {
                        // Le même navire, une autre grève : elle continue ce qu'elle faisait.
                        OrdreNavire::Navette(x) if x.navire == navire => OrdreNavire::Navette(Navette { plage, ..x }),
                        _ => OrdreNavire::Navette(Navette {
                            navire,
                            plage,
                            etape: EtapeNavette::VersNavire,
                            depuis: tick.0,
                        }),
                    }
                }
                _ => continue,
            };
            let ordre = &mut liste[k].1;
            if **ordre != nouveau {
                **ordre = nouveau;
            }
        }
    }
}

/// Poste d'une navette : sa place bord à bord du navire et le cap de celui-ci, et le point de
/// la grève où elle s'échoue, à côté des autres navettes du même navire.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Poste {
    /// Place le long du navire (milieu de l'embarcation).
    pub bord: Pos,
    /// Cap du navire (radians depuis l'est).
    pub cap: f32,
    /// Point de débarquement, décalé en travers de la route.
    pub greve: Pos,
}

/// Postes des navettes en cours, par numéro d'embarcation : celles d'un même navire se
/// partagent ses deux bords, tribord d'abord, puis se suivent le long de la coque. Une navette
/// dont le navire n'est pas à flot n'en a pas.
pub fn postes<'a>(
    catalogue: &Catalogue,
    navires: impl Iterator<Item = (&'a Navire, &'a Nage, &'a OrdreNavire)>,
) -> BTreeMap<u32, Poste> {
    let liste: Vec<_> = navires.collect();
    let mut navettes: BTreeMap<u32, Vec<(u32, &TypeNavire, Pos)>> = BTreeMap::new();
    for (n, _, o) in &liste {
        if let (OrdreNavire::Navette(x), Some(t)) = (o, catalogue.navire(n.genre)) {
            navettes.entry(x.navire).or_default().push((n.numero, t, x.plage));
        }
    }
    let mut postes = BTreeMap::new();
    if navettes.is_empty() {
        return postes;
    }
    for (n, nage, _) in &liste {
        let (Some(mut v), Some(t)) = (navettes.remove(&n.numero), catalogue.navire(n.genre)) else { continue };
        v.sort_unstable_by_key(|x| x.0);
        let dir = [nage.cap.cos(), nage.cap.sin()];
        let total = v.len() as f32;
        for (k, (numero, e, plage)) in v.into_iter().enumerate() {
            let pas = e.longueur + ECART_LE_LONG;
            let rangs = ((t.longueur * 0.8 / pas) as usize).max(1);
            let bord = if k % 2 == 0 { -1.0 } else { 1.0 };
            let lateral = bord * ((t.largeur + e.largeur) / 2.0 + BORD_A_BORD);
            let long = ((k / 2 % rangs) as f32 - (rangs - 1) as f32 / 2.0) * pas;
            let place = nage.pos.offset([dir[0] * long - dir[1] * lateral, dir[1] * long + dir[0] * lateral]);
            // Côte à côte à la grève, en travers de la route du navire à la grève.
            let v = nage.pos.vector_to(plage);
            let d = v[0].hypot(v[1]).max(1.0);
            let ecart = (k as f32 - (total - 1.0) / 2.0) * ECART_REJOINDRE;
            let greve = plage.offset([-v[1] / d * ecart, v[0] / d * ecart]);
            postes.insert(numero, Poste { bord: place, cap: nage.cap, greve });
        }
    }
    postes
}

/// Écart d'angle de `cap` à `voulu`, dans [-π, π).
fn ecart_angle(voulu: f32, cap: f32) -> f32 {
    (voulu - cap + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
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
    let postes = postes(&catalogue, navires.iter());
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
            OrdreNavire::Navette(x) => postes.get(&n.numero).map(|p| match x.etape {
                EtapeNavette::VersNavire | EtapeNavette::Chargement => p.bord,
                EtapeNavette::VersPlage => p.greve,
                // Droit devant, jusqu'au fond : la grève avance et recule avec la marée.
                EtapeNavette::Dechargement => nage.pos.offset([nage.cap.cos() * 1000.0, nage.cap.sin() * 1000.0]),
            }),
        };
        let vitesse_max = match **ordre {
            OrdreNavire::Navette(Navette { etape: EtapeNavette::Dechargement, .. }) => t.vitesse.min(VITESSE_ECHOUAGE),
            _ => t.vitesse,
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
            // Bord à bord : elle s'aligne sur le navire.
            if let (OrdreNavire::Navette(_), Some(p)) = (&**ordre, postes.get(&n.numero)) {
                let pas = t.virage * DT;
                let cap = nage.cap + ecart_angle(p.cap, nage.cap).clamp(-pas, pas);
                nage.cap = cap.rem_euclid(std::f32::consts::TAU);
            }
            continue;
        }
        // Virage borné vers le point.
        let voulu = v[1].atan2(v[0]);
        let ecart = ecart_angle(voulu, nage.cap);
        let pas = t.virage * DT;
        nage.cap = (nage.cap + ecart.clamp(-pas, pas)).rem_euclid(std::f32::consts::TAU);
        // Il n'avance que le cap à peu près sur le point (moins de 60° d'écart) : il vire d'abord.
        let vitesse =
            if ecart.abs() < std::f32::consts::FRAC_PI_3 { vitesse_max.min(distance / FREINAGE) } else { 0.0 };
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

/// Places de mise à terre devant l'étrave d'une embarcation échouée : les cases praticables à
/// pied et **découvertes** les plus proches, à moins de [`PORTEE_DEBARQUEMENT`], libres de ce
/// qui y est déjà ; les véhicules d'abord, à leur écart. Faute de place, une unité n'en a pas :
/// elle reste à bord.
pub struct Greve<'a, 'w, 's> {
    /// Tiles actives.
    pub actives: &'a TilesActives,
    /// Leur contenu.
    pub tiles: &'a Query<'w, 's, &'static TileActive>,
}

impl Greve<'_, '_, '_> {
    /// Passage de la case où est `p` (`None` : hors des tiles actives), et sa case.
    fn case_de(&self, p: Pos) -> Option<(&Terrain, usize)> {
        let t = &self.tiles.get(*self.actives.0.get(&p.tile)?).ok()?.terrain;
        Some((t, case(p.local)?))
    }

    /// Cases à moins de `portee` de l'étrave qu'on peut fouler, la plus proche d'abord.
    fn decouvertes(&self, etrave: Pos, cap: f32, portee: f32) -> impl Iterator<Item = (Pos, &Terrain, usize)> {
        let devant = etrave.offset([cap.cos() * DEVANT, cap.sin() * DEVANT]).normalized();
        // Centre de la case de `devant` : toutes les places sont des centres de case.
        let centre = |x: f32| ((x + 500.0) / CASE).floor() * CASE - 500.0 + CASE / 2.0;
        let o = Pos { tile: devant.tile, local: [centre(devant.local[0]), centre(devant.local[1])] };
        let rayon = ((portee + DEVANT) / CASE) as i32;
        beta1_common::formation::cases(cap_octet(cap), rayon).into_iter().filter_map(move |(i, j)| {
            let p = o.offset([i as f32 * CASE, j as f32 * CASE]).normalized();
            if p.distance(etrave) > portee {
                return None;
            }
            let (t, k) = self.case_de(p)?;
            let passage = t.passage(k % GRID, k / GRID);
            (passage & P_PIETON != 0 && passage & P_EAU == 0).then_some((p, t, k))
        })
    }

    /// Place de chaque unité `unites` (numéro, véhicule), rangées par numéro en sortie ;
    /// `pris` : ce qui est déjà au sol autour (position, véhicule).
    pub fn places(&self, etrave: Pos, cap: f32, unites: &[(u32, bool)], pris: &[(Pos, bool)]) -> Vec<(u32, Pos)> {
        let ecart = |a: bool, b: bool| if a || b { ECART_VEHICULE } else { ECART_FANTASSIN };
        let cases: Vec<Pos> = self.decouvertes(etrave, cap, PORTEE_DEBARQUEMENT).map(|(p, ..)| p).collect();
        let mut occupees: Vec<(Pos, bool)> =
            pris.iter().copied().filter(|(p, _)| p.distance(etrave) <= PORTEE_DEBARQUEMENT + ECART_VEHICULE).collect();
        let mut places = Vec::with_capacity(unites.len());
        for vehicule in [true, false] {
            let mut libres = cases.iter();
            for &(n, _) in unites.iter().filter(|u| u.1 == vehicule) {
                let libre = |p: &&Pos| occupees.iter().all(|&(q, v)| p.distance(q) >= ecart(vehicule, v) - 0.01);
                let Some(&p) = libres.by_ref().find(libre) else { break };
                occupees.push((p, vehicule));
                places.push((n, p));
            }
        }
        places.sort_unstable_by_key(|x| x.0);
        places
    }

    /// Où poser des stocks débarqués : la terre ferme la plus proche, hors de l'estran (la marée
    /// n'y vient pas), à moins de [`PORTEE_STOCKS`] ; à défaut, la case découverte la plus proche.
    pub fn place_stocks(&self, etrave: Pos, cap: f32) -> Option<Pos> {
        let mut estran_proche = None;
        for (p, t, k) in self.decouvertes(etrave, cap, PORTEE_STOCKS) {
            let estran = t
                .relief
                .as_ref()
                .and_then(|r| altitude_case(r, k))
                .is_some_and(|a| t.estran.binary_search_by_key(&(a, k as u32), |c| (c.altitude, c.case)).is_ok());
            if !estran {
                return Some(p);
            }
            estran_proche.get_or_insert(p);
        }
        estran_proche
    }
}

/// Étrave d'un navire.
pub fn etrave(nage: &Nage, t: &TypeNavire) -> Pos {
    nage.pos.offset([nage.cap.cos() * t.longueur / 2.0, nage.cap.sin() * t.longueur / 2.0])
}

/// `Debarquer` : un navire à radier met ses embarcations à l'eau derrière sa poupe, en
/// travers de son cap ; une embarcation échouée débarque ses unités devant son étrave, sur
/// les cases découvertes à portée ([`Greve`]). L'ordre fait, il tient.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn debarquer(
    catalogue: Res<Catalogue>,
    actives: Res<TilesActives>,
    tiles: Query<&'static TileActive>,
    mut navires: Query<(&Navire, Option<&Nage>, &mut OrdreNavire), Without<Embarquee>>,
    embarquees: Query<(Entity, &Navire, &Embarquee)>,
    a_bord: Query<(&Unite, &ABord)>,
    au_sol: Query<(&Unite, &Mobile)>,
    (mut sortie, mut a_terre): (MessageWriter<Debarque>, MessageWriter<MiseATerre>),
    mut commands: Commands,
) {
    let mut liste: Vec<_> = navires.iter_mut().filter(|(_, _, o)| **o == OrdreNavire::Debarquer).collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    let vehicule = |u: &Unite| catalogue.unite(u.genre).is_some_and(|t| t.vehicule.is_some());
    let greve = Greve { actives: &actives, tiles: &tiles };
    let mut pris: Option<Vec<(Pos, bool)>> = None;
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
        let unites: Vec<(u32, bool)> =
            a_bord.iter().filter(|(_, b)| b.vehicule == n.numero).map(|(u, _)| (u.numero, vehicule(u))).collect();
        if unites.is_empty() {
            continue;
        }
        let pris = pris.get_or_insert_with(|| au_sol.iter().map(|(u, m)| (m.pos, vehicule(u))).collect());
        let places = greve.places(etrave(nage, t), nage.cap, &unites, pris);
        for &(unite, pos) in &places {
            sortie.write(Debarque { unite, pos });
            a_terre.write(MiseATerre { unite });
        }
        info!("navire {} : {} unités débarquées sur {}", n.numero, places.len(), unites.len());
    }
}

/// Type des lectures d'un navire pour l'état envoyé au client.
pub type VueNavire = (&'static Navire, &'static Nage, &'static OrdreNavire, &'static Cale);

/// Un navire tel que le client le voit ; `a_bord` : (unités, embarcations) à son bord.
pub fn navire_vu(
    catalogue: &Catalogue,
    (n, nage, o, cale): (&Navire, &Nage, &OrdreNavire, &Cale),
    a_bord: (usize, usize),
) -> NavireVue {
    NavireVue {
        numero: n.numero,
        genre: n.genre.0,
        pos: nage.pos,
        cap: cap_octet(nage.cap),
        echoue: nage.echoue,
        but: match *o {
            OrdreNavire::Rejoindre { but } => Some(but),
            OrdreNavire::Navette(x) if x.etape >= EtapeNavette::VersPlage => Some(x.plage),
            _ => None,
        },
        patrouille: match *o {
            OrdreNavire::Patrouiller { circuit, .. } => Some(circuit),
            _ => None,
        },
        unites: a_bord.0.min(usize::from(u16::MAX)) as u16,
        embarcations: a_bord.1.min(255) as u8,
        tonnes: (cale.masse(catalogue) / 1000.0).ceil() as u32,
        rang: n.rang,
        navette: match *o {
            OrdreNavire::Navette(x) => Some(NavetteVue { navire: x.navire, etape: x.etape }),
            _ => None,
        },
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
