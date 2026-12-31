//! Croisement et dépassement (SYSTEMES, véhicules) : deux véhicules en marche ne se traversent pas.
//!
//! Sans circulation, un véhicule roule au milieu de la chaussée, là où les épaves laissent passer. Il s'en écarte le temps
//! d'une rencontre : son **écart** ([`Trajet::ecart`]) à droite de l'axe rejoint peu à peu l'écart voulu
//! ([`Trajet::serre`]), que ce module décide à chaque tick ([`regler`]) et que le déplacement suit ([`glisser`]), selon
//! l'allure qu'il garde vraiment : un véhicule qui freine s'écarte moins vite, et sait toujours où est son axe.
//!
//! - **De face** : chacun serre à droite, de sa demi-largeur et de la moitié du jeu, plus la moitié de ce qui sépare
//!   leurs deux axes là où ils se rencontreront. Deux colonnes se croisent ainsi sans ralentir. Celui dont la droite est
//!   prise (mur, eau, épave, véhicule arrêté) ou qui va trop lentement pour s'écarter à temps reste sur l'axe, et l'autre
//!   s'écarte pour deux. On passe à droite : chaque rencontre demande un écart, le plus grand convient à toutes. Une seule
//!   exception, hors des routes : deux axes assez loin l'un de l'autre pour se croiser par la gauche, quand il n'est plus
//!   temps de changer de côté ; chacun garde alors le sien, même pour un troisième.
//! - **Dans le même sens** : le plus rapide double par la gauche si elle est libre et si personne n'arrive en face ; le
//!   plus lent serre à droite. Sinon, il suit. Les véhicules d'une même colonne se suivent sans se doubler
//!   ([`super::colonne`]).
//! - **De travers** (carrefour) : celui du plus grand numéro laisse passer l'autre.
//! - **À pied** : on s'écarte de devant un véhicule en marche ([`laisser_passer`]).
//!
//! Quand aucun des deux ne peut s'écarter (chemin creux, pont étroit), ils se traversent encore : personne ne reste bloqué.
//!
//! Tout se décide sur ce que chacun était au début du calcul : le résultat ne dépend pas de l'ordre des véhicules, qui
//! décident donc tous à la fois, sur les threads de la simulation.

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use bevy::ecs::batching::BatchingStrategy;
use bevy::prelude::*;
use bevy::utils::Parallel;

use beta1_common::geo::Pos;

use super::colonne::{Colonne, FREINAGE, Gabarit};
use super::evitement::{ARRET, DEVANT, Index, LOT, MARGE, Obstacle, distance_segment, norme, point_a, ranger};
use super::{Attelages, AuSol, Intention, Mobile, PASSAGE, Trajet, Unite, praticable, vers};
use crate::app::DT;
use crate::catalogue::Catalogue;
use crate::paquets::en_parallele;
use crate::routes::grille::absolue;
use crate::sante::Sante;
use crate::tiles::{TileActive, TilesActives};

/// Vitesse à laquelle un véhicule s'écarte de l'axe de son trajet, ou y revient, au plus (m/s).
const VITESSE_ECART: f32 = 1.5;
/// La même, en part de son allure : au pas, il braque peu ; à l'arrêt, il ne glisse pas de côté.
const BRAQUAGE: f32 = 0.2;
/// Plus lent que cela, un véhicule ne s'écarte pas à temps : l'autre le fait pour deux (m/s).
const LENT: f32 = 2.0;
/// On se prépare à croiser quelqu'un ce temps à l'avance (s) : assez pour être déjà à son écart, et droit sur sa route,
/// quand il arrive, même de loin à côté de l'axe.
const ANTICIPE: f32 = 8.0;
/// Part de ce qu'ils peuvent s'écarter d'ici là que deux véhicules comptent faire pour changer de côté.
const SURETE: f32 = 0.8;
/// Deux axes plus loin l'un de l'autre que cela, en plus des largeurs, ne se gênent jamais (m).
const A_COTE: f32 = 12.0;
/// Pour suivre, laisser passer et juger le bas-côté, on regarde ce temps devant soi (s).
const PREVOIR: f32 = 4.0;
/// Vitesse la plus haute qu'on suppose à celui qui arrive (m/s) : il borne la distance où on le cherche.
const VITESSE_MAX: f32 = 25.0;
/// Au bout de son trajet, un véhicule est sur l'axe (m).
const FIN: f32 = 15.0;
/// On ne se met à doubler que s'il fait gagner cela (m/s).
const GAIN: f32 = 2.0;
/// Part de son allure que garde celui qui doublait quand quelqu'un arrive : il se laisse dépasser.
const RABAT: f32 = 0.3;
/// Pour doubler, on regarde au plus à cette distance si quelqu'un arrive (m).
const VUE_DOUBLER: f32 = 400.0;
/// Cosinus de l'angle au-delà duquel deux véhicules vont dans le même sens ; en deçà de son opposé, ils se font face.
const MEME_SENS: f32 = 0.5;
/// Pas d'examen du bas-côté le long de la route (m).
const PAS_LIBRE: f32 = 3.0;
/// À pied, on s'écarte d'un véhicule ce temps avant qu'il ne soit là (s), à cette distance de son flanc (m).
const PIETON: (f32, f32) = (1.5, 0.8);
/// Côté des cases où l'on dit qu'un véhicule roule (m) : à pied, on ne cherche de qui s'écarter que dans la sienne et ses
/// voisines. Bien plus que la distance où un véhicule fait s'écarter quelqu'un.
const CASE_ROULANT: f64 = 100.0;

/// Côté des cellules où l'on cherche qui l'on va rencontrer (m) : de grandes, on regarde à des centaines de mètres.
const CELLULE_LOIN: f64 = 200.0;
/// Véhicules en marche en deçà desquels un seul thread les fait décider.
const SEUIL: usize = 16;

/// À droite de la direction `d`.
fn droite(d: [f32; 2]) -> [f32; 2] {
    [d[1], -d[0]]
}

fn produit(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn ajoute(a: [f32; 2], d: [f32; 2], k: f32) -> [f32; 2] {
    [a[0] + d[0] * k, a[1] + d[1] * k]
}

/// Vitesse à laquelle on s'écarte de l'axe en roulant à `vitesse` (m/s).
fn braquer(vitesse: f32) -> f32 {
    (vitesse * BRAQUAGE).min(VITESSE_ECART)
}

/// Direction de l'axe et longueur qui y reste, pour qui est à `ecart` m à sa droite et voit en `w` le point de l'axe où
/// il va.
fn axe(w: [f32; 2], ecart: f32) -> ([f32; 2], f32) {
    let d = norme(w);
    let a = (d * d - ecart * ecart).max(0.0).sqrt();
    let v = [a * w[0] + ecart * w[1], a * w[1] - ecart * w[0]];
    let n = norme(v);
    if n < 1e-6 { ([1.0, 0.0], 0.0) } else { ([v[0] / n, v[1] / n], a) }
}

/// Retire les pas franchis : atteints, ou passés à leur hauteur à l'écart de l'axe. Le trajet n'est marqué changé (et
/// relu par le réseau) que s'il change.
pub(super) fn franchir(t: &mut Mut<Trajet>, pos: Pos) {
    let franchi = |t: &Trajet| {
        t.pas.front().is_some_and(|p| {
            let w = pos.vector_to(p.pos);
            norme(w) < PASSAGE || t.ecart != 0.0 && axe(w, t.ecart).1 < PASSAGE
        })
    };
    while t.pas.len() > 1 && franchi(t) {
        t.franchir();
    }
}

/// Il arrive au bout de son trajet, à `w` de lui : il revient sur l'axe.
fn au_bout(t: &Trajet, w: [f32; 2]) -> bool {
    t.pas.len() == 1 && norme(w) < FIN
}

/// Vitesse vers `p`, prochain pas de `t`, à `vitesse` au plus, le long de l'axe ; [`glisser`] y ajoute de quoi rejoindre
/// l'écart voulu.
pub(super) fn vers_le_pas(t: &mut Mut<Trajet>, m: &Mobile, p: Pos, vitesse: f32) -> [f32; 2] {
    if t.ecart == 0.0 && t.serre == 0.0 {
        return vers(m.pos, p, vitesse);
    }
    let w = m.pos.vector_to(p);
    let (direction, reste) = axe(w, t.ecart);
    if au_bout(t, w) && reste < 1.0 {
        t.ecart = 0.0;
        return vers(m.pos, p, vitesse);
    }
    let v = vitesse.min(reste / DT);
    direction.map(|x| x * v)
}

/// Avance l'écart de `t` d'un tick vers celui qu'il veut, et rend la vitesse de côté qui le fait. Au moment du
/// déplacement : la colonne, les gênes et les rencontres ont réduit la marche, jamais ce qui l'écarte de son axe.
pub(super) fn glisser(t: &mut Mut<Trajet>, m: &Mobile) -> [f32; 2] {
    let Some(p) = t.pas.front().filter(|_| t.ecart != 0.0 || t.serre != 0.0) else { return [0.0; 2] };
    let w = m.pos.vector_to(p.pos);
    let voulu = if au_bout(t, w) { 0.0 } else { t.serre };
    let pas = braquer(norme(m.vitesse)) * DT;
    let d = (voulu - t.ecart).clamp(-pas, pas);
    if d == 0.0 {
        return [0.0; 2];
    }
    let (direction, _) = axe(w, t.ecart);
    t.ecart += d;
    droite(direction).map(|x| x * d / DT)
}

/// Un véhicule en route, tel que les autres le voient au début du tick.
struct EnMarche {
    unite: u32,
    pos: Pos,
    /// Direction de l'axe de son trajet.
    sens: [f32; 2],
    /// Sa vitesse, et celle qu'il voudrait (m/s).
    vitesse: f32,
    voulue: f32,
    gabarit: Gabarit,
    colonne: Option<u32>,
    ecart: f32,
    serre: f32,
    /// Longueur qui lui reste (m).
    restant: f32,
    /// L'axe devant lui : points relatifs à lui et longueur cumulée.
    route: Vec<([f32; 2], f32)>,
    /// Il peut s'écarter de sa part à droite : calculé à la première rencontre.
    droite_libre: OnceLock<bool>,
}

impl EnMarche {
    fn new(u: &Unite, m: &Mobile, c: Option<&Colonne>, t: &Trajet, i: &Intention, gabarit: Gabarit) -> EnMarche {
        let vitesse = norme(m.vitesse);
        let (sens, _) = axe(t.pas.front().map_or([1.0, 0.0], |p| m.pos.vector_to(p.pos)), t.ecart);
        let mut route = vec![(ajoute([0.0; 2], droite(sens), -t.ecart), 0.0)];
        let vue = (vitesse + VITESSE_MAX) * ANTICIPE + gabarit.longueur;
        for p in &t.pas {
            let (q, (avant, s)) = (m.pos.vector_to(p.pos), route[route.len() - 1]);
            let s = s + norme(ajoute(q, avant, -1.0));
            route.push((q, s));
            if s >= vue {
                break;
            }
        }
        EnMarche {
            unite: u.numero,
            pos: m.pos,
            sens,
            vitesse,
            voulue: norme(i.vitesse),
            gabarit,
            colonne: c.filter(|c| c.active()).map(|c| c.numero),
            ecart: t.ecart,
            serre: t.serre,
            restant: t.restant(m.pos),
            route,
            droite_libre: OnceLock::new(),
        }
    }

    /// Il roule ; sinon il va partir, et les autres le contournent ([`super::evitement`]).
    fn roule(&self) -> bool {
        self.vitesse >= ARRET
    }

    /// Longueur de l'axe devant lui qui est connue (m).
    fn vue(&self) -> f32 {
        self.route[self.route.len() - 1].1
    }

    /// Ce dont il s'écarte pour croiser ou doubler quand l'autre en fait autant (m).
    fn part(&self) -> f32 {
        (self.gabarit.largeur + MARGE) / 2.0
    }

    /// Où est `p` (relatif à lui) sur son axe : longueur jusqu'à lui (négative derrière), distance à droite de l'axe, et
    /// direction de l'axe à cet endroit.
    fn reperer(&self, p: [f32; 2]) -> (f32, f32, [f32; 2]) {
        let mut mieux = (f32::MAX, (0.0, 0.0, self.sens));
        for (k, w) in self.route.windows(2).enumerate() {
            let ((a, sa), (b, sb)) = (w[0], w[1]);
            let l = sb - sa;
            if l < 1e-3 {
                continue;
            }
            let d = [(b[0] - a[0]) / l, (b[1] - a[1]) / l];
            let ap = ajoute(p, a, -1.0);
            // Derrière lui, l'axe se prolonge tout droit.
            let x = produit(ap, d).clamp(if k == 0 { f32::MIN } else { 0.0 }, l);
            let distance = norme(ajoute(ap, d, -x));
            if distance < mieux.0 {
                mieux = (distance, (sa + x, produit(ap, droite(d)), d));
            }
        }
        mieux.1
    }

    /// `ecart` m à côté de son axe, le passage est libre devant lui : on y roule, et aucun véhicule n'y est arrêté.
    fn libre(&self, ecart: f32, roulable: &impl Fn(Pos) -> bool, arretes: &Index<Obstacle>) -> bool {
        let g = &self.gabarit;
        let loin = self.vitesse * PREVOIR / 2.0 + g.longueur / 2.0;
        let bout = self.vue().min(loin);
        let voisins: Vec<&Obstacle> = arretes.autour(self.pos, loin + 20.0).filter(|o| o.unite != self.unite).collect();
        let n = (bout / PAS_LIBRE).ceil() as u32;
        (0..=n).all(|k| {
            let s = (k as f32 * PAS_LIBRE).min(bout);
            let p = point_a(&self.route, s);
            let (_, _, d) = self.reperer(p);
            let centre = ajoute(p, droite(d), ecart);
            let flanc = ajoute(centre, droite(d), g.rayon().copysign(ecart));
            let gene = |o: &&Obstacle| {
                let (a, b) = o.segment(self.pos);
                distance_segment(centre, a, b) < o.gabarit.rayon() + g.rayon()
            };
            [centre, flanc].iter().all(|&q| roulable(self.pos.offset(q))) && !voisins.iter().any(gene)
        })
    }
}

/// Comment un véhicule en rencontre un autre.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rencontre {
    /// Il arrive en face : longueur d'axe jusqu'à lui, et de combien son axe est à droite du mien là où nous nous
    /// croiserons.
    Face(f32, f32),
    /// Il va dans le même sens : longueur d'axe jusqu'à lui (négative : derrière), distance à droite de l'axe.
    Meme(f32, f32),
    /// Il coupe la route : longueur d'axe jusqu'à son passage.
    Travers(f32),
}

/// Ce que `moi` rencontre en `autre` ; `None` : rien.
fn rencontre(moi: &EnMarche, autre: &EnMarche) -> Option<Rencontre> {
    if moi.colonne.is_some() && moi.colonne == autre.colonne {
        return None;
    }
    let p = moi.pos.vector_to(autre.pos);
    let (s, cote, axe) = moi.reperer(p);
    let longueurs = (moi.gabarit.longueur + autre.gabarit.longueur) / 2.0;
    let largeurs = moi.gabarit.rayon() + autre.gabarit.rayon() + MARGE;
    let cosinus = produit(axe, autre.sens);
    if cosinus < -MEME_SENS {
        let vue = longueurs + DEVANT + (moi.voulue + autre.vitesse) * ANTICIPE;
        if !(-longueurs..vue).contains(&s) {
            return None;
        }
        // Là où nous nous croiserons, de combien mon axe est-il à sa droite, donc le sien à la mienne ?
        let ici = s.max(0.0) * moi.vitesse / (moi.vitesse + autre.vitesse).max(ARRET);
        let (_, entre, _) = autre.reperer(ajoute(point_a(&moi.route, ici), p, -1.0));
        return (entre > -largeurs && entre < largeurs + A_COTE).then_some(Rencontre::Face(s, entre));
    }
    let sur_l_axe = cote.abs() < largeurs + MARGE;
    if cosinus > MEME_SENS {
        let vue = longueurs + DEVANT + moi.vitesse.max(autre.vitesse) * PREVOIR;
        return (sur_l_axe && s.abs() < vue).then_some(Rencontre::Meme(s, cote));
    }
    // Son passage dans les secondes qui viennent, sauf s'il m'y prend déjà.
    let h = autre.gabarit.demi_axe();
    let (a, b) = (ajoute(p, autre.sens, -h), ajoute(p, autre.sens, h + autre.vitesse * PREVOIR / 2.0));
    let dedans = |s: f32| distance_segment(point_a(&moi.route, s), a, b) < largeurs;
    let vue = (moi.voulue * PREVOIR / 2.0 + longueurs + DEVANT).min(moi.vue());
    if dedans(0.0) {
        return None;
    }
    (1..=vue as u32).map(|k| k as f32).find(|&s| dedans(s)).map(Rencontre::Travers)
}

/// Ce que décide un véhicule : son écart voulu, et la part de sa vitesse qu'il garde.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Conduite {
    serre: f32,
    allure: f32,
}

impl Conduite {
    /// Personne en vue : sur l'axe, à son allure.
    const LIBRE: Conduite = Conduite { serre: 0.0, allure: 1.0 };
}

/// Les véhicules en marche et ce qui les entoure.
struct Trafic<'a, F: Fn(Pos) -> bool> {
    /// Ceux qui sont tout près, pour qui est à pied.
    index: &'a Index<'a, EnMarche>,
    /// Les mêmes, pour les voir venir de loin.
    loin: &'a Index<'a, EnMarche>,
    arretes: &'a Index<'a, Obstacle>,
    roulable: F,
}

impl<'a, F: Fn(Pos) -> bool> Trafic<'a, F> {
    /// Ceux qui roulent à `portee` m au plus de `moi`, par numéro croissant, et où ils sont par rapport à lui.
    fn en_vue(&self, moi: &EnMarche, portee: f32) -> impl Iterator<Item = (&'a EnMarche, [f32; 2])> {
        let (pos, unite) = (moi.pos, moi.unite);
        self.loin
            .autour(pos, portee)
            .filter(move |x| x.unite != unite && x.roule())
            .map(move |x| (x, pos.vector_to(x.pos)))
            .filter(move |(_, p)| norme(*p) <= portee)
    }

    fn libre(&self, x: &EnMarche, ecart: f32) -> bool {
        x.libre(ecart, &self.roulable, self.arretes)
    }

    /// `x` serrera à droite de sa part à temps.
    fn cede(&self, x: &EnMarche) -> bool {
        let part = x.part();
        x.serre >= 0.0
            && (x.vitesse >= LENT || x.ecart >= part - MARGE / 2.0)
            && *x.droite_libre.get_or_init(|| self.libre(x, part))
    }

    /// L'écart de `moi` pour croiser `autre`, à `s` m en face, dont l'axe est `entre` m à droite du sien : au moins, pour
    /// passer à droite ; au plus, quand il est trop tard pour cela et qu'ils se croisent déjà par la gauche.
    fn croiser(&self, moi: &EnMarche, autre: &EnMarche, s: f32, entre: f32) -> (f32, f32) {
        let largeurs = moi.part() + autre.part();
        let temps = (s - (moi.gabarit.longueur + autre.gabarit.longueur) / 2.0).max(0.0);
        let temps = temps / (moi.vitesse + autre.vitesse).max(ARRET);
        // De combien il passe à ma droite, si chacun garde son écart.
        let place = entre - moi.ecart - autre.ecart;
        let possible = SURETE * temps * (braquer(moi.vitesse) + braquer(autre.vitesse));
        // Sur une même route, on ne se croise jamais par la gauche : ce sont les axes qui sont écartés.
        if entre > largeurs / 2.0 && place > 0.0 && largeurs + place > possible {
            return (0.0, moi.ecart + (place - largeurs) / 2.0);
        }
        // Écartés à droite pour un autre, ils peuvent se gêner alors que leurs axes sont assez loin.
        if entre - moi.serre.max(0.0) - autre.serre.max(0.0) >= largeurs {
            return (0.0, f32::MAX);
        }
        // Sa part et la moitié de ce qui les sépare, ou tout le passage si l'autre garde sa place.
        let ecart =
            if self.cede(autre) { moi.part() + entre / 2.0 } else { moi.part() + autre.part() + entre - autre.ecart };
        (ecart, f32::MAX)
    }

    /// Quelqu'un arrive en face de `moi` dans les `duree` s que prend son dépassement.
    fn arrive(&self, moi: &EnMarche, duree: f32) -> bool {
        let vue = (duree * (moi.voulue + VITESSE_MAX)).min(VUE_DOUBLER);
        self.en_vue(moi, vue).any(|(x, p)| {
            let (_, cote, axe) = moi.reperer(p);
            // Au-delà de la route qu'il voit, tout ce qui vient vers lui compte.
            let loin = norme(p) > moi.vue();
            produit(axe, x.sens) < -MEME_SENS && produit(p, moi.sens) > 0.0 && (loin || cote.abs() < 10.0)
        })
    }

    /// Double-t-il `autre`, `s` m devant lui (négatif : déjà derrière) et `cote` m à droite de son axe ? L'écart qu'il lui
    /// faut, à gauche.
    fn doubler(&self, moi: &EnMarche, autre: &EnMarche, s: f32, cote: f32) -> Option<f32> {
        let longueurs = (moi.gabarit.longueur + autre.gabarit.longueur) / 2.0;
        let gain = moi.voulue - autre.vitesse.max(autre.voulue);
        let assez = if moi.serre < 0.0 { gain > 0.0 } else { gain > GAIN && s > 0.0 };
        let devant = s > -(longueurs + DEVANT) && moi.restant > s + 2.0 * longueurs + FIN;
        if !assez || !devant {
            return None;
        }
        // L'autre serre à droite s'il le peut ; sinon, il faut toute la place à sa gauche.
        let ecart = if self.cede(autre) { cote - autre.ecart } else { cote - autre.part() } - moi.part();
        // Déboîter, remonter l'autre, se rabattre, et une seconde de marge.
        let deporter = ((ecart - moi.ecart).abs() + ecart.abs()) / braquer(moi.voulue).max(ARRET);
        let duree = (s.max(0.0) + longueurs + 2.0 * DEVANT) / gain.max(0.5) + deporter + 1.0;
        (ecart < 0.0 && !self.arrive(moi, duree) && self.libre(moi, ecart)).then_some(ecart)
    }

    /// Ce que fait `moi` de ceux qu'il rencontre, par numéro croissant.
    fn conduire(&self, moi: &EnMarche) -> Conduite {
        let portee = (moi.vitesse.max(moi.voulue) + VITESSE_MAX) * ANTICIPE + 30.0;
        let mut c = Conduite::LIBRE;
        let mut freiner = |vitesse: f32| c.allure = c.allure.min((vitesse / moi.voulue.max(0.1)).clamp(0.0, 1.0));
        let (mut a_droite, mut au_plus, mut a_gauche, mut a_cote) = (0.0f32, f32::MAX, None::<f32>, false);
        for (autre, _) in self.en_vue(moi, portee) {
            let longueurs = (moi.gabarit.longueur + autre.gabarit.longueur) / 2.0;
            match rencontre(moi, autre) {
                None => {}
                Some(Rencontre::Face(s, entre)) => {
                    let (moins, plus) = self.croiser(moi, autre, s, entre);
                    (a_droite, au_plus) = (a_droite.max(moins), au_plus.min(plus));
                }
                Some(Rencontre::Travers(s)) => {
                    if moi.unite > autre.unite {
                        let jusque = s - moi.gabarit.longueur / 2.0 - DEVANT;
                        freiner(moi.voulue * (jusque / FREINAGE).clamp(0.0, 1.0));
                    }
                }
                Some(Rencontre::Meme(s, cote)) => {
                    // Il me double : je serre à droite.
                    if autre.serre < 0.0 && s < longueurs + DEVANT {
                        a_droite = a_droite.max(moi.part());
                    }
                    // Chacun peut voir l'autre devant lui (routes qui se rejoignent) : un seul des deux suit.
                    let (vu, _, _) = autre.reperer(autre.pos.vector_to(moi.pos));
                    let devant = s > vu || s == vu && autre.unite < moi.unite;
                    if (devant || moi.serre < 0.0)
                        && let Some(e) = self.doubler(moi, autre, s, cote)
                    {
                        a_gauche = Some(a_gauche.map_or(e, |x| x.min(e)));
                    }
                    a_cote |= moi.ecart < 0.0 && s.abs() < longueurs + DEVANT;
                    // Pas encore à côté de lui : je le suis.
                    let jeu = moi.gabarit.rayon() + autre.gabarit.rayon() + MARGE / 2.0;
                    if devant && (cote - moi.ecart).abs() < jeu {
                        let libre = s - longueurs - DEVANT;
                        let suivre = autre.vitesse + moi.voulue * libre / FREINAGE;
                        freiner(if libre < 0.0 { autre.vitesse / 2.0 } else { suivre });
                    }
                }
            }
        }
        c.serre = if a_droite > 0.0 {
            if a_cote {
                // Il doublait quand quelqu'un arrive : il se laisse dépasser avant de se rabattre.
                c.allure = c.allure.min(RABAT);
                moi.serre
            } else {
                let ecarts = [a_droite, moi.part()].map(|e| e.min(au_plus));
                ecarts.into_iter().find(|&e| self.libre(moi, e)).unwrap_or(0.0)
            }
        } else {
            Some(a_gauche.unwrap_or(0.0).min(au_plus)).filter(|&e| e == 0.0 || self.libre(moi, e)).unwrap_or(0.0)
        };
        c
    }
}

/// Ce que le croisement lit et écrit d'un véhicule.
type Roulant = (
    &'static Unite,
    &'static Mobile,
    Option<&'static Colonne>,
    &'static mut Trajet,
    &'static mut Intention,
    Option<&'static Sante>,
);

/// Règle les rencontres des véhicules en marche, puis écarte de leur chemin ceux qui sont à pied (phase Decision, après
/// l'intention de chacun).
pub(super) fn regler(
    (catalogue, attelages): (Res<Catalogue>, Res<Attelages>),
    (actives, tiles): (Res<TilesActives>, Query<&TileActive>),
    mut unites: Query<Roulant, AuSol>,
) {
    let lots = || BatchingStrategy::new().min_batch_size(LOT);
    let mut releves = Parallel::<(Vec<EnMarche>, Vec<Obstacle>)>::default();
    unites.par_iter().batching_strategy(lots()).for_each_init(
        || releves.borrow_local_mut(),
        |releves, (u, m, c, t, i, _)| {
            let Some(gabarit) = attelages.gabarit(&catalogue, u) else { return };
            releves.1.extend(Obstacle::arrete(&catalogue, u, m, c));
            let en_route = norme(m.vitesse) >= ARRET || i.vitesse != [0.0; 2];
            if en_route && !t.pas.is_empty() && !attelages.est_remorquee(u.numero) {
                releves.0.push(EnMarche::new(u, m, c, t, i, gabarit));
            }
        },
    );
    let marche = ranger(releves.iter_mut().map(|r| std::mem::take(&mut r.0)), |x| x.unite);
    let gares = ranger(releves.iter_mut().map(|r| std::mem::take(&mut r.1)), |x| x.unite);
    let index = Index::new(&marche, |x| x.pos);
    let trafic = Trafic {
        index: &index,
        loin: &Index::par(CELLULE_LOIN, &marche, |x| x.pos),
        arretes: &Index::new(&gares, |x| x.pos),
        roulable: |p| praticable(&actives, &tiles, p),
    };
    let mut decisions: Vec<(&EnMarche, Conduite)> = marche.iter().map(|x| (x, Conduite::LIBRE)).collect();
    en_parallele(&mut decisions, SEUIL, |_| 1, |(x, c)| *c = trafic.conduire(x));
    let conduites: BTreeMap<u32, Conduite> = decisions.into_iter().map(|(x, c)| (x.unite, c)).collect();
    // Une garnison a des milliers de fantassins : une case à regarder pour chacun, pas ses alentours.
    let menacees = cases_menacees(marche.iter().filter(|v| v.roule()).map(|v| v.pos));
    unites.par_iter_mut().batching_strategy(lots()).for_each(|(u, m, _, mut trajet, mut intention, sante)| {
        let Some(t) = catalogue.unite(u.genre) else { return };
        if t.vehicule.is_none() {
            let vitesse = t.vitesse_course * sante.map_or(1.0, |s| s.vitesse);
            if menacees.contains(&case_roulant(m.pos))
                && let Some(d) = laisser_passer(&trafic, m.pos)
            {
                intention.vitesse = [d[0] * vitesse, d[1] * vitesse];
            }
            return;
        }
        // À l'arrêt, il garde son écart : il ne revient à l'axe qu'en roulant.
        let c = conduites.get(&u.numero).copied().unwrap_or(Conduite::LIBRE);
        if trajet.serre != c.serre {
            trajet.serre = c.serre;
        }
        if c.allure < 1.0 && intention.vitesse != [0.0; 2] {
            intention.vitesse = intention.vitesse.map(|x| x * c.allure);
        }
    });
}

/// Case de [`CASE_ROULANT`] m de `p`.
fn case_roulant(p: Pos) -> [i64; 2] {
    absolue(p).map(|x| (x / CASE_ROULANT).floor() as i64)
}

/// Les cases des véhicules qui roulent, en `roulants`, et leurs voisines : ailleurs, aucun n'est à moins de [`CASE_ROULANT`].
fn cases_menacees(roulants: impl Iterator<Item = Pos>) -> HashSet<[i64; 2]> {
    let autour = |[i, j]: [i64; 2]| (-1..=1).flat_map(move |a| (-1..=1).map(move |b| [i + a, j + b]));
    roulants.map(case_roulant).flat_map(autour).collect()
}

/// Direction où s'écarte celui qui est à pied en `pos`, devant un véhicule en marche : du côté où il est déjà, sinon de
/// l'autre, là où l'on marche ; `None` : aucun ne lui vient dessus, ou il n'a pas où aller.
fn laisser_passer<F: Fn(Pos) -> bool>(trafic: &Trafic<'_, F>, pos: Pos) -> Option<[f32; 2]> {
    let (avance, flanc) = PIETON;
    trafic.index.autour(pos, VITESSE_MAX * avance + 10.0).filter(|v| v.roule()).find_map(|v| {
        let (p, demi) = (v.pos.vector_to(pos), v.gabarit.longueur / 2.0);
        let (x, cote) = (produit(p, v.sens), produit(p, droite(v.sens)));
        let reste = v.gabarit.rayon() + flanc - cote.abs();
        if !(-demi..demi + v.vitesse * avance + 1.0).contains(&x) || reste <= 0.0 {
            return None;
        }
        let vers = |c: f32| droite(v.sens).map(|x| x * c);
        let ici = if cote < 0.0 { -1.0 } else { 1.0 };
        [ici, -ici].map(vers).into_iter().find(|&d| (trafic.roulable)(pos.offset([d[0] * reste, d[1] * reste])))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::itineraire::Pas;
    use beta1_common::geo::TileId;

    /// Quiconque est à moins de [`CASE_ROULANT`] d'un véhicule qui roule est dans une case menacée, d'une tile à l'autre
    /// aussi : personne n'oublie de s'écarter. Et c'est plus loin que là où on cherche ce véhicule.
    #[test]
    fn personne_n_oublie_de_s_ecarter() {
        let tile = TileId { ix: 146, iy: 6837 };
        for x in [-500.0, -480.0, -0.5, 0.0, 99.5, 499.5] {
            let v = Pos { tile, local: [x, -x] };
            let v = v.normalized();
            let cases = cases_menacees(std::iter::once(v));
            for k in 0..64 {
                let a = k as f32 / 64.0 * std::f32::consts::TAU;
                let p = v.offset([a.cos() * 99.0, a.sin() * 99.0]);
                assert!(cases.contains(&case_roulant(p)), "{p:?}, à 99 m de {v:?}");
            }
            assert!(!cases.contains(&case_roulant(v.offset([250.0, 0.0]))));
        }
        assert!(f64::from(VITESSE_MAX * PIETON.0 + 10.0) < CASE_ROULANT / 2.0);
    }

    /// L'axe d'un trajet ne bouge pas, quoi que la colonne retranche à l'allure : il s'écarte de ce qu'il croit.
    #[test]
    fn un_vehicule_freine_reste_a_son_ecart() {
        let depart = Pos { tile: TileId { ix: 146, iy: 6837 }, local: [-200.0, 0.0] };
        let but = depart.offset([400.0, 0.0]);
        let trajet = Trajet::nouveau(but, Some(vec![Pas { pos: but, vitesse: 10.0, revetu: false }]));
        let mut monde = World::new();
        let e = monde.spawn(trajet).id();
        let mut m = Mobile { pos: depart, cap: 0.0, vitesse: [8.0, 0.0] };
        let mut rouler = |serre: f32, allure: f32, ticks: u32| {
            let mut t = monde.get_mut::<Trajet>(e).unwrap();
            t.serre = serre;
            for _ in 0..ticks {
                let v = vers_le_pas(&mut t, &m, but, 10.0).map(|x| x * allure);
                let v = ajoute(v, glisser(&mut t, &m), 1.0);
                m.pos = m.pos.offset(v.map(|x| x * DT));
            }
            (depart.vector_to(m.pos)[1], t.ecart)
        };
        let proche = |(y, ecart): (f32, f32), voulu: f32| (y + voulu).abs() < 0.01 && (ecart - voulu).abs() < 1e-4;
        let serre = rouler(2.0, 0.5, 60);
        assert!(proche(serre, 2.0), "{serre:?}");
        let revenu = rouler(0.0, 1.0, 60);
        assert!(proche(revenu, 0.0), "{revenu:?}");
    }
}
