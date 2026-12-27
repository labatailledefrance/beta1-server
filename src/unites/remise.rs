//! Remise en route des véhicules civils abandonnés (SYSTEMES.md, véhicules civils trouvés).
//!
//! Quelques épaves au bord des routes peuvent repartir, dans l'état où la même fonction les donne au serveur et au client
//! ([`Trouvee`]) : batterie à plat, sans clés, réservoir vide ou presque, barre de vie entamée.
//!
//! - L'ordre [`Ordre::RemettreEnRoute`] ([`suivre`]) : les unités à pied rejoignent l'épave ; la première arrivée, apte,
//!   y travaille le temps que son état demande, les autres attendent autour. Batterie à plat, il leur faut un véhicule en
//!   état de rouler à côté, pour les câbles.
//! - Remise en route ([`Repartie`]), l'épave quitte la chaussée au tick suivant et devient un véhicule ([`deployer`]) de la
//!   formation de qui l'a réparée. Son domaine lui donne l'état trouvé ([`Trouve`]), et les unités y montent : il n'a pas
//!   d'équipage, l'une d'elles le conduit ([`super::conduite`]).
//!
//! Le carburant d'une épave ne passe pas dans un autre réservoir, et sa barre de vie ne se répare qu'en atelier : trop
//! abîmée, elle est immobilisée, et un dépanneur l'y remorque.

use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::RemiseEnRoute;
use beta1_common::epaves::Trouvee;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;

use super::{
    Deploiement, Intention, Mobile, Ordre, ProchaineUnite, RAYON_VEHICULE, Trajet, Unite, praticable, sans_chemin,
};
use crate::app::{Phase, Tick, ticks_de};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::sante::Sante;
use crate::tiles::terrain::{EpaveAuSol, case};
use crate::tiles::{Debloquer, MiseEnService, Rouverture, TileActive, TilesActives};
use crate::vehicules::{Avaries, Carburant, Trouve, a_l_arret};

/// Écart d'une place de travail à la carrosserie (m).
const ECART: f32 = 1.0;
/// On y travaille à moins de cela de la carrosserie (m).
const PORTEE: f32 = 2.5;
/// Écart entre deux personnes autour d'une épave (m).
const COUDEES: f32 = 1.0;

/// Une épave remise en route (phase Decision) : au tick suivant, ses cases se rouvrent ([`Debloquer`]) et c'est un véhicule.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Repartie {
    /// Son centre.
    pub pos: Pos,
    /// Son cap (rad).
    pub cap: f32,
    /// Son rang dans la tile.
    pub epave: u32,
    /// L'état où on l'a trouvée.
    pub etat: Trouvee,
    /// Formation de l'unité qui y a travaillé.
    pub formation: u32,
}

impl Repartie {
    fn new(pos: Pos, x: &EpaveAuSol, etat: Trouvee, formation: u32) -> Repartie {
        let [dx, dy] = x.emprise.axe;
        Repartie { pos, cap: dy.atan2(dx), epave: x.rang, etat, formation }
    }
}

/// Branche la remise en route sur le plugin des unités : ses véhicules se déploient après les recrues.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_messages::<Repartie>("unites.reparties").add_systems(
        FixedUpdate,
        deployer.in_set(Phase::Tiles).after(MiseEnService).in_set(Deploiement).after(super::recrues::deployer),
    );
}

/// Ordre d'une unité à pied qui reçoit `RemettreEnRoute` ; `None` : une autre consigne, ou un véhicule.
pub(super) fn ordre(consigne: &Consigne, vehicule: bool) -> Option<Ordre> {
    match *consigne {
        Consigne::RemettreEnRoute { pos, epave } if !vehicule => {
            Some(Ordre::RemettreEnRoute { pos, epave, but: None, travail: None })
        }
        _ => None,
    }
}

/// L'épave de rang `epave` dans la tile de `pos`, si elle y est encore et peut repartir ; `None` aussi si la tile n'est
/// pas en service.
fn epave<'a>(
    actives: &TilesActives,
    tiles: &'a Query<&TileActive>,
    pos: Pos,
    epave: u32,
) -> Option<(&'a EpaveAuSol, Trouvee)> {
    let tile = tiles.get(*actives.0.get(&pos.tile)?).ok()?;
    let x = tile.terrain.epaves.iter().find(|x| x.rang == epave)?;
    Some((x, x.trouvee?))
}

/// Une unité qui a l'ordre.
type AuTravail<'a> = (&'a Unite, &'a Mobile, &'a Trajet, Option<&'a Sante>, Mut<'a, Ordre>);

/// Ce que lisent les unités autour d'une épave.
struct Scene<'a, 'w, 's> {
    tick: u64,
    regle: RemiseEnRoute,
    actives: &'a TilesActives,
    tiles: &'a Query<'w, 's, &'static TileActive>,
    avaries: &'a Avaries,
    vehicules: &'a Query<'w, 's, (&'static Unite, &'static Mobile, &'static Carburant)>,
}

impl Scene<'_, '_, '_> {
    /// Un véhicule en état de rouler, à l'arrêt, est à longueur de câbles de `pos`.
    fn courant(&self, pos: Pos) -> bool {
        self.vehicules.iter().any(|(v, m, c)| {
            m.pos.distance(pos) <= self.regle.cables
                && !c.immobile()
                && !self.avaries.immobilise(v.numero)
                && a_l_arret(m)
        })
    }

    /// Fait avancer `equipe`, par numéro croissant, autour de l'épave `x` ; rend la formation de qui vient de la remettre en route.
    fn avancer(&self, (x, etat): (&EpaveAuSol, Trouvee), equipe: &mut [AuTravail<'_>]) -> Option<u32> {
        let centre = x.emprise.centre;
        let mut places: Vec<Pos> = x.emprise.places(ECART);
        places.retain(|p| praticable(self.actives, self.tiles, *p));
        // Partie de loin, une unité ne visait que son centre.
        let choisie = |o: &Ordre| o.but().filter(|b| b.distance(centre) >= ECART);
        // Qui a déjà sa place la garde.
        places.retain(|p| !equipe.iter().filter_map(|(.., o)| choisie(o)).any(|b| b.distance(*p) < COUDEES));
        let pret = !etat.a_plat || self.courant(centre);
        // Celui qui y travaille d'abord, puis le premier arrivé, apte.
        let a_l_ouvrage = |(_, m, _, s, _): &AuTravail<'_>| {
            x.emprise.distance(m.pos) <= PORTEE && s.is_none_or(Sante::peut_travailler)
        };
        let deja = |(.., o): &AuTravail<'_>| matches!(**o, Ordre::RemettreEnRoute { travail: Some(_), .. });
        let ouvrier =
            equipe.iter().filter(|e| pret && a_l_ouvrage(e)).min_by_key(|e| (!deja(e), e.0.numero)).map(|e| e.0.numero);
        let mut fini = None;
        for (u, m, trajet, _, ordre) in equipe {
            let Ordre::RemettreEnRoute { pos, epave, travail, .. } = **ordre else { continue };
            let but = match choisie(ordre) {
                Some(b) if sans_chemin(trajet, b) => {
                    **ordre = Ordre::Tenir;
                    continue;
                }
                Some(b) => b,
                None => {
                    let proche = (0..places.len())
                        .min_by(|&a, &b| m.pos.distance(places[a]).total_cmp(&m.pos.distance(places[b])));
                    // Plus de place : là où elle est, si elle est arrivée ; sinon, au plus près.
                    proche.map_or(m.pos, |k| places.swap_remove(k))
                }
            };
            let travail = (ouvrier == Some(u.numero))
                .then(|| travail.unwrap_or((self.tick, self.tick + ticks_de(etat.duree(&self.regle)))));
            if travail.is_some_and(|(_, fin)| self.tick >= fin) {
                fini = Some(u.formation);
            }
            let suite = Ordre::RemettreEnRoute { pos, epave, but: Some(but), travail };
            if **ordre != suite {
                **ordre = suite;
            }
        }
        fini
    }
}

/// `equipe` monte à bord du véhicule `t`, qu'elle vient de remettre en route : autant que ses places, les autres tiennent.
fn embarquer(t: &Trouve, places: usize, equipe: &mut [AuTravail<'_>]) {
    for (k, (.., ordre)) in equipe.iter_mut().enumerate() {
        let angle = std::f32::consts::TAU * k as f32 / places.max(1) as f32;
        let but = t.pos.offset([RAYON_VEHICULE * angle.cos(), RAYON_VEHICULE * angle.sin()]);
        **ordre = if k < places { Ordre::Embarquer { vehicule: t.unite, but } } else { Ordre::Tenir };
    }
}

/// Fait avancer les ordres `RemettreEnRoute`, épave par épave (phase Decision).
pub(super) fn suivre(
    (tick, catalogue, avaries): (Res<Tick>, Res<Catalogue>, Res<Avaries>),
    (actives, tiles): (Res<TilesActives>, Query<&'static TileActive>),
    mut trouves: MessageReader<Trouve>,
    vehicules: Query<(&'static Unite, &'static Mobile, &'static Carburant)>,
    mut unites: Query<(&Unite, &Mobile, &Trajet, Option<&Sante>, &mut Ordre)>,
    (mut reparties, mut debloquer): (MessageWriter<Repartie>, MessageWriter<Debloquer>),
) {
    let trouves: Vec<Trouve> = trouves.read().copied().collect();
    let mut equipes: BTreeMap<(TileId, u32), (Pos, Vec<AuTravail<'_>>)> = BTreeMap::new();
    for x in &mut unites {
        if let Ordre::RemettreEnRoute { pos, epave, .. } = *x.4 {
            equipes.entry((pos.tile, epave)).or_insert_with(|| (pos, Vec::new())).1.push(x);
        }
    }
    let Some(regle) = catalogue.epaves().and_then(|r| r.remise) else { return };
    let scene =
        Scene { tick: tick.0, regle, actives: &actives, tiles: &tiles, avaries: &avaries, vehicules: &vehicules };
    for ((tile, rang), (pos, mut equipe)) in equipes {
        equipe.sort_unstable_by_key(|(u, ..)| u.numero);
        if let Some(t) = trouves.iter().find(|t| (t.pos.tile, t.epave) == (tile, rang)) {
            let places = catalogue.unite(t.genre).and_then(|x| x.vehicule.as_ref()).map_or(0, |v| v.places);
            embarquer(t, places.into(), &mut equipe);
        } else if !actives.0.contains_key(&tile) {
            // Encore loin : elles y vont, et leur arrivée mettra la tile en service.
            for (.., ordre) in &mut equipe {
                if ordre.but().is_none() {
                    **ordre = Ordre::RemettreEnRoute { pos, epave: rang, but: Some(pos), travail: None };
                }
            }
        } else if let Some(x) = epave(&actives, &tiles, pos, rang) {
            if let Some(formation) = scene.avancer(x, &mut equipe) {
                let (x, etat) = x;
                reparties.write(Repartie::new(x.emprise.centre, x, etat, formation));
                let cases = case(x.centre).map(|k| k as u32).into_iter().collect();
                debloquer.write(Debloquer { tile, cases, de: Rouverture::Epaves });
            }
        } else {
            // Dégagée entre-temps, ou jamais là.
            for (.., ordre) in &mut equipe {
                **ordre = Ordre::Tenir;
            }
        }
    }
}

/// Les épaves remises en route au tick d'avant deviennent des véhicules, à la fin de la formation de qui y a travaillé
/// (phase Tiles).
fn deployer(
    mut lues: MessageReader<Repartie>,
    unites: Query<&Unite>,
    mut prochain: ResMut<ProchaineUnite>,
    mut trouves: MessageWriter<Trouve>,
    mut commands: Commands,
) {
    // Dernier rang de chaque formation servie à ce tick.
    let mut rangs: BTreeMap<u32, u16> = BTreeMap::new();
    for &Repartie { pos, cap, epave, etat, formation } in lues.read() {
        let dernier = || unites.iter().filter(|u| u.formation == formation).map(|u| u.rang).max().unwrap_or(0);
        let rang = rangs.entry(formation).or_insert_with(dernier);
        *rang = rang.saturating_add(1);
        let unite = Unite { numero: prochain.0, genre: etat.unite, formation, rang: *rang };
        prochain.0 += 1;
        let mobile = Mobile { pos, cap, vitesse: [0.0; 2] };
        commands.spawn((unite, mobile, Ordre::Tenir, Intention::default(), Trajet::default()));
        trouves.write(Trouve {
            unite: unite.numero,
            genre: etat.unite,
            pos,
            epave,
            reservoir: etat.reservoir,
            perte: etat.perte,
        });
        info!(numero = unite.numero, "véhicule remis en route dans la formation {formation}");
    }
}

crate::etat::format::sauver_struct!(Trouvee { unite, a_plat, sans_cles, reservoir, perte });
crate::etat::format::sauver_struct!(Repartie { pos, cap, epave, etat, formation });
