//! Recrues (A-18) : des colons mobilisés, qui deviennent des unités devant la porte de leur logement.
//!
//! Un colon vit d'ordinaire dans une tile sûre, que personne ne simule (A-14) : sa tile est d'abord mise en
//! service, et il attend jusque-là ([`Attente`]). Il sort sans munitions ; elles viennent d'un dépôt, comme
//! celles de toute unité.

use bevy::prelude::*;

use beta1_common::catalogue::IdUnite;
use beta1_common::geo::Pos;

use super::combat::Feu;
use super::trajet::Trajet;
use super::{Deploiement, ECART_FORMATION, Intention, Mobile, Ordre, ProchaineUnite, Unite};
use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::sante::Sante;
use crate::tiles::terrain::places_espacees;
use crate::tiles::{ActiverTile, MiseEnService, PERIODE_DEMANDE, TileActive, TilesActives};

/// Un colon devient une unité (phase Entrees).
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
    /// Sa faim.
    pub faim: f32,
    /// Sa soif.
    pub soif: f32,
    /// Ce qu'il porte contre le froid.
    pub equipement: u8,
}

impl Recrue {
    /// Reposé, avec sa faim, sa soif et ses vêtements ; sans provisions ni expérience.
    fn sante(&self) -> Sante {
        Sante { faim: self.faim, soif: self.soif, equipement: self.equipement, ..Sante::neuve(None) }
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
        for (r, pos) in groupe.iter().zip(places_espacees(&tile.terrain, porte, groupe.len(), ECART_FORMATION, 0)) {
            let unite = Unite { numero: prochain.0, genre: r.genre, formation: r.formation, rang: r.rang };
            prochain.0 += 1;
            let mobile = Mobile { pos, cap: 0.0, vitesse: [0.0; 2] };
            let mut e =
                commands.spawn((unite, mobile, r.sante(), Ordre::Tenir, Intention::default(), Trajet::default()));
            if let Some(t) = catalogue.unite(r.genre).filter(|t| !t.armes.is_empty()) {
                e.insert(Feu::new(t.armes.iter().map(|_| Default::default()), mobile.cap));
            }
            recrutees.write(Recrutee { unite: unite.numero });
        }
    }
    attente.0 = restantes;
}

crate::etat::format::sauver_struct!(Recrue { genre, formation, rang, porte, faim, soif, equipement });
crate::etat::format::sauver_newtype!(Attente);
