//! Marche des navires à flot (phase Mouvement) : cap sur le point que veut leur ordre, virage borné, file, arrêt devant la
//! mer trop peu profonde, échouage d'une embarcation, bruit des moteurs.

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;

use bevy::prelude::*;

use beta1_common::catalogue::TypeNavire;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::EtapeNavette;

use super::avaries::Coque;
use super::soutes::Soutes;
use super::{Nage, Navette, Navire, OrdreNavire, PERIODE, PROFOND, profondeur};
use crate::aeronefs::BruitRotor;
use crate::app::{DT, Tick};
use crate::catalogue::Catalogue;
use crate::commandement::Organigramme;
use crate::commandement::constitues::Appartenance;
use crate::meteo::Horloge;
use crate::navigation::carte::Nature;
use crate::navigation::postes::postes;
use crate::navigation::{Carte, Poste, RouteMer};
use crate::tiles::{ActiverTile, Donnees, PERIODE_DEMANDE, TileActive, TilesActives, hauteur_maree};

/// Distance sous laquelle le point est atteint (m).
const ARRIVEE: f32 = 5.0;
/// Il ralentit à l'approche : sa vitesse est au plus la distance au point divisée par cela (s).
const FREINAGE: f32 = 20.0;
/// Sur le circuit à moins de cela du point courant (m), il avance sur le circuit.
const SUR_LE_CIRCUIT: f32 = 60.0;
/// Vitesse d'une navette qui cherche à s'échouer (m/s).
const VITESSE_ECHOUAGE: f32 = 3.0;
/// En file, un navire garde cette distance à celui qui le précède, en longueurs moyennes des
/// deux ; plus près, il ralentit à [`RALENTIR`] de sa vitesse.
const EN_FILE: f32 = 1.8;
/// Part de sa vitesse que garde un navire qui en suit un autre de trop près : il avance encore,
/// deux navires ne se bloquent jamais l'un l'autre.
const RALENTIR: f32 = 0.3;
/// Distance devant l'étrave où un navire demande déjà la tile côtière (m) : elle est en service
/// quand il y arrive.
const VEILLE: f32 = 400.0;

/// Écart d'angle de `cap` à `voulu`, dans [-π, π).
fn ecart_angle(voulu: f32, cap: f32) -> f32 {
    (voulu - cap + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// Allure (m/s) d'un navire vers un point à `distance` m, à `ecart` de son cap : il vire d'abord s'il en est
/// à 60° ou plus, et freine s'il s'y `arrete`. Jamais plus vite que sur l'arc de cercle qui y mène : sa
/// giration ne suivrait plus, et il tournerait longtemps autour.
fn allure(max: f32, virage: f32, (distance, ecart): (f32, f32), arrete: bool) -> f32 {
    if ecart.abs() >= std::f32::consts::FRAC_PI_3 {
        return 0.0;
    }
    let v = if arrete { max.min(distance / FREINAGE) } else { max };
    v.min(virage * distance / (2.0 * ecart.sin().abs()))
}

/// Un navire en marche, vu par ceux qui le suivent.
#[derive(Debug, Clone, Copy)]
struct Precedent {
    numero: u32,
    pos: Pos,
    dir: [f32; 2],
    longueur: f32,
}

impl Precedent {
    fn de(n: &Navire, x: &Nage, t: &TypeNavire) -> Precedent {
        Precedent { numero: n.numero, pos: x.pos, dir: [x.cap.cos(), x.cap.sin()], longueur: t.longueur }
    }
}

/// Le navire `moi` suit-il de trop près un autre qui va dans son sens ? Celui qui est devant ne
/// s'en soucie pas ; deux navires qui se croisent non plus.
fn suit_de_trop_pres(moi: &Precedent, autres: &[Precedent]) -> bool {
    autres.iter().any(|x| {
        let v = moi.pos.vector_to(x.pos);
        let d = v[0].hypot(v[1]);
        let devant = v[0] * moi.dir[0] + v[1] * moi.dir[1];
        let meme_sens = x.dir[0] * moi.dir[0] + x.dir[1] * moi.dir[1] > 0.5;
        // À la même hauteur, le plus petit numéro passe devant.
        let precede = devant > d * 0.4 || devant.abs() <= d * 0.4 && d < moi.longueur && x.numero < moi.numero;
        x.numero != moi.numero && meme_sens && precede && d < (moi.longueur + x.longueur) / 2.0 * EN_FILE
    })
}

/// Le point que vise un navire ce tick ; `None` : il stoppe, ou attend sa route.
fn point_voulu(
    ordre: &OrdreNavire,
    nage: &mut Nage,
    t: &TypeNavire,
    route: &RouteMer,
    poste: Option<&Poste>,
) -> Option<Pos> {
    let prochain = route.pas.front().map(|p| p.pos);
    match *ordre {
        OrdreNavire::Tenir | OrdreNavire::Debarquer | OrdreNavire::MettreATerre { .. } | OrdreNavire::Feu(_) => None,
        OrdreNavire::Rejoindre { .. } => prochain,
        OrdreNavire::Patrouiller { circuit, depart } => {
            if nage.circuit != Some((circuit, depart)) {
                nage.circuit = Some((circuit, depart));
                nage.avance = depart;
            }
            if nage.pos.distance(circuit.point(nage.avance)) < SUR_LE_CIRCUIT {
                nage.avance += t.vitesse * DT / circuit.longueur();
            }
            // De loin, par la route jusqu'au circuit ; puis le circuit lui-même.
            let p = circuit.point(nage.avance);
            if nage.pos.distance(p) > crate::navigation::PRES_DU_CIRCUIT { prochain } else { Some(p) }
        }
        OrdreNavire::Navette(x) => poste.and_then(|p| match x.etape {
            // Le dernier point est le poste lui-même, qui bouge avec le navire.
            EtapeNavette::VersNavire | EtapeNavette::AuNavire => {
                prochain.map(|q| if route.pas.len() == 1 { p.bord } else { q })
            }
            EtapeNavette::VersPlage => prochain.map(|q| if route.pas.len() == 1 { p.greve } else { q }),
            // Droit devant, jusqu'au fond : la grève avance et recule avec la marée.
            EtapeNavette::ATerre => Some(nage.pos.offset([nage.cap.cos() * 1000.0, nage.cap.sin() * 1000.0])),
        }),
    }
}

/// Allure de chaque groupe naval qui fait route (D-01) : celle du plus lent de ceux qui suivent son ordre, pour arriver
/// ensemble. En haute mer, chacun va à la sienne.
fn allures<'a>(
    catalogue: &Catalogue,
    organigramme: &Organigramme,
    navires: impl Iterator<Item = (&'a Navire, &'a OrdreNavire, Option<&'a Appartenance>, &'a Coque)>,
) -> BTreeMap<u32, f32> {
    let mut v: BTreeMap<u32, f32> = BTreeMap::new();
    for (n, o, a, coque) in navires {
        let naval = |a: &&Appartenance| organigramme.suit(n.numero) && organigramme.navale(a.formation);
        if let (OrdreNavire::Rejoindre { .. }, Some(a)) = (o, a.filter(naval))
            && let Some(t) = catalogue.navire(n.genre)
        {
            let vitesse = coque.vitesse(t);
            v.entry(a.formation).and_modify(|x| *x = x.min(vitesse)).or_insert(vitesse);
        }
    }
    v
}

/// Un navire à flot, ce qui le fait avancer, et son groupe naval.
type EnRoute = (
    &'static Navire,
    &'static mut Nage,
    &'static mut OrdreNavire,
    &'static RouteMer,
    &'static mut Soutes,
    Option<&'static Appartenance>,
    &'static Coque,
);

/// Profondeur de la mer à ce tick, et les tiles qu'il faut en service pour la connaître.
struct Sonde<'a, 'w, 's> {
    tick: u64,
    horloge: &'a Horloge,
    donnees: &'a Donnees,
    carte: &'a Carte,
    actives: &'a TilesActives,
    tiles: &'a Query<'w, 's, &'static TileActive>,
    /// Hauteur d'eau par tile, calculée une fois par tick.
    hauteurs: BTreeMap<TileId, i32>,
    /// Celles qui manquent, et toutes celles qu'on lit, une fois par seconde : leur bail court tant qu'on y navigue (A-01).
    demandees: BTreeSet<TileId>,
}

impl Sonde<'_, '_, '_> {
    /// Profondeur en `p` (cm) ; `None` : de la terre, ou une tile qui n'est pas encore en service.
    fn eau(&mut self, p: Pos) -> Option<i32> {
        let p = p.normalized();
        // Au large, rien à lire : les tiles de pleine mer n'ont pas besoin d'être actives.
        if self.carte.0.nature(p.tile) == Nature::Large {
            return Some(PROFOND);
        }
        let tile = self.actives.0.get(&p.tile).and_then(|&e| self.tiles.get(e).ok());
        if tile.is_none() || self.tick.is_multiple_of(PERIODE_DEMANDE) {
            self.demandees.insert(p.tile);
        }
        let terrain = &tile?.terrain;
        let maree = || hauteur_maree(self.donnees.0.as_deref(), self.horloge, self.tick, p.tile).unwrap_or(0);
        let h = *self.hauteurs.entry(p.tile).or_insert_with(maree);
        profondeur(terrain, p.local, h, self.carte.0.fleuve(p.tile))
    }

    /// La tile de `p` est en service.
    fn connait(&self, p: Pos) -> bool {
        self.actives.0.contains_key(&p.normalized().tile)
    }
}

/// Vitesse que son ordre laisse à un navire qui en est capable de `vitesse` (m/s) : lente pour s'échouer, celle de son
/// groupe pour faire route avec lui.
fn vitesse_ordonnee(ordre: &OrdreNavire, vitesse: f32, du_groupe: Option<f32>) -> f32 {
    match ordre {
        OrdreNavire::Navette(Navette { etape: EtapeNavette::ATerre, .. }) => vitesse.min(VITESSE_ECHOUAGE),
        OrdreNavire::Rejoindre { .. } => du_groupe.map_or(vitesse, |x| x.min(vitesse)),
        _ => vitesse,
    }
}

/// Vire vers le cap `voulu`, d'un tick de giration au plus ; rend l'écart qu'il y avait.
fn virer(nage: &mut Nage, voulu: f32, virage: f32) -> f32 {
    let ecart = ecart_angle(voulu, nage.cap);
    let pas = virage * DT;
    nage.cap = (nage.cap + ecart.clamp(-pas, pas)).rem_euclid(TAU);
    ecart
}

/// Le navire est au point qu'il visait : il stoppe, et son ordre de rejoindre est fini. Bord à bord, une embarcation
/// s'aligne sur le navire.
fn arriver(nage: &mut Nage, ordre: &mut Mut<OrdreNavire>, virage: f32, poste: Option<&Poste>) {
    nage.vitesse = 0.0;
    match (**ordre, poste) {
        (OrdreNavire::Rejoindre { .. }, _) => **ordre = OrdreNavire::Tenir,
        (OrdreNavire::Navette(_), Some(p)) => {
            virer(nage, p.cap, virage);
        }
        _ => {}
    }
}

/// Avance d'un tick à `vitesse` si la mer porte devant l'étrave ; sinon il s'arrête là. Une embarcation contre la grève
/// (eau trop basse ou terre, pas une tile en attente) est échouée.
fn avancer(nage: &mut Nage, t: &TypeNavire, vitesse: f32, sonde: &mut Sonde) -> bool {
    let dir = [nage.cap.cos(), nage.cap.sin()];
    let avance = vitesse * DT;
    let etrave = nage.pos.offset([dir[0] * (t.longueur / 2.0 + avance), dir[1] * (t.longueur / 2.0 + avance)]);
    // Veille devant l'étrave : la tile côtière suivante, demandée avant d'y être.
    if vitesse > 0.0 && sonde.tick.is_multiple_of(PERIODE) {
        sonde.eau(etrave.offset([dir[0] * VEILLE, dir[1] * VEILLE]));
    }
    let tirant = (t.tirant_eau * 100.0).round() as i32;
    let porte = sonde.eau(etrave).is_some_and(|d| d >= tirant);
    if porte {
        nage.pos = nage.pos.offset([dir[0] * avance, dir[1] * avance]);
    }
    nage.vitesse = if porte { vitesse } else { 0.0 };
    nage.echoue = !porte && t.embarcation && vitesse > 0.0 && sonde.connait(etrave);
    porte
}

/// Mouvement des navires à flot, par numéro : cap sur le prochain point de la route, virage
/// borné, arrêt devant la mer trop peu profonde (échouage d'une embarcation), bruit des moteurs.
#[allow(clippy::too_many_arguments)]
pub(super) fn naviguer(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    horloge: Res<Horloge>,
    donnees: Res<Donnees>,
    actives: Res<TilesActives>,
    tiles: Query<&'static TileActive>,
    carte: Res<Carte>,
    organigramme: Res<Organigramme>,
    mut navires: Query<EnRoute>,
    mut activer: MessageWriter<ActiverTile>,
    mut bruit: MessageWriter<BruitRotor>,
) {
    let postes = postes(&catalogue, navires.iter().map(|(n, x, o, ..)| (n, x, o)));
    let allures = allures(&catalogue, &organigramme, navires.iter().map(|(n, _, o, _, _, a, c)| (n, o, a, c)));
    let mut liste: Vec<_> = navires.iter_mut().collect();
    liste.sort_unstable_by_key(|(n, ..)| n.numero);
    // Navires en marche au début du tick (les engins de débarquement se faufilent).
    let en_marche: Vec<Precedent> = liste
        .iter()
        .filter(|(_, x, ..)| x.vitesse > 0.0)
        .filter_map(|(n, x, ..)| {
            let t = catalogue.navire(n.genre).filter(|t| !t.embarcation)?;
            Some(Precedent::de(n, x, t))
        })
        .collect();
    let mut sonde = Sonde {
        tick: tick.0,
        horloge: &horloge,
        donnees: &donnees,
        carte: &carte,
        actives: &actives,
        tiles: &tiles,
        hauteurs: BTreeMap::new(),
        demandees: BTreeSet::new(),
    };
    for (n, nage, ordre, route, soutes, groupe, coque) in &mut liste {
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let poste = postes.get(&n.numero);
        let cible = point_voulu(ordre, nage, t, route, poste);
        let vitesse = coque.vitesse(t);
        let du_groupe = groupe.filter(|_| organigramme.suit(n.numero)).and_then(|a| allures.get(&a.formation));
        let vitesse_max = vitesse_ordonnee(ordre, vitesse, du_groupe.copied());
        if !matches!(**ordre, OrdreNavire::Patrouiller { .. }) && nage.circuit.is_some() {
            nage.circuit = None;
        }
        // À sec, il s'arrête et garde son ordre.
        let moteurs = t.propulsion.as_ref();
        let Some(cible) = cible.filter(|_| vitesse > 0.0 && !soutes.a_sec(moteurs)) else {
            nage.vitesse = 0.0;
            continue;
        };
        let v = nage.pos.vector_to(cible);
        let distance = (v[0] * v[0] + v[1] * v[1]).sqrt();
        // Sur un point intermédiaire, il ne s'arrête pas : seul le dernier est une arrivée.
        let dernier = route.pas.len() <= 1 || !matches!(**ordre, OrdreNavire::Rejoindre { .. });
        if distance < ARRIVEE && dernier {
            arriver(nage, ordre, t.virage, poste);
            continue;
        }
        let ecart = virer(nage, v[1].atan2(v[0]), t.virage);
        let vitesse = allure(vitesse_max, t.virage, (distance, ecart), route.pas.len() <= 1);
        let gene = !t.embarcation && suit_de_trop_pres(&Precedent::de(n, nage, t), &en_marche);
        let vitesse = if gene { vitesse * RALENTIR } else { vitesse };
        if avancer(nage, t, vitesse, &mut sonde) {
            soutes.bruler(moteurs, f64::from(vitesse * DT));
        } else if nage.echoue && matches!(**ordre, OrdreNavire::Rejoindre { .. }) {
            **ordre = OrdreNavire::Tenir;
        }
        if nage.vitesse > 0.0 && tick.0.is_multiple_of(PERIODE) && t.portee_bruit > 0.0 {
            bruit.write(BruitRotor { de: nage.pos, portee: t.portee_bruit });
        }
    }
    activer.write_batch(sonde.demandees.into_iter().map(ActiverTile));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chacun_a_sa_place_dans_la_file() {
        let o = Pos::new(100, 6800, 0.0, 0.0);
        let n = |numero, x, y, cap: f32| Precedent {
            numero,
            pos: o.offset([x, y]),
            dir: [cap.cos(), cap.sin()],
            longueur: 185.0,
        };
        // Deux navires vers l'est : celui de derrière ralentit, pas celui de devant.
        let file = [n(1, 0.0, 0.0, 0.0), n(2, 250.0, 20.0, 0.0)];
        assert!(suit_de_trop_pres(&file[0], &file) && !suit_de_trop_pres(&file[1], &file));
        // Assez loin, en sens contraire ou en route parallèle : chacun sa vitesse.
        assert!(!suit_de_trop_pres(&n(1, 0.0, 0.0, 0.0), &[n(2, 400.0, 0.0, 0.0)]));
        assert!(!suit_de_trop_pres(&n(1, 0.0, 0.0, 0.0), &[n(2, 250.0, 0.0, std::f32::consts::PI)]));
        assert!(!suit_de_trop_pres(&n(1, 0.0, 0.0, 0.0), &[n(2, 0.0, 300.0, 0.0)]));
        // Bord à bord : un seul cède.
        let bord = [n(1, 0.0, 0.0, 0.0), n(2, 0.0, 60.0, 0.0)];
        assert!(!suit_de_trop_pres(&bord[0], &bord) && suit_de_trop_pres(&bord[1], &bord));
    }

    /// Un ferry (0,8° par seconde) rejoint un point tout proche, quel que soit son cap de départ : le temps
    /// de virer, puis celui d'y aller, sans tourner autour.
    #[test]
    fn un_point_proche_se_rejoint_sans_tourner_autour() {
        let (virage, max) = (0.8f32.to_radians(), 12.2);
        for but in [100.0f32, 725.0] {
            for depart in [0.0f32, 30.0, 60.0, 90.0, 180.0] {
                let (mut p, mut cap, mut t) = ([0.0f32; 2], depart.to_radians(), 0.0f32);
                loop {
                    let v = [but - p[0], -p[1]];
                    let distance = v[0].hypot(v[1]);
                    if distance < ARRIVEE {
                        break;
                    }
                    let ecart = ecart_angle(v[1].atan2(v[0]), cap);
                    cap += ecart.clamp(-virage * DT, virage * DT);
                    let avance = allure(max, virage, (distance, ecart), true) * DT;
                    p = [p[0] + cap.cos() * avance, p[1] + cap.sin() * avance];
                    t += DT;
                    assert!(t < 400.0, "à {but} m, cap {depart}° : encore à {distance} m");
                }
            }
        }
    }
}
