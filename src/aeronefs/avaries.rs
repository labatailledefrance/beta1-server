//! Barre de vie des aéronefs (G-05, A-06) : le souffle des explosions et les flammes l'entament.
//!
//! **Avarié** (la moitié de sa barre perdue), un aéronef finit son vol ; une fois posé, il ne redécolle que pour rejoindre
//! une base ou un pont, comme à bout de potentiel ([`super::entretien::retenir`]). Il s'y répare sans ordre
//! ([`demander_pieces`], [`reparer`]), avant qu'on l'entretienne : pièces et liquides viennent du dépôt où il fait son plein.
//!
//! **Détruit** (toute sa barre), il s'écrase s'il vole, avec ceux qu'il porte ; au sol, ceux qu'il porte en descendent, puis il n'est plus qu'une
//! [épave](super::epaves). Ceux qui sont à bord d'un aéronef posé sentent le souffle comme lui
//! ([`crate::unites::Victimes`]).

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::TypeAeronef;
use beta1_common::geo::Pos;
use beta1_common::protocol::{GenreAlerte, PhaseVol};

use super::avion::Avion;
use super::entretien::base;
use super::epaves::{Ecrase, Epaves};
use super::pont::SurPont;
use super::soute::Soute;
use super::{Aeronef, OrdreVol, PERIODE, Vol};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::explosions::{Eclair, Explosion, perte, perte_apres};
use crate::incendies::{Incendies, objets};
use crate::lieux::Tenue;
use crate::logistique::travail::{self, BarreDeVie};
use crate::logistique::{Demande, Demandeur, Livraison};
use crate::mecaniciens::Mecaniciens;

/// État de la cellule d'un aéronef.
#[derive(Component, Debug, Clone, Default, PartialEq)]
pub struct Cellule(pub BarreDeVie);

crate::etat::format::sauver_newtype!(Cellule);

/// Rayon (m) de la place que prend au sol un aéronef du type `t` : la moyenne de sa demi-longueur et de sa
/// demi-envergure.
pub(super) fn rayon(t: &TypeAeronef) -> f32 {
    (t.longueur + t.envergure) / 4.0
}

/// Il est au sol : posé, ou qui roule.
fn au_sol(v: &Vol) -> bool {
    matches!(v.phase, PhaseVol::Pose | PhaseVol::Roulage | PhaseVol::Taxi)
}

/// Le souffle des explosions de ce tick entame les aéronefs (phase Combat) : au sol, le pire de ce que reçoivent leur nez,
/// leur milieu et leur queue ; en vol, à leur distance de l'explosion.
pub(super) fn souffler(
    catalogue: Res<Catalogue>,
    mut eclairs: MessageReader<Eclair>,
    mut aeronefs: Query<(&Aeronef, &Vol, &mut Cellule)>,
) {
    let explosions: Vec<Explosion> = eclairs.read().map(|x| x.0).collect();
    if explosions.is_empty() {
        return;
    }
    for (a, v, mut cellule) in &mut aeronefs {
        let Some(t) = catalogue.aeronef(a.genre).filter(|_| !cellule.0.perdu()) else { continue };
        let avant = cellule.0.perte();
        let apres = if au_sol(v) {
            let demi = [v.cap.cos() * t.longueur / 2.0, v.cap.sin() * t.longueur / 2.0];
            let points = [-1.0, 0.0, 1.0].map(|k| v.pos.offset([demi[0] * k, demi[1] * k]));
            perte_apres(avant, &explosions, &points, t.souffle)
        } else {
            let recue = |x: &Explosion| perte(x.surpression_en_l_air(v.pos, v.hauteur), t.souffle);
            explosions.iter().fold(avant, |p, x| p.saturating_add(recue(x)))
        };
        if apres != avant {
            cellule.0.entamer(apres);
            info!(numero = a.numero, "aéronef touché par le souffle : {apres}/255 de sa barre de vie perdue");
        }
    }
}

/// Une fois par seconde, les flammes qui touchent un aéronef posé à terre lui enlèvent une part de sa barre de vie (phase
/// Combat), comme à un véhicule.
pub(super) fn bruler(
    (tick, catalogue, incendies): (Res<Tick>, Res<Catalogue>, Res<Incendies>),
    mut aeronefs: Query<(&Aeronef, &Vol, &SurPont, &mut Cellule)>,
) {
    let minutes = catalogue.feu().map_or(0.0, |r| r.vehicule);
    if !tick.0.is_multiple_of(objets::PERIODE) || minutes <= 0.0 || incendies.aucun() {
        return;
    }
    for (a, v, pont, mut cellule) in &mut aeronefs {
        let Some(t) = catalogue.aeronef(a.genre).filter(|_| au_sol(v) && pont.0.is_none()) else { continue };
        if cellule.0.perdu() || !incendies.proche(v.pos, rayon(t)) {
            continue;
        }
        let apres = objets::ronger(cellule.0.perte(), minutes, (a.numero, tick.0));
        if apres != cellule.0.perte() {
            cellule.0.entamer(apres);
        }
        if cellule.0.perdu() {
            info!(numero = a.numero, "aéronef détruit par le feu");
        }
    }
}

/// Un aéronef détruit tombe s'il vole ; au sol, il s'arrête, se vide, puis n'est plus qu'une épave (phase Decision, avant
/// les décisions de vol). Sur un pont, on la jette par-dessus bord.
#[allow(clippy::type_complexity)]
pub(super) fn abattre(
    mut aeronefs: Query<(Entity, &Aeronef, &Cellule, &mut Vol, &mut OrdreVol, Option<&mut Avion>, (&Soute, &SurPont))>,
    mut ecrases: MessageWriter<Ecrase>,
    mut commands: Commands,
) {
    let mut detruits: Vec<_> = aeronefs.iter_mut().filter(|x| x.2.0.perdu()).collect();
    detruits.sort_unstable_by_key(|x| x.1.numero);
    for (e, a, _, mut v, mut ordre, avion, (soute, pont)) in detruits {
        if !au_sol(&v) {
            if v.phase != PhaseVol::Panne {
                info!(numero = a.numero, "aéronef abattu par le souffle, {} à bord", soute.nombre());
                v.phase = PhaseVol::Panne;
                v.poser = None;
                *ordre = OrdreVol::Tenir;
            }
            continue;
        }
        if v.phase != PhaseVol::Pose {
            v.phase = PhaseVol::Pose;
            if let Some(mut av) = avion {
                av.arreter();
            }
        }
        if soute.nombre() > 0 {
            ordre.set_if_neq(OrdreVol::Debarquer);
            continue;
        }
        if pont.0.is_none() {
            ecrases.write(Ecrase { numero: a.numero, genre: a.genre, pos: v.pos, cap: v.cap });
        }
        info!(numero = a.numero, "aéronef détruit au sol");
        commands.entity(e).despawn();
    }
}

/// Une fois par seconde, ce qu'il faut de pièces à ceux qu'on répare : posés dans une base tenue ou sur un pont (phase
/// Logistique).
pub(super) fn demander_pieces(
    (tick, catalogue, tenue, mecaniciens): (Res<Tick>, Res<Catalogue>, Tenue, Res<Mecaniciens>),
    mut aeronefs: Query<(&Aeronef, &Vol, &SurPont, &mut Cellule)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let mut touches: Vec<_> = aeronefs.iter_mut().filter(|(.., c)| c.0.a_reparer()).collect();
    touches.sort_unstable_by_key(|(a, ..)| a.numero);
    for (a, v, pont, mut cellule) in touches {
        let Some(t) = catalogue.aeronef(a.genre) else { continue };
        if v.phase != PhaseVol::Pose || pont.0.is_none() && !base(&catalogue, &tenue, v.pos) {
            if cellule.0.en_reparation() {
                cellule.0.delaisser();
            }
            continue;
        }
        for (ressource, quantite) in cellule.0.manque(&catalogue, &t.reparation, mecaniciens.allures.de(a.numero)) {
            let demandeur = Demandeur::Unite(a.numero);
            demandes.write(Demande { demandeur, pos: v.pos, ressource, secours: None, quantite, portee: 0.0 });
        }
    }
}

/// Pose les pièces livrées : la barre de vie remonte de ce qu'elles permettent (phase Logistique, après le service).
pub(super) fn reparer(
    (tick, catalogue, mecaniciens): (Res<Tick>, Res<Catalogue>, Res<Mecaniciens>),
    mut livraisons: MessageReader<Livraison>,
    mut aeronefs: Query<(&Aeronef, &mut Cellule)>,
) {
    let touches = aeronefs.iter_mut().filter(|(_, c)| c.0.en_reparation()).filter_map(|(x, c)| {
        let r = &catalogue.aeronef(x.genre)?.reparation;
        Some((x.numero, r, mecaniciens.allures.de(x.numero), &mut c.into_inner().0))
    });
    travail::reparer(&tick, &mut livraisons, touches);
}

/// Les aéronefs avariés, et ceux qui viennent d'être détruits, pour les alertes.
#[derive(SystemParam)]
pub struct Touches<'w, 's> {
    aeronefs: Query<'w, 's, (&'static Aeronef, &'static Vol, &'static Cellule)>,
    epaves: Res<'w, Epaves>,
}

impl Touches<'_, '_> {
    /// Une alerte pour chacun : son numéro, où il est ; pour une épave, pendant `duree` ticks.
    pub fn alertes(&self, tick: u64, duree: u64) -> Vec<(u32, GenreAlerte, Pos)> {
        let avaries = self.aeronefs.iter().filter(|x| x.2.0.avarie()).map(|(a, v, _)| (a.numero, v.pos));
        let recentes = self.epaves.0.iter().filter(|e| tick.saturating_sub(e.depuis) < duree);
        let touches = avaries.chain(recentes.map(|e| (e.numero, e.pos)));
        touches.map(|(numero, pos)| (numero, GenreAlerte::AeronefAvarie, pos)).collect()
    }
}
