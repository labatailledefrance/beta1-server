//! Formations créées en cours de partie : levées parmi les colons (A-18), ou faites d'unités sorties
//! d'instruction (G-06). Le modèle du catalogue et ses subordonnées entrent dans l'organigramme, avec pour
//! consigne de se rassembler au point demandé ; chaque colon levé ([`Leves`]) y prend une place et devient
//! une unité ([`Recrue`]), chaque unité instruite ([`Instruites`]) y prend la sienne ([`Promotion`]). Elles
//! prennent la consigne de leur formation en y arrivant ([`Recrutee`](crate::unites::Recrutee)), comme celles
//! qu'un navire met à terre.
//!
//! L'équipage éjecté d'un avion perdu ([`EquipageAuSol`]) devient de même un groupe ad hoc, sans modèle, qui tient où il a
//! touché terre : à récupérer. Un véhicule neuf ([`EnginAPlacer`]) en fait un à lui seul, devant son usine.

use bevy::prelude::*;

use beta1_common::catalogue::{Echelon, Engin, IdFormation, IdRecette, IdUnite};
use beta1_common::geo::Pos;

use super::{ECART_AD_HOC, Formation, Membres, NORD, Organigramme, Pose};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::colons::Leves;
use crate::largages::EquipageAuSol;
use crate::production::{EnginAPlacer, EnginPlace};
use crate::routes::Routes;
use crate::unites::{Corps, Instruites, Promotion, Recrue};

/// Une place dans une formation : son numéro, le rang parmi ses membres directs, le type d'unité.
type Place = (u32, u16, IdUnite);

/// Crée la formation `modele` et ses subordonnées, rassemblées en `zone` : son numéro, et leurs places dans
/// l'ordre de commandement.
fn creer(
    organigramme: &mut Organigramme,
    catalogue: &Catalogue,
    modele: IdFormation,
    zone: Pos,
    tick: u64,
) -> Option<(u32, Vec<Place>)> {
    let pose = Pose { regiment: None, navire: None, rayon: 0.0, cap: NORD };
    let mut groupes = Vec::new();
    let n = organigramme.poser(catalogue, &mut groupes, modele, zone, None, 0, &pose)?;
    // Le dispositif ne place que les formations qui ont des unités : leurs places, avant leurs numéros.
    let rangs = |k: usize| (0..k as u16).map(|rang| (rang, u32::MAX)).collect();
    let membres: Membres = groupes.iter().map(|(f, g)| (*f, rangs(g.membres.len()))).collect();
    organigramme.repartir(n, zone, NORD, tick, &membres, &mut Vec::new());
    let places = groupes
        .iter()
        .flat_map(|(f, g)| g.membres.iter().enumerate().map(|(rang, genre)| (*f, rang as u16, *genre)))
        .collect();
    Some((n, places))
}

/// Crée les formations levées à ce tick, dans l'ordre des levées.
pub(super) fn lever(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut leves: MessageReader<Leves>,
    mut organigramme: ResMut<Organigramme>,
    mut recrues: MessageWriter<Recrue>,
) {
    for l in leves.read() {
        let Some((n, places)) = creer(&mut organigramme, &catalogue, l.modele, l.zone, tick.0) else { continue };
        recrues.write_batch(places.into_iter().zip(&l.recrues).map(|((formation, rang, genre), c)| Recrue {
            genre,
            formation,
            rang,
            porte: c.porte,
            corps: Some(Corps { faim: c.faim, soif: c.soif, equipement: c.equipement, experience: c.experience }),
        }));
        info!("formation {n} levée : {} colons mobilisés", l.recrues.len());
    }
}

/// Crée les formations sorties d'instruction à ce tick : leurs unités quittent celle d'avant, et les ordres
/// qu'elles avaient reçus pour elles.
pub(super) fn rassembler(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut instruites: MessageReader<Instruites>,
    mut organigramme: ResMut<Organigramme>,
    mut promotions: MessageWriter<Promotion>,
) {
    for i in instruites.read() {
        let Some((n, places)) = creer(&mut organigramme, &catalogue, i.modele, i.zone, tick.0) else { continue };
        for ((formation, rang, genre), &unite) in places.into_iter().zip(&i.unites) {
            organigramme.propres.remove(&unite);
            promotions.write(Promotion { unite, genre, formation, rang });
        }
        info!("formation {n} instruite : {} unités", i.unites.len());
    }
}

/// Crée le groupe de chaque équipage éjecté qui vient de toucher terre : ses membres deviennent des unités, sans arme ni
/// provisions.
pub(super) fn recueillir(
    mut au_sol: MessageReader<EquipageAuSol>,
    mut organigramme: ResMut<Organigramme>,
    mut recrues: MessageWriter<Recrue>,
) {
    if au_sol.is_empty() {
        return;
    }
    let arrives: Vec<EquipageAuSol> = au_sol.read().copied().collect();
    for equipage in arrives.chunk_by(|a, b| a.aeronef == b.aeronef) {
        let n = organigramme.creer(Formation::neuve(None, Echelon::Groupe, None, 0, ECART_AD_HOC));
        recrues.write_batch(equipage.iter().enumerate().map(|(rang, x)| Recrue {
            genre: x.genre,
            formation: n,
            rang: rang as u16,
            porte: x.pos,
            corps: Some(Corps::default()),
        }));
        info!("équipage de l'avion {} au sol : {} personnes, groupe {n}", equipage[0].aeronef, equipage.len());
    }
}

/// Crée le groupe de chaque véhicule qu'une usine vient de finir : il sort sur la route la plus proche d'elle qu'il peut
/// prendre, où il y a toujours de la place ; sans route à portée, devant elle.
pub(super) fn livrer(
    (catalogue, routes): (Res<Catalogue>, Res<Routes>),
    mut finis: MessageReader<EnginAPlacer>,
    mut organigramme: ResMut<Organigramme>,
    mut recrues: MessageWriter<Recrue>,
    mut places: MessageWriter<EnginPlace>,
) {
    for f in finis.read() {
        let Some(neuf) = catalogue.recette(IdRecette(f.recette)).and_then(|r| r.engin) else { continue };
        let Engin::Unite(genre) = neuf.quoi else { continue };
        let route = routes.0.as_ref().zip(catalogue.unite(genre));
        let route = route.and_then(|(r, t)| r.accrocher(t.itineraire, f.pos, neuf.portee.into()));
        let porte = route.map_or(f.pos, |a| a.pos());
        let formation = organigramme.creer(Formation::neuve(None, Echelon::Groupe, None, 0, ECART_AD_HOC));
        recrues.write(Recrue { genre, formation, rang: 0, porte, corps: None });
        places.write(EnginPlace { lieu: f.lieu, equipage: neuf.equipage });
        info!("véhicule neuf : groupe {formation}");
    }
}
