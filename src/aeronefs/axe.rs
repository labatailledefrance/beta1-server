//! Axe au sol suivi par un avion : frappe (D-02), largage de fret ou de parachutistes (D-05), largage d'eau et
//! écopage (A-06). Un hélicoptère qui frappe suit le sien autrement ([`super::passe`]).
//!
//! L'avion rejoint un point d'entrée en amont ([`Trace`]), prend l'axe aligné dessus, et largue ce
//! qu'il porte ([`Largue`]) point par point. Des bombes se répartissent de bout en bout de l'axe ;
//! l'eau s'y pose en traînée continue, et la passe suivante reprend où finit celle-ci ([`Frappe`]).
//! Ce qui descend sous voile dérive avec le vent : l'avion suit l'axe décalé d'autant, contre le
//! vent ([`Largue::derive`]), et c'est au sol que l'axe de l'ordre est tenu.

use std::collections::BTreeSet;

use bevy::prelude::*;

use beta1_common::catalogue::Saut;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Largage as Quoi;

use super::saut::Sauteurs;
use super::{Aeronef, OrdreVol, Vol};
use crate::catalogue::{Catalogue, IdBombe, LargageFret, TypeAeronef, TypeBombe};
use crate::frappes::Largage;
use crate::largages::{PlateformeLarguee, derive};
use crate::logistique::{Cargaison, VIDE, plateformes};
use crate::tiles::{TilesActives, autour};

/// Le point d'approche finale (ou le point d'entrée d'un axe) est atteint à moins de cela (m).
pub(super) const ATTEINT: f32 = 1500.0;
/// Visée en avant de l'avion sur un axe (piste ou frappe) (m).
pub(super) const VISEE: f32 = 2500.0;
/// Le point d'entrée est à cela en amont du début de l'axe, en plus de la portée de largage (m).
const ENTREE: f32 = 6000.0;
/// Cosinus de l'écart de cap au-delà duquel il n'est pas aligné sur un axe (45°) : il ne le prend
/// pas à contre-sens.
pub(super) const ALIGNE: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// Fret, parachutistes : ils ne partent qu'avec l'avion à moins de cela de l'axe (m), cap sur l'axe
/// à 20° près, et à moins d'un intervalle après son point ; sinon il refait un passage.
const ECART_LARGAGE: f32 = 150.0;
/// Cosinus de 20°.
const ALIGNE_LARGAGE: f32 = 0.94;
/// Descente vers un axe suivi bas, en part de sa vitesse verticale : il y est avant le premier point.
pub(super) const DESCENTE: f32 = 0.7;
/// Écart entre deux largages d'eau, au plus, en rayon mouillé : la traînée n'a pas de trou.
const TRAINEE: f32 = 1.6;
/// Hauteur sous laquelle il écope (m).
const RASE: f32 = 3.0;
/// Parachutistes : sur un axe plus court que cela (un simple clic), ils sautent sur cette longueur (m).
const SAUT_MIN: f32 = 500.0;

pub(super) fn unitaire(v: [f32; 2]) -> [f32; 2] {
    let n = v[0].hypot(v[1]);
    if n < 1e-6 { [1.0, 0.0] } else { [v[0] / n, v[1] / n] }
}

pub(super) fn scalaire(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

/// Plan d'eau où écoper, d'un bout à l'autre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanDEau {
    /// Où il touche l'eau.
    pub de: Pos,
    /// Où il la quitte, plein.
    pub a: Pos,
    /// Il en suit l'axe (sinon, il va au point d'entrée).
    pub sur_axe: bool,
}

/// Où un avion qui écope refait son plein pour l'axe en cours ([`super::ecopage`]).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Plein {
    /// Pas encore cherché.
    #[default]
    Inconnu,
    /// Cherché en tâche de fond, connu à ce tick.
    Cherche {
        /// Tick du résultat.
        quand: u64,
    },
    /// Aucun plan d'eau à portée : il rentre.
    Rien,
    /// Ce plan d'eau.
    Plan(PlanDEau),
}

/// Axe de frappe ou de largage en cours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frappe {
    /// Premier point de l'axe.
    pub de: Pos,
    /// Dernier point.
    pub a: Pos,
    /// Sens de l'axe (vecteur unitaire).
    pub axe: [f32; 2],
    /// Largages de cette passe, au début.
    pub total: u16,
    /// Déjà faits.
    pub larguees: u16,
    /// Il suit l'axe (sinon, il va au point d'entrée).
    pub sur_axe: bool,
    /// Où commence cette passe, depuis `de` (m).
    pub debut: f32,
    /// Écart entre deux largages (m).
    pub pas: f32,
    /// Où il refait son plein d'eau.
    pub plein: Plein,
}

impl Frappe {
    pub(super) fn new(de: Pos, a: Pos, arrivee: Pos, total: u16, l: Option<Largue>) -> Frappe {
        // Axe dégénéré (un seul point) : dans le sens où il arrive.
        let axe = unitaire(if de.distance(a) > 1.0 { de.vector_to(a) } else { arrivee.vector_to(de) });
        let (larguees, sur_axe, debut, pas, plein) = (0, false, 0.0, 0.0, Plein::Inconnu);
        let mut fr = Frappe { de, a, axe, total, larguees, sur_axe, debut, pas, plein };
        fr.passe(0.0, total, l);
        fr
    }
    /// Commence une passe de `total` largages à `debut` m du premier point.
    pub(super) fn passe(&mut self, debut: f32, total: u16, l: Option<Largue>) {
        // Parachutistes : ceux que l'axe contient, les autres au passage suivant.
        let total = match l {
            Some(Largue::Saut(s)) => total.min((self.longueur().max(SAUT_MIN) / s.intervalle) as u16 + 1),
            _ => total,
        };
        let reparti = (self.longueur() - debut).max(0.0) / f32::from(total.saturating_sub(1).max(1));
        self.pas = match l {
            Some(Largue::Fret(l)) => l.intervalle,
            Some(Largue::Saut(s)) => s.intervalle,
            Some(Largue::Bombe(TypeBombe { eau: Some(e), .. })) => reparti.min(TRAINEE * e.extinction.rayon),
            _ => reparti,
        };
        (self.debut, self.total, self.larguees, self.sur_axe) = (debut, total, 0, false);
    }
    /// Longueur de l'axe (m).
    pub fn longueur(&self) -> f32 {
        self.de.distance(self.a)
    }
    /// Où finit cette passe, depuis `de` (m).
    pub(super) fn fin(&self) -> f32 {
        self.debut + self.pas * f32::from(self.total)
    }
    /// Point visé par le largage `k` de cette passe.
    pub fn vise(&self, k: u16) -> Pos {
        let d = self.debut + self.pas * f32::from(k);
        self.de.offset([self.axe[0] * d, self.axe[1] * d])
    }
    /// Tiles des points encore visés qui ne sont pas actives : lues avant l'arrivée des bombes.
    pub(super) fn tiles_manquantes(&self, actives: &TilesActives) -> BTreeSet<TileId> {
        let visees = (self.larguees..self.total).flat_map(|k| autour(self.vise(k).tile));
        visees.filter(|x| !actives.0.contains_key(x)).collect()
    }
}

/// Ce qu'un avion largue sur un axe.
#[derive(Debug, Clone, Copy)]
pub(super) enum Largue<'a> {
    /// Des plateformes, à l'aplomb de chaque point, à sa hauteur de largage.
    Fret(LargageFret),
    /// Des parachutistes, de même.
    Saut(Saut),
    /// Des bombes, ou de l'eau.
    Bombe(&'a TypeBombe),
}

impl<'a> Largue<'a> {
    /// Ce que largue un avion du type `t` qui a l'ordre `o`, avec son chargement `chargement`.
    pub(super) fn de(catalogue: &'a Catalogue, t: &TypeAeronef, o: &OrdreVol, chargement: u8) -> Option<Largue<'a>> {
        match o {
            OrdreVol::Larguer { quoi: Quoi::Fret, .. } => t.largage.map(Largue::Fret),
            OrdreVol::Larguer { quoi: Quoi::Passagers, .. } => t.saut.map(Largue::Saut),
            OrdreVol::Frapper { .. } => t.emport(chargement).and_then(|(b, _)| catalogue.bombe(b)).map(Largue::Bombe),
            _ => None,
        }
    }
    /// Dérive au sol de ce qui part de sa hauteur de largage par le vent `vent` (m/s) ; aucune pour une bombe.
    pub(super) fn derive(&self, vent: [f32; 2]) -> [f32; 2] {
        match *self {
            Largue::Fret(LargageFret { hauteur, descente, .. }) | Largue::Saut(Saut { hauteur, descente, .. }) => {
                derive(vent, hauteur, descente)
            }
            Largue::Bombe(_) => [0.0; 2],
        }
    }
    /// Distance au point visé où il largue (m).
    fn portee(&self) -> f32 {
        match self {
            Largue::Fret(_) | Largue::Saut(_) => 0.0,
            Largue::Bombe(b) => b.portee_largage,
        }
    }
    /// Missile à longue portée (ASMP-A) : il vole vers le point et tire dès qu'il est à portée,
    /// sans prendre d'axe.
    fn a_distance(&self) -> bool {
        matches!(self, Largue::Bombe(b) if b.nucleaire.is_some())
    }
    /// Il lui faut les tiles des points visés : ni un missile à longue portée, ni de l'eau, que le
    /// feu reçoit sans elles.
    pub(super) fn touche_le_sol(&self) -> bool {
        !self.a_distance() && !matches!(self, Largue::Bombe(b) if b.eau.is_some())
    }
}

/// Un aéronef du type `t` largue-t-il cela ?
pub(super) fn largue(t: &TypeAeronef, quoi: Quoi) -> bool {
    let capable = match quoi {
        Quoi::Fret => t.largage.is_some(),
        Quoi::Passagers => t.saut.is_some(),
    };
    capable && t.voilure_fixe.is_some()
}

/// Ce qu'il reste à larguer à l'avion `a`, qui suit l'ordre `o` : des charges de plateforme, ou des parachutistes.
pub(super) fn reste(
    catalogue: &Catalogue,
    (a, t): (&Aeronef, &TypeAeronef),
    o: &OrdreVol,
    cargaison: Option<&Cargaison>,
    sauteurs: &Sauteurs,
) -> u16 {
    match (o, t.largage, cargaison) {
        (OrdreVol::Larguer { quoi: Quoi::Passagers, .. }, ..) => sauteurs.nombre(a.numero),
        (_, Some(l), Some(c)) => plateformes::plateformes(catalogue, c, l.charge),
        _ => 0,
    }
}

/// Une droite au sol à suivre d'un bout à l'autre.
#[derive(Debug, Clone, Copy)]
struct Trace {
    de: Pos,
    axe: [f32; 2],
    longueur: f32,
    /// Distance où il agit, en avant de lui (m).
    portee: f32,
}

impl Trace {
    /// Où il en est le long de la droite, depuis son début (m).
    fn avance(&self, p: Pos) -> f32 {
        scalaire(self.de.vector_to(p), self.axe)
    }
    /// Point à viser pour la suivre, avec un rayon de virage de `rayon` m.
    fn viser(&self, v: &Vol, rayon: f32, sur_axe: &mut bool) -> Pos {
        let (rel, s) = (self.de.vector_to(v.pos), self.avance(v.pos));
        let le_long = |d: f32| self.de.offset([self.axe[0] * d, self.axe[1] * d]);
        // Il prend l'axe aligné dessus, dans le couloir d'entrée (en amont du premier point, près
        // de l'axe) ; jamais à contre-sens.
        let aligne = scalaire([v.cap.cos(), v.cap.sin()], self.axe) >= ALIGNE;
        let ecart = (rel[0] * self.axe[1] - rel[1] * self.axe[0]).abs();
        let amont = self.portee + ENTREE;
        if !*sur_axe && aligne && ecart < ATTEINT && s <= 0.0 && s >= -(amont + ATTEINT) {
            *sur_axe = true;
        }
        // Au-delà du dernier point sans avoir fini : il refait un passage.
        if *sur_axe && s > self.longueur + self.portee + ATTEINT {
            *sur_axe = false;
        }
        if *sur_axe {
            le_long(s + VISEE)
        } else if !aligne && v.pos.distance(le_long(-amont)) < 3.0 * rayon {
            // À contre-sens près du point d'entrée : il va plus en amont, assez loin pour y faire
            // demi-tour, puis revient vers le point d'entrée, aligné.
            le_long(-amont - 4.0 * rayon)
        } else {
            le_long(-amont)
        }
    }
    /// Hauteur où voler pour la suivre à `basse` m du sol : il descend à son approche.
    fn hauteur(&self, v: &Vol, t: &TypeAeronef, basse: f32, sur_axe: bool) -> f32 {
        let reste = if sur_axe { -self.avance(v.pos) } else { v.pos.distance(self.de) };
        let pente = DESCENTE * t.vitesse_verticale / t.vitesse.max(1.0);
        (basse + (reste - self.portee - ATTEINT).max(0.0) * pente).min(t.hauteur_croisiere)
    }
}

/// Où va, à quelle vitesse et à quelle hauteur un avion qui largue `l` le long de l'axe `de`-`a`,
/// avec `total` largages à bord, qui dérivent de `derive` ; vide et capable d'écoper, il va à son plan d'eau.
pub(super) fn piloter(
    frappe: &mut Option<Frappe>,
    (l, derive): (Option<Largue>, [f32; 2]),
    [de, a]: [Pos; 2],
    total: u16,
    v: &Vol,
    t: &TypeAeronef,
) -> (Pos, f32, f32) {
    // C'est le point de chute qui suit l'axe, pas l'avion.
    let v = &Vol { pos: v.pos.offset(derive), ..*v };
    let mut fr = frappe.filter(|x| x.de == de && x.a == a).unwrap_or_else(|| Frappe::new(de, a, v.pos, total, l));
    let croisiere = (de, t.vitesse, t.hauteur_croisiere);
    let (Some(l), Some(f)) = (l, &t.voilure_fixe) else { return croisiere };
    let rayon = t.vitesse / f.virage.max(1e-3);
    let voulu = if l.a_distance() {
        fr.sur_axe = v.pos.distance(de) <= l.portee();
        fr.axe = unitaire(v.pos.vector_to(de));
        croisiere
    } else if t.ecopage.is_some() && total == 0 {
        fr.sur_axe = false;
        match &mut fr.plein {
            Plein::Plan(p) => {
                let trace = p.trace();
                let cible = trace.viser(v, rayon, &mut p.sur_axe);
                let vitesse = if p.sur_axe { f.vitesse_min } else { t.vitesse };
                (cible, vitesse, trace.hauteur(v, t, 0.0, p.sur_axe))
            }
            _ => croisiere,
        }
    } else {
        // Passe finie, et il en reste qui n'ont pas sauté : une autre.
        if matches!(l, Largue::Saut(_)) && fr.larguees >= fr.total && total > 0 {
            fr.passe(0.0, total, Some(l));
        }
        let trace = Trace { de, axe: fr.axe, longueur: fr.longueur(), portee: l.portee() };
        let cible = trace.viser(v, rayon, &mut fr.sur_axe);
        let hauteur = match l {
            Largue::Fret(LargageFret { hauteur, .. }) | Largue::Saut(Saut { hauteur, .. }) => {
                hauteur.min(t.hauteur_croisiere)
            }
            Largue::Bombe(TypeBombe { eau: Some(e), .. }) => trace.hauteur(v, t, e.hauteur, fr.sur_axe),
            Largue::Bombe(_) => t.hauteur_croisiere,
        };
        // On ne saute pas à la vitesse de croisière.
        let vitesse = if matches!(l, Largue::Saut(_)) && fr.sur_axe { f.vitesse_min } else { t.vitesse };
        (cible, vitesse, hauteur)
    };
    *frappe = Some(fr);
    let (cible, vitesse, hauteur) = voulu;
    (cible.offset(derive.map(|x| -x)), vitesse, hauteur)
}

impl PlanDEau {
    fn trace(&self) -> Trace {
        Trace { de: self.de, axe: unitaire(self.de.vector_to(self.a)), longueur: self.de.distance(self.a), portee: 0.0 }
    }
    /// Il l'a parcouru en rasant l'eau : ses soutes sont pleines.
    pub(super) fn parcouru(&self, v: &Vol) -> bool {
        self.sur_axe && v.hauteur <= RASE && self.trace().avance(v.pos) >= self.de.distance(self.a)
    }
}

/// Ce qui partirait de l'avion, et dériverait de `derive`, tomberait-il sur le prochain point où larguer, sur un axe où
/// ils sont tous les `intervalle` mètres ? Trop loin de l'axe, mal aligné ou point dépassé, il le manque et refera un
/// passage.
pub(super) fn a_l_aplomb((v, derive): (&Vol, [f32; 2]), fr: &Frappe, intervalle: f32) -> bool {
    if fr.larguees >= fr.total {
        return false;
    }
    let rel = fr.vise(fr.larguees).vector_to(v.pos.offset(derive));
    let passe = scalaire(rel, fr.axe);
    let ecart = (rel[0] * fr.axe[1] - rel[1] * fr.axe[0]).abs();
    let aligne = scalaire([v.cap.cos(), v.cap.sin()], fr.axe) >= ALIGNE_LARGAGE;
    (0.0..=intervalle).contains(&passe) && ecart <= ECART_LARGAGE && aligne
}

/// Largue une plateforme pour chaque point de l'axe que l'avion a passé, un tous les
/// `intervalle` mètres depuis le début de l'axe : la première ressource de sa cargaison,
/// jusqu'à la charge d'une plateforme. La logistique retire de la cargaison ce qui est parti.
pub(super) fn larguer_fret(
    numero: u32,
    catalogue: &Catalogue,
    (v, derive): (&Vol, [f32; 2]),
    fr: &mut Frappe,
    l: LargageFret,
    c: &Cargaison,
    sorties: &mut MessageWriter<PlateformeLarguee>,
) {
    let mut reste: Option<Cargaison> = None;
    while a_l_aplomb((v, derive), fr, l.intervalle) {
        let c = reste.get_or_insert_with(|| c.clone());
        let Some(&(r, q)) = c.stock.lots.iter().find(|(_, q)| *q > VIDE) else {
            fr.larguees = fr.total;
            break;
        };
        let masse = catalogue.ressource(r).map_or(0.0, |t| t.masse);
        let par_plateforme = if masse > 0.0 { l.charge / masse } else { q };
        let pris = c.retirer(r, if q <= par_plateforme * (1.0 + plateformes::ARRONDI) { q } else { par_plateforme });
        sorties.write(PlateformeLarguee {
            aeronef: numero,
            de: v.pos,
            hauteur: v.hauteur,
            cap: v.cap,
            ressource: r,
            quantite: pris,
            plateforme: l.plateforme,
            descente: l.descente,
            rang: fr.larguees,
        });
        fr.larguees += 1;
    }
}

/// Largue les bombes dont le point visé est à portée de largage, devant ou à côté de l'avion.
pub(super) fn larguer(
    numero: u32,
    (bombe, tb): (IdBombe, &TypeBombe),
    v: &Vol,
    fr: &mut Frappe,
    emport: &mut u16,
    largages: &mut MessageWriter<Largage>,
) {
    while *emport > 0 && fr.larguees < fr.total {
        let vise = fr.vise(fr.larguees);
        let rel = v.pos.vector_to(vise);
        if rel[0].hypot(rel[1]) > tb.portee_largage || scalaire(rel, fr.axe) < -tb.portee_largage / 2.0 {
            break;
        }
        largages.write(Largage {
            aeronef: numero,
            bombe,
            de: v.pos,
            hauteur: v.hauteur,
            vise,
            rang: fr.larguees,
            balistique: false,
        });
        fr.larguees += 1;
        *emport -= 1;
    }
}

crate::etat::format::sauver_struct!(Frappe { de, a, axe, total, larguees, sur_axe, debut, pas, plein });
crate::etat::format::sauver_struct!(PlanDEau { de, a, sur_axe });

crate::etat::format::sauver_enum!(Plein { Inconnu, Cherche { quand }, Rien, Plan(plan) });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::{Charge, Extinction, IdRessource, LargageEau};

    fn eau(rayon: f32) -> TypeBombe {
        TypeBombe {
            id: "eau".into(),
            munition: IdRessource(0),
            portee_largage: 150.0,
            vitesse: 80.0,
            precision: 1.0,
            ecart_sans_guidage: 1.0,
            tous_temps: false,
            charge: Charge {
                rendement: 0.0,
                hauteur: 0.0,
                bruit: 0.0,
                eclats: None,
                incendiaire: None,
                cratere: None,
                nucleaire: false,
            },
            nucleaire: None,
            eau: Some(LargageEau {
                extinction: Extinction { rayon, duree: 600.0, retardant: false },
                litres: 500.0,
                hauteur: 40.0,
            }),
            fusee: None,
        }
    }

    /// L'eau couvre l'axe en passes qui se suivent ; des bombes vont de bout en bout en une fois.
    #[test]
    fn passes() {
        let (de, a) = (Pos::new(300, 300, 0.0, 0.0), Pos::new(300, 300, 300.0, 0.0));
        let bombe = eau(10.0);
        let l = Some(Largue::Bombe(&bombe));
        let mut fr = Frappe::new(de, a, de, 12, l);
        assert_eq!((fr.pas, fr.fin()), (16.0, 192.0));
        let fin = fr.fin();
        fr.passe(fin, 12, l);
        // Il reste 108 m : les douze largages s'y serrent, jusqu'au bout.
        assert!((fr.vise(11).distance(a)) < 0.1, "{:?}", fr);
        assert!(fr.fin() >= fr.longueur());
        let fr = Frappe::new(de, a, de, 4, Some(Largue::Bombe(&TypeBombe { eau: None, ..eau(10.0) })));
        assert_eq!(fr.vise(0), de);
        assert!(fr.vise(3).distance(a) < 0.1);
    }

    /// Un axe réduit à un point est pris dans le sens de l'arrivée, et tout y tombe.
    #[test]
    fn un_point() {
        let de = Pos::new(300, 300, 0.0, 0.0);
        let bombe = eau(10.0);
        let fr = Frappe::new(de, de, Pos::new(300, 300, 0.0, -400.0), 12, Some(Largue::Bombe(&bombe)));
        assert_eq!(fr.axe, [0.0, 1.0]);
        assert_eq!(fr.vise(11), de);
        assert!(fr.fin() >= fr.longueur());
    }
}
