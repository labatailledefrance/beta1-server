//! **Binômes** (D-02) : une arme servie à deux ([`TypeArme::servie`] : mitrailleuse sur trépied, poste de missile, fusil
//! d'élite) veut un second à côté de son tireur. Sans ordre, un camarade apte de son groupe, à pied et assez près, le
//! seconde ; seul, le tireur recharge plus lentement ou tire moins juste ([`TypeArme::facteurs`]).
//!
//! Un second ne sert qu'un tireur, et un tireur secondé ne sert personne ; il garde son arme et s'en sert. Un
//! **pourvoyeur** porte en plus les bandes du tireur ([`Dotation::a_passer`]) : il les lui passe à mesure, et c'est lui
//! qui se vide le premier.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::combat::Feu;
use super::{Mobile, Unite};
use crate::app::Tick;
use crate::catalogue::{Catalogue, Dotation, IdArme, IdUnite, TypeArme};
use crate::sante::Sante;

/// Période où les binômes se forment et se passent leurs munitions (ticks) : 1 s.
const PERIODE: u64 = crate::app::secondes(1);

/// Le second de chaque tireur d'une arme servie à deux, par numéro.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct Binomes(pub BTreeMap<u32, u32>);

crate::etat::format::sauver_newtype!(Binomes);

/// Un soldat apte, à pied, d'un groupe qui a un tireur.
struct Soldat {
    entite: Entity,
    numero: u32,
    genre: IdUnite,
    rang: u16,
    pos: Pos,
    /// L'arme servie à deux qu'il tire, et la portée où se tient le second.
    tire: Option<(IdArme, f32)>,
    /// L'arme dont il porte les coups pour un autre.
    passe: Option<IdArme>,
}

/// L'arme servie à deux du type `genre`, qu'il la tire (`passe` faux) ou en porte les coups pour un autre.
fn servie(catalogue: &Catalogue, genre: IdUnite, passe: bool) -> Option<(IdArme, f32)> {
    let armes = catalogue.unite(genre).filter(|t| t.vehicule.is_none())?.armes.iter();
    let sert = |a: &TypeArme| a.servie.map(|s| s.portee);
    armes.filter(|d| d.a_passer == passe).find_map(|d| Some((d.arme, catalogue.arme(d.arme).and_then(sert)?)))
}

/// Les binômes d'un groupe : (place du tireur, place de son second). Les tireurs choisissent dans l'ordre du
/// commandement ; d'abord qui porte leurs bandes, puis qui n'a pas d'arme à servir, puis le plus proche.
fn apparier(groupe: &[Soldat]) -> Vec<(usize, usize)> {
    let mut tireurs: Vec<usize> = (0..groupe.len()).filter(|&k| groupe[k].tire.is_some()).collect();
    tireurs.sort_unstable_by_key(|&k| (groupe[k].rang, groupe[k].numero));
    let mut pris: BTreeSet<usize> = BTreeSet::new();
    let mut binomes = Vec::new();
    for t in tireurs {
        let Some((arme, portee)) = groupe[t].tire.filter(|_| !pris.contains(&t)) else { continue };
        let cle = |k: usize| {
            let s = &groupe[k];
            (s.passe != Some(arme), s.tire.is_some(), s.pos.distance(groupe[t].pos), s.numero)
        };
        let libres = (0..groupe.len()).filter(|k| *k != t && !pris.contains(k)).map(|k| (cle(k), k));
        let second = libres
            .filter(|(c, _)| c.2 <= portee)
            .min_by(|(a, _), (b, _)| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)).then(a.3.cmp(&b.3)));
        if let Some((_, s)) = second {
            pris.extend([t, s]);
            binomes.push((t, s));
        }
    }
    binomes
}

/// Une fois par seconde, avant les tirs : forme les binômes, et le pourvoyeur refait la dotation de son tireur.
pub(super) fn former(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    soldats: Query<(Entity, &Unite, &Mobile, Option<&Sante>)>,
    mut feux: Query<&mut Feu>,
    mut binomes: ResMut<Binomes>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    // Les groupes qui ont un tireur : peu de types d'unités ont une arme servie à deux.
    let avec_tireur: BTreeSet<u32> = soldats
        .iter()
        .filter(|(_, u, ..)| servie(&catalogue, u.genre, false).is_some())
        .map(|(_, u, ..)| u.formation)
        .collect();
    let mut groupes: BTreeMap<u32, Vec<Soldat>> = BTreeMap::new();
    for (entite, u, m, sante) in &soldats {
        if !avec_tireur.contains(&u.formation)
            || catalogue.est_vehicule(u.genre)
            || !sante.is_none_or(Sante::peut_tirer)
        {
            continue;
        }
        groupes.entry(u.formation).or_default().push(Soldat {
            entite,
            numero: u.numero,
            genre: u.genre,
            rang: u.rang,
            pos: m.pos,
            tire: servie(&catalogue, u.genre, false),
            passe: servie(&catalogue, u.genre, true).map(|(a, _)| a),
        });
    }
    let mut formes = BTreeMap::new();
    for groupe in groupes.values() {
        for (t, s) in apparier(groupe) {
            let (t, s) = (&groupe[t], &groupe[s]);
            formes.insert(t.numero, s.numero);
            if let Some((arme, _)) = t.tire.filter(|(a, _)| s.passe == Some(*a)) {
                passer(&catalogue, arme, (t, s), &mut feux);
            }
        }
    }
    // Écrit s'il change : la vue ne revoit les tireurs qu'à ce moment.
    if binomes.0 != formes {
        binomes.0 = formes;
    }
}

/// Le second passe au tireur ce qui manque à sa dotation de l'arme `arme`, dans la limite de ce qu'il porte.
fn passer(catalogue: &Catalogue, arme: IdArme, (tireur, second): (&Soldat, &Soldat), feux: &mut Query<&mut Feu>) {
    // La place de l'arme chez l'un et l'autre, et la dotation du tireur.
    let place = |s: &Soldat| {
        let t = catalogue.unite(s.genre)?;
        t.armes.iter().enumerate().find(|(_, d)| d.arme == arme).map(|(k, d)| (k, *d))
    };
    let (Some((kt, Dotation { coups, .. })), Some((ks, _))) = (place(tireur), place(second)) else { return };
    let Ok([mut a, mut b]) = feux.get_many_mut([tireur.entite, second.entite]) else { return };
    for (j, dotation) in coups.into_iter().enumerate() {
        let (Some(x), Some(y)) = (a.armes.get(kt), b.armes.get(ks)) else { return };
        let n = dotation.saturating_sub(x.munitions[j]).min(y.munitions[j]);
        if n > 0 {
            a.armes[kt].munitions[j] += n;
            b.armes[ks].munitions[j] -= n;
        }
    }
}

#[cfg(test)]
mod tests {
    use beta1_common::geo::TileId;

    use super::*;

    /// Un soldat de numéro et de rang `n`, à `x` m.
    fn soldat(n: u32, x: f32, tire: Option<u16>, passe: Option<u16>) -> Soldat {
        Soldat {
            entite: Entity::PLACEHOLDER,
            numero: n,
            genre: IdUnite(0),
            rang: n as u16,
            pos: Pos { tile: TileId { ix: 146, iy: 6837 }, local: [x, 0.0] },
            tire: tire.map(|a| (IdArme(a), 10.0)),
            passe: passe.map(IdArme),
        }
    }

    #[test]
    fn le_pourvoyeur_d_abord_puis_qui_n_a_rien_a_servir_puis_le_plus_proche() {
        let groupe = [
            soldat(0, 1.0, None, None),
            soldat(1, 0.0, Some(3), None),
            soldat(2, 9.0, None, Some(3)),
            soldat(3, 2.0, Some(5), None),
        ];
        // Le tireur 1 prend son pourvoyeur, même plus loin ; le 3, le chef, qui est libre.
        assert_eq!(apparier(&groupe), [(1, 2), (3, 0)]);
        // Son pourvoyeur trop loin : le plus proche ; plus personne pour le 3.
        let groupe = [soldat(0, 1.0, None, None), soldat(1, 0.0, Some(3), None), soldat(2, 11.0, None, Some(3))];
        assert_eq!(apparier(&groupe), [(1, 0)]);
    }

    #[test]
    fn trois_tireurs_font_un_binome_et_un_tireur_seul() {
        let groupe = [0, 1, 2].map(|n| soldat(n, n as f32, Some(3), None));
        assert_eq!(apparier(&groupe), [(0, 1)], "le deuxième sert le premier, le troisième est seul");
        assert!(apparier(&[soldat(0, 0.0, Some(3), None)]).is_empty());
    }
}
