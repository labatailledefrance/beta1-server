//! Formations levées en cours de partie parmi les colons (A-18) : le modèle du catalogue et ses subordonnées
//! entrent dans l'organigramme, avec pour consigne de se rassembler au point de l'ordre ; chaque colon levé
//! ([`Leves`]) y prend une place, et devient une unité ([`Recrue`]). Les unités prennent la consigne de leur
//! formation en arrivant ([`Recrutee`](crate::unites::Recrutee)), comme celles qu'un navire met à terre.

use bevy::prelude::*;

use super::{Membres, NORD, Organigramme, Pose};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::colons::Leves;
use crate::unites::Recrue;

/// Crée les formations levées à ce tick, dans l'ordre des levées.
pub(super) fn lever(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut leves: MessageReader<Leves>,
    mut organigramme: ResMut<Organigramme>,
    mut recrues: MessageWriter<Recrue>,
) {
    for l in leves.read() {
        let pose = Pose { regiment: None, navire: None, rayon: 0.0, cap: NORD };
        let mut groupes = Vec::new();
        let Some(n) = organigramme.poser(&catalogue, &mut groupes, l.modele, l.zone, None, 0, &pose) else { continue };
        // Le dispositif ne place que les formations qui ont des unités : leurs places, avant leurs numéros.
        let rangs = |k: usize| (0..k as u16).map(|rang| (rang, u32::MAX)).collect();
        let membres: Membres = groupes.iter().map(|(f, g)| (*f, rangs(g.membres.len()))).collect();
        organigramme.repartir(n, l.zone, NORD, tick.0, &membres, &mut Vec::new());
        let places = groupes
            .iter()
            .flat_map(|(f, g)| g.membres.iter().enumerate().map(|(rang, genre)| (*f, rang as u16, *genre)));
        recrues.write_batch(places.zip(&l.recrues).map(|((formation, rang, genre), c)| Recrue {
            genre,
            formation,
            rang,
            porte: c.porte,
            faim: c.faim,
            soif: c.soif,
            equipement: c.equipement,
        }));
        info!("formation {n} levée : {} colons mobilisés", l.recrues.len());
    }
}
