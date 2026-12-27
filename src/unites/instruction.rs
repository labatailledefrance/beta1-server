//! Instruction (G-06, A-18) : des unités deviennent, dans un camp d'entraînement, une formation d'un autre
//! genre (des miliciens un groupe de combat, des fantassins aguerris une équipe de forces spéciales).
//!
//! - Chacune apprend pour elle ([`Eleve`]) : une seconde par seconde passée au camp, tant qu'il est tenu ([`Tenue`]).
//!   Appelée ailleurs, elle garde ce qu'elle a appris, et le reprend si on l'y renvoie. Inapte (A-18), elle n'apprend pas.
//! - Assez d'instruites au même camp, et la formation est faite ([`Instruites`]) : le commandement la crée et
//!   donne sa place à chacune ([`Promotion`]), la plus aguerrie d'abord.
//! - Elle garde son expérience, sa santé, sa position ; ses armes sont neuves et vides, comme celles d'une recrue.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use bevy::prelude::*;

use beta1_common::catalogue::{IdFormation, IdUnite, Instruction};
use beta1_common::geo::Pos;
use beta1_common::protocol::Consigne;

use super::{Dedans, Mobile, Ordre, OrdreJoueur, ReceptionOrdres, Recrutee, Unite, armer};
use crate::app::{Phase, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::lieux::{Lieux, Tenue};
use crate::sante::Sante;

/// Pas de l'instruction (s).
const PAS: u64 = 1;
/// Le même (ticks).
const PERIODE: u64 = secondes(PAS);
/// Une instruction finie se dit pendant ce temps (ticks).
const NOUVELLE: u64 = secondes(60);

/// Ce qu'une unité a appris pour devenir membre d'une formation.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Eleve {
    /// Modèle de la formation : en commencer un autre remet à zéro.
    pub modele: IdFormation,
    /// Temps déjà passé (s).
    pub fait: f32,
}

/// Assez d'unités sont instruites pour faire une formation.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct Instruites {
    /// Son modèle.
    pub modele: IdFormation,
    /// Où elle se rassemble : là où est la première.
    pub zone: Pos,
    /// Les unités qui la font, autant que son effectif, dans l'ordre de commandement.
    pub unites: Vec<u32>,
}

/// Une unité instruite prend sa place dans la formation neuve.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Promotion {
    /// Son numéro.
    pub unite: u32,
    /// Son nouveau type.
    pub genre: IdUnite,
    /// Sa formation (D-01).
    pub formation: u32,
    /// Son rang parmi les membres directs.
    pub rang: u16,
}

/// Formations sorties d'instruction depuis peu : (tick, première de ses unités, où).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Sorties(Vec<(u64, u32, Pos)>);

impl Sorties {
    /// Celles qu'on annonce encore : la première de leurs unités, et où.
    pub fn recentes(&self, tick: u64) -> impl Iterator<Item = (u32, Pos)> {
        self.0.iter().filter(move |x| x.0 + NOUVELLE > tick).map(|x| (x.1, x.2))
    }
}

crate::etat::format::sauver_struct!(Eleve { modele, fait });
crate::etat::format::sauver_newtype!(Sorties);

/// Les formations instruites à ce tick sont connues (phase Entrees) ; le commandement les crée ensuite.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct FinInstruction;

/// Branche l'instruction sur le plugin des unités.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_composant::<Unite, Eleve>("unites.eleves")
        .inscrire_ressource::<Sorties>("unites.sorties")
        .init_resource::<Sorties>()
        .add_message::<Instruites>()
        .add_message::<Promotion>()
        .add_systems(
            FixedUpdate,
            (commencer, instruire)
                .chain()
                .in_set(Phase::Entrees)
                .in_set(FinInstruction)
                .after(ReceptionOrdres)
                .after(super::ordres::appliquer),
        );
}

/// Instruction du modèle `modele`, s'il en a une.
fn instruction(catalogue: &Catalogue, modele: IdFormation) -> Option<&Instruction> {
    catalogue.formation(modele)?.instruction.as_ref()
}

/// Part faite de l'instruction que suit une unité, dans [0, 1] ; `None` : elle n'en suit pas.
pub fn part_faite(catalogue: &Catalogue, ordre: &Ordre, eleve: Option<&Eleve>) -> Option<f32> {
    let Ordre::Instruire { modele } = *ordre else { return None };
    let duree = instruction(catalogue, modele)?.duree;
    Some(eleve.filter(|e| e.modele == modele).map_or(0.0, |e| (e.fait / duree).min(1.0)))
}

/// Un blessé grave, un convalescent ou un amputé n'apprend rien au camp (A-18).
fn apte(sante: Option<&Sante>) -> bool {
    sante.is_none_or(|s| !s.inapte())
}

/// Le camp d'entraînement où est `p` : le lieu.
fn camp(catalogue: &Catalogue, lieux: &Lieux, p: Pos) -> Option<u32> {
    let instruit = |k: u32| lieux.genre(catalogue, k).is_some_and(|t| t.instruction);
    lieux.autour(p).map(|(k, _)| k).find(|&k| instruit(k))
}

/// Met à l'instruction les unités qui en reçoivent l'ordre, si elle les admet et qu'elles sont dans un camp ;
/// les autres gardent leur ordre. De plusieurs ordres du même tick, le dernier l'emporte.
#[allow(clippy::type_complexity)]
fn commencer(
    (catalogue, lieux): (Res<Catalogue>, Res<Lieux>),
    mut lus: MessageReader<OrdreJoueur>,
    mut unites: Query<(Entity, &Unite, &Mobile, Option<&Sante>, Option<&Eleve>, &mut Ordre)>,
    mut commands: Commands,
) {
    let ordres: Vec<&OrdreJoueur> = lus.read().collect();
    if !ordres.iter().any(|o| matches!(o.consigne, Consigne::Instruire { .. })) {
        return;
    }
    for (e, u, m, sante, eleve, mut ordre) in &mut unites {
        let dernier = ordres.iter().rev().find(|o| o.unites.contains(&u.numero)).map(|o| &o.consigne);
        let Some(Consigne::Instruire { modele }) = dernier else { continue };
        let modele = IdFormation(*modele);
        let experience = sante.map_or(0.0, |s| s.experience);
        let admise = apte(sante) && instruction(&catalogue, modele).is_some_and(|i| i.admet(u.genre, experience));
        if !admise || camp(&catalogue, &lieux, m.pos).is_none() {
            continue;
        }
        ordre.set_if_neq(Ordre::Instruire { modele });
        commands.entity(e).remove::<Dedans>();
        if eleve.is_none_or(|x| x.modele != modele) {
            commands.entity(e).insert(Eleve { modele, fait: 0.0 });
        }
    }
}

/// Une unité instruite : son expérience, son numéro, son entité, où elle est.
type Prete = (Reverse<u32>, u32, Entity, Pos);

/// Une fois par seconde, avance l'instruction dans les camps tenus, et fait les formations qui ont leur compte.
#[allow(clippy::type_complexity)]
fn instruire(
    (tick, catalogue, tenue): (Res<Tick>, Res<Catalogue>, Tenue),
    mut eleves: Query<(Entity, &Unite, &Mobile, Option<&Sante>, &mut Ordre, &mut Eleve)>,
    mut sorties: ResMut<Sorties>,
    mut instruites: MessageWriter<Instruites>,
    mut commands: Commands,
) {
    if !tick.0.is_multiple_of(PERIODE) || eleves.is_empty() {
        return;
    }
    let mut pretes: BTreeMap<(u32, IdFormation), Vec<Prete>> = BTreeMap::new();
    for (e, u, m, sante, ordre, mut eleve) in &mut eleves {
        let Ordre::Instruire { modele } = *ordre else { continue };
        let camp = camp(&catalogue, &tenue.lieux, m.pos).filter(|&k| tenue.tenu(k) && apte(sante));
        let (Some(i), Some(k)) = (instruction(&catalogue, modele), camp) else { continue };
        if eleve.fait < i.duree {
            eleve.fait += PAS as f32;
        }
        if eleve.fait >= i.duree {
            // En millionièmes : un ordre total, sans comparer des réels.
            let experience = sante.map_or(0, |s| (s.experience * 1e6) as u32);
            pretes.entry((k, modele)).or_default().push((Reverse(experience), u.numero, e, m.pos));
        }
    }
    for ((_, modele), mut pretes) in pretes {
        pretes.sort_unstable_by_key(|x| (x.0, x.1));
        for groupe in pretes.chunks_exact((catalogue.effectif(modele) as usize).max(1)) {
            let (_, premiere, _, zone) = groupe[0];
            info!("instruction finie : formation {} en unité {premiere}", modele.0);
            instruites.write(Instruites { modele, zone, unites: groupe.iter().map(|x| x.1).collect() });
            sorties.0.retain(|x| x.0 + NOUVELLE > tick.0);
            sorties.0.push((tick.0, premiere, zone));
            for &(_, _, e, _) in groupe {
                if let Ok((.., mut ordre, _)) = eleves.get_mut(e) {
                    *ordre = Ordre::Tenir;
                }
                commands.entity(e).remove::<Eleve>();
            }
        }
    }
}

/// Les unités instruites changent de type, de formation et d'armes ; elles prendront la consigne de leur
/// formation comme des recrues ([`Recrutee`]) (phase Nettoyage).
pub(super) fn promouvoir(
    catalogue: Res<Catalogue>,
    mut lues: MessageReader<Promotion>,
    mut unites: Query<(Entity, &mut Unite, Option<&Mobile>)>,
    mut recrutees: MessageWriter<Recrutee>,
    mut commands: Commands,
) {
    let promues: BTreeMap<u32, &Promotion> = lues.read().map(|p| (p.unite, p)).collect();
    if promues.is_empty() {
        return;
    }
    for (e, mut u, m) in &mut unites {
        let Some(p) = promues.get(&u.numero) else { continue };
        *u = Unite { numero: u.numero, genre: p.genre, formation: p.formation, rang: p.rang };
        armer(&catalogue, &mut commands, e, p.genre, m.map_or(0.0, |m| m.cap));
    }
    recrutees.write_batch(promues.keys().map(|&unite| Recrutee { unite }));
}
