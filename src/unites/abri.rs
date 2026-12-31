//! **Réflexe d'abri** (D-02) : un groupe à pied qui tient sa position, au combat et trop menacé, se
//! met à l'abri dans un véhicule ou un bâtiment. Ses seuils sont ceux du type de son chef, au
//! catalogue ([`beta1_common::catalogue::Abri`]).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;

use super::combat::Feu;
use super::trajet::Trajet;
use super::{Dedans, Mobile, Mordue, Motorises, Ordre, Postee, Unite, en_place};
use crate::app::{Tick, a_son_tour, secondes};
use crate::batiments::{self, Degats, FeuxBatiments};
use crate::catalogue::{Catalogue, IdUnite};
use crate::commandement::{Cible, OrdreRecu, Organigramme};
use crate::horaire;
use crate::tiles::{TileActive, TilesActives};
use crate::vehicules::Passagers;
use crate::zombies::Zombies;
use crate::zombies::batiments::ZombiesDedans;

/// Période du réflexe (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Un groupe est au combat s'il a tiré, ou été mordu, depuis moins que cela (ticks) : 10 s.
const COMBAT_RECENT: u64 = secondes(10);

/// Un groupe à pied, au tick du réflexe.
#[derive(Default)]
struct Groupe {
    /// Membres au sol : (rang, numéro, type, position).
    membres: Vec<(u16, u32, IdUnite, Pos)>,
    /// Membres vivants, mais pas au sol avec les autres (à bord, partis au dépôt) : ni menacés, ni perdus.
    ailleurs: u32,
    /// Un membre a un ordre en cours, est déjà entré, ou posté dans une tour : le groupe n'en change pas.
    occupe: bool,
    /// Un membre a tiré, ou a été mordu, depuis moins de [`COMBAT_RECENT`].
    au_combat: bool,
}

/// Ce que le réflexe lit d'une unité.
type Etats = (
    &'static Unite,
    Option<&'static Mobile>,
    (&'static Ordre, &'static Trajet),
    Option<&'static Feu>,
    Option<&'static Mordue>,
    Has<Dedans>,
    Has<Postee>,
);

/// Une fois par seconde, un groupe à pied sans ordre et au combat s'abrite, comme sur un ordre, si
/// les zombies en chasse autour de son chef sont trop nombreux pour lui, ou s'il a déjà trop perdu
/// ([`beta1_common::catalogue::Abri::decide`]) : il embarque dans le véhicule ami le plus proche qui a assez de places
/// libres, et qui n'est pas ouvert, ou, sinon, entre dans le bâtiment le plus proche qui peut tous les loger et où aucun
/// zombie n'est entré, ni en feu ni perdu. Tout nouvel ordre l'annule.
#[allow(clippy::too_many_arguments)]
pub(super) fn abriter(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    organigramme: Res<Organigramme>,
    (actives, terrains, zombies, zombies_dedans): (
        Res<TilesActives>,
        Query<&TileActive>,
        Query<&Zombies>,
        Res<ZombiesDedans>,
    ),
    (feux, degats, motorises): (Res<FeuxBatiments>, Res<Degats>, Res<Motorises>),
    unites: Query<Etats>,
    vehicules: Query<(&Unite, &Mobile, &Passagers)>,
    occupants: Query<&Dedans>,
    mut ordres: MessageWriter<OrdreRecu>,
) {
    if !a_son_tour(tick.0, PERIODE, horaire::ABRI) {
        return;
    }
    let mut occupes: BTreeMap<(TileId, u64), u32> = BTreeMap::new();
    for d in &occupants {
        *occupes.entry((d.tile, d.batiment)).or_default() += 1;
    }
    for (numero, g) in groupes(tick.0, &catalogue, &motorises, &unites) {
        if g.occupe || !g.au_combat {
            continue;
        }
        let n = g.membres.len() as u32;
        let Some(&(.., genre, chef)) = g.membres.iter().min_by_key(|x| (x.0, x.1)) else { continue };
        let Some(abri) = catalogue.unite(genre).map(|t| t.abri) else { continue };
        let tiles: BTreeSet<TileId> = (-1..=1)
            .flat_map(|dy| (-1..=1).map(move |dx| TileId { ix: chef.tile.ix + dx, iy: chef.tile.iy + dy }))
            .collect();
        let en_chasse = tiles
            .iter()
            .filter_map(|x| actives.0.get(x).and_then(|&e| zombies.get(e).ok()).map(|z| (*x, z)))
            .flat_map(|(tile, z)| z.en_quete().map(move |z| Pos { tile, local: z.local }))
            .filter(|p| p.distance(chef) < abri.rayon_menace)
            .count() as u32;
        let complet = effectif_complet(&catalogue, &organigramme, numero).saturating_sub(g.ailleurs);
        if !abri.decide(n, complet, en_chasse) {
            continue;
        }
        let vehicule = vehicules
            .iter()
            .filter(|(v, m, p)| {
                let t = catalogue.unite(v.genre).and_then(|t| t.vehicule.as_ref()).filter(|x| x.ouvert.is_none());
                let places = t.map_or(0, |x| x.places);
                u32::from(places).saturating_sub(p.liste.len() as u32) >= n && m.pos.distance(chef) < abri.portee
            })
            .map(|(v, m, _)| (m.pos.distance(chef), v.numero))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let consigne = match vehicule {
            Some((_, numero)) => Consigne::Embarquer { vehicule: numero },
            None => {
                let batiment = tiles
                    .iter()
                    .filter_map(|x| actives.0.get(x).and_then(|&e| terrains.get(e).ok()).map(|a| (*x, a)))
                    .flat_map(|(x, a)| a.terrain.batiments.iter().map(move |b| (x, *b)))
                    .filter(|(x, b)| {
                        let deja = occupes.get(&(*x, b.id)).copied().unwrap_or(0);
                        b.capacite.saturating_sub(deja) >= n && zombies_dedans.nombre(*x, b.id) == 0
                    })
                    .map(|(x, b)| (Pos { tile: x, local: b.porte }.distance(chef), x, b.id))
                    .filter(|&(d, t, b)| d < abri.portee && batiments::habitable(&feux, &degats, t, b))
                    .min_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
                let Some((_, tile, batiment)) = batiment else { continue };
                Consigne::Entrer { tile, batiment }
            }
        };
        let mut numeros: Vec<u32> = g.membres.iter().map(|x| x.1).collect();
        numeros.sort_unstable();
        // Un réflexe : ordre propre au groupe, que son chef ne remplace pas (D-01).
        ordres.write(OrdreRecu { origine: 0, cible: Cible::Unites(numeros), consigne });
    }
}

/// Les groupes à pied, par numéro de formation. Celui qui attend son véhicule n'est pas sans ordre.
fn groupes(tick: u64, catalogue: &Catalogue, motorises: &Motorises, unites: &Query<Etats>) -> BTreeMap<u32, Groupe> {
    let mut groupes: BTreeMap<u32, Groupe> = BTreeMap::new();
    for (u, m, (o, trajet), feu, mordue, dedans, postee) in unites {
        if catalogue.est_vehicule(u.genre) {
            continue;
        }
        let g = groupes.entry(u.formation).or_default();
        let Some(m) = m.filter(|_| !matches!(o, Ordre::SeRavitailler { .. })) else {
            g.ailleurs += 1;
            continue;
        };
        g.membres.push((u.rang, u.numero, u.genre, m.pos));
        g.occupe |= !en_place(o, trajet) || dedans || postee || motorises.emmene(u.numero);
        g.au_combat |= feu.is_some_and(|f| f.total() > 0 && f.dernier() + COMBAT_RECENT > tick)
            || mordue.is_some_and(|x| x.depuis + COMBAT_RECENT > tick);
    }
    groupes
}

/// Fantassins du modèle de la formation `numero` ; 0 pour un groupe ad hoc, qui n'en a pas : ses
/// pertes ne se jugent pas.
fn effectif_complet(catalogue: &Catalogue, organigramme: &Organigramme, numero: u32) -> u32 {
    organigramme
        .formations
        .get(&numero)
        .and_then(|f| catalogue.formation(f.modele?))
        .map_or(0, |t| t.membres.iter().filter(|&&x| !catalogue.est_vehicule(x)).count() as u32)
}
