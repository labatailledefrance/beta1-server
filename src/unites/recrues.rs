//! Recrues (A-18) : des colons mobilisés, qui deviennent des unités devant la porte de leur logement ; et les véhicules
//! neufs (A-09), devant leur usine.
//!
//! Un colon vit d'ordinaire dans une tile sûre, que personne ne simule (A-14) : sa tile est d'abord mise en
//! service, et il attend jusque-là ([`Attente`]). Il sort sans munitions ; elles viennent d'un dépôt, comme
//! celles de toute unité.

use bevy::prelude::*;

use beta1_common::catalogue::IdUnite;
use beta1_common::geo::Pos;

use super::combat::Feu;
use super::trajet::Trajet;
use super::{Deploiement, ECART_FORMATION, Intention, Mobile, Ordre, ProchaineUnite, Unite, ecart};
use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::sante::Sante;
use crate::tiles::terrain::places_espacees;
use crate::tiles::{ActiverTile, MiseEnService, PERIODE_DEMANDE, TileActive, TilesActives};

/// Places cherchées devant une usine, au plus, pour en trouver une libre à un véhicule neuf.
const PLACES: usize = 64;
/// Ce qui en est plus loin ne gêne pas (m).
const LOIN: f32 = 200.0;

/// Un colon devient une unité, ou un véhicule neuf sort d'usine (phase Entrees).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Recrue {
    /// Son type d'unité.
    pub genre: IdUnite,
    /// Sa formation (D-01).
    pub formation: u32,
    /// Son rang parmi les membres directs.
    pub rang: u16,
    /// Devant quelle porte il sort.
    pub porte: Pos,
    /// Le corps d'une personne ; `None` : un véhicule.
    pub corps: Option<Corps>,
}

/// L'état d'un colon le jour où il devient une unité.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Corps {
    /// Sa faim.
    pub faim: f32,
    /// Sa soif.
    pub soif: f32,
    /// Ce qu'il porte contre le froid.
    pub equipement: u8,
    /// Son expérience du travail (A-18).
    pub experience: f32,
}

impl Corps {
    /// Reposé, avec sa faim, sa soif, ses vêtements et son expérience ; sans provisions.
    fn sante(self) -> Sante {
        let Corps { faim, soif, equipement, experience } = self;
        Sante { faim, soif, equipement, experience, ..Sante::neuve(None) }
    }
}

/// Une recrue vient d'être déployée (phase Tiles) : elle prendra la consigne de sa formation.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recrutee {
    /// Son numéro.
    pub unite: u32,
}

/// Recrues dont la tile n'est pas encore en service.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Attente(Vec<Recrue>);

/// Branche les recrues sur le plugin des unités : déployées après les groupes du scénario.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_ressource::<Attente>("unites.recrues")
        .init_resource::<Attente>()
        .add_message::<Recrue>()
        .add_message::<Recrutee>()
        .add_systems(
            FixedUpdate,
            deployer.in_set(Phase::Tiles).after(MiseEnService).in_set(Deploiement).after(super::deployer),
        );
}

/// Déploie les recrues dont la tile est en service, dans l'ordre de leur appel, et demande celle des autres.
#[allow(clippy::too_many_arguments)]
pub(super) fn deployer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    (actives, tiles): (Res<TilesActives>, Query<&TileActive>),
    presentes: Query<(&Unite, &Mobile)>,
    mut lues: MessageReader<Recrue>,
    mut attente: ResMut<Attente>,
    mut prochain: ResMut<ProchaineUnite>,
    (mut activer, mut recrutees): (MessageWriter<ActiverTile>, MessageWriter<Recrutee>),
    mut commands: Commands,
) {
    let nouvelles = !lues.is_empty();
    if nouvelles {
        attente.0.extend(lues.read());
    }
    if attente.0.is_empty() {
        return;
    }
    let demander = nouvelles || tick.0.is_multiple_of(PERIODE_DEMANDE);
    let mut restantes = Vec::new();
    // Celles d'une même porte ensemble : chacune à sa place.
    for groupe in std::mem::take(&mut attente.0).chunk_by(|a, b| a.porte == b.porte) {
        let porte = groupe[0].porte;
        let Some(tile) = actives.0.get(&porte.tile).and_then(|&e| tiles.get(e).ok()) else {
            if demander {
                activer.write(ActiverTile(porte.tile));
            }
            restantes.extend_from_slice(groupe);
            continue;
        };
        // Un véhicule à son écart de tout ce qui est déjà là ; faute de place, avec les autres.
        let ecart = groupe.iter().map(|r| ecart(&catalogue, r.genre)).fold(ECART_FORMATION, f32::max);
        let mut places = if groupe.iter().all(|r| r.corps.is_some()) {
            places_espacees(&tile.terrain, porte, groupe.len(), ECART_FORMATION, 0)
        } else {
            let prises: Vec<Pos> = presentes.iter().map(|(_, m)| m.pos).filter(|p| p.distance(porte) < LOIN).collect();
            let toutes = places_espacees(&tile.terrain, porte, groupe.len() + PLACES, ecart, 0);
            let (libres, autres): (Vec<Pos>, Vec<Pos>) =
                toutes.into_iter().partition(|p| prises.iter().all(|q| q.distance(*p) >= ecart / 2.0));
            [libres, autres].concat()
        };
        places.truncate(groupe.len());
        for (r, pos) in groupe.iter().zip(places) {
            let unite = Unite { numero: prochain.0, genre: r.genre, formation: r.formation, rang: r.rang };
            prochain.0 += 1;
            let mobile = Mobile { pos, cap: 0.0, vitesse: [0.0; 2] };
            let mut e = commands.spawn((unite, mobile, Ordre::Tenir, Intention::default(), Trajet::default()));
            if let Some(c) = r.corps {
                e.insert(c.sante());
            }
            if let Some(t) = catalogue.unite(r.genre).filter(|t| !t.armes.is_empty()) {
                e.insert(Feu::new(t.armes.iter().map(|_| Default::default()), mobile.cap));
            }
            recrutees.write(Recrutee { unite: unite.numero });
        }
    }
    attente.0 = restantes;
}

crate::etat::format::sauver_struct!(Corps { faim, soif, equipement, experience });
crate::etat::format::sauver_struct!(Recrue { genre, formation, rang, porte, corps });
crate::etat::format::sauver_newtype!(Attente);
