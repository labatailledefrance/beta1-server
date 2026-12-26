//! Emplois des colons (A-15) : qui travaille où.
//!
//! Un lieu dont le type offre des emplois ([`Emploi`]), et qui en a l'usage, le demande ([`Embauche`]) : une usine en
//! service, un hôpital. Une fois par minute, les colons en état de travailler qui vivent à portée y sont engagés
//! ([`pourvoir`]), ceux du métier d'abord, puis les plus proches, jusqu'à pourvoir ses postes. Comme un ordonnanceur
//! qui place des tâches sur les machines disponibles : personne n'affecte personne à la main.
//!
//! - Chaque engagement est un **bail** : il tombe s'il n'est pas renouvelé. Une usine arrêtée, un logement évacué, un
//!   colon malade : rien à défaire, chacun redevient libre de lui-même.
//! - On garde ses gens d'une minute à l'autre ; mais un lieu prend à un autre qui y travaille hors de son métier.
//! - Personne ne sort avec des zombies à côté : le logement et le lieu sont dans des tiles **sûres** (A-14).

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::catalogue::{Emploi, ReglesColons, ReglesSante};
use beta1_common::geo::{Pos, TILE_SIZE, TileId};

use crate::app::{Phase, ScenarioEnCours, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::colons::{Cle, Colonies, Engage, Engages, metier};
use crate::etat::Inscrire;
use crate::lieux::Lieux;
use crate::zombies::presence::Presence;

/// Chacun son tour, à cette période (ticks) : 10 s.
const PERIODE: u64 = secondes(10);
/// Tours pour voir tous les lieux : une minute.
const TOURS: u64 = 6;
/// Durée d'un engagement (ticks) : un tour et demi.
const BAIL: u64 = PERIODE * TOURS * 3 / 2;

/// Le lieu `lieu` a de quoi faire travailler des colons ; à redire tant que c'est vrai, toutes les 10 s au moins.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Embauche {
    /// Son indice.
    pub lieu: u32,
    /// Il prend aussi ceux qui ne sont pas du métier.
    pub novices: bool,
}

/// Les colons qui travaillent dans un lieu.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Equipe {
    /// Combien.
    pub ouvriers: u32,
    /// Ceux d'entre eux qui sont du métier.
    pub qualifies: u32,
    /// Ce qu'ils ajoutent à l'allure d'un site, en parts de celle que donne juste sa garnison.
    pub allure: f32,
    /// Fin de leur engagement (tick).
    fin: u64,
}

/// L'équipe de chaque lieu où des colons travaillent, par son indice.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Emplois(pub BTreeMap<u32, Equipe>);

crate::etat::format::sauver_struct!(Embauche { lieu, novices });
crate::etat::format::sauver_struct!(Equipe { ouvriers, qualifies, allure, fin });
crate::etat::format::sauver_newtype!(Emplois);

/// Plugin des emplois.
pub struct EmploisPlugin;

impl Plugin for EmploisPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<Emplois>("emplois").inscrire_messages::<Embauche>("emplois.embauches");
        app.init_resource::<Emplois>()
            .add_systems(FixedUpdate, pourvoir.in_set(Phase::Perception).before(crate::zombies::chasse::percevoir));
    }
}

/// Un colon qui peut être engagé.
struct Candidat {
    engage: Engage,
    experience: f32,
}

/// Ceux que l'on engage, les plus proches d'abord : du métier, puis les autres s'il reste des postes.
fn choisir(
    foyers: &[(f32, Cle)],
    postes: usize,
    novices: bool,
    candidats: impl Fn(Cle) -> Vec<Candidat>,
) -> Vec<Candidat> {
    let (mut du_metier, mut autres) = (Vec::new(), Vec::new());
    for (_, cle) in foyers {
        for c in candidats(*cle) {
            let liste = if c.engage.du_metier { &mut du_metier } else { &mut autres };
            if liste.len() < postes {
                liste.push(c);
            }
        }
        if du_metier.len() == postes {
            break;
        }
    }
    if novices {
        let reste = postes - du_metier.len();
        du_metier.extend(autres.into_iter().take(reste));
    }
    du_metier
}

/// L'équipe que font ces colons : un novice y vaut moins, l'expérience y donne du rendement (A-18).
fn equipe(choisis: &[Candidat], postes: u16, (c, s): (&ReglesColons, &ReglesSante), fin: u64) -> Equipe {
    let travail = |x: &Candidat| {
        let metier = if x.engage.du_metier { 1.0 } else { c.novice };
        metier * (1.0 + s.rendement_xp * x.experience)
    };
    let pourvus = choisis.iter().map(travail).fold(0.0, |a, b| a + b) / f32::from(postes.max(1));
    Equipe {
        ouvriers: choisis.len() as u32,
        qualifies: choisis.iter().filter(|x| x.engage.du_metier).count() as u32,
        allure: c.plein_emploi * pourvus,
        fin,
    }
}

/// Logements habités à `rayon` m de `p` au plus, dans les tiles que `sure` accepte, du plus proche au plus loin.
fn foyers(colonies: &Colonies, p: Pos, rayon: f32, sure: impl Fn(TileId) -> bool) -> Vec<(f32, Cle)> {
    let n = (rayon / TILE_SIZE).ceil() as i32;
    let voisines = (-n..=n).flat_map(|x| (-n..=n).map(move |y| (x, y)));
    let mut v = Vec::new();
    for t in voisines.map(|(x, y)| TileId { ix: p.tile.ix + x, iy: p.tile.iy + y }) {
        let avant = v.len();
        v.extend(colonies.portes(t).map(|(cle, porte)| (porte.distance(p), cle)).filter(|x| x.0 <= rayon));
        if v.len() > avant && !sure(t) {
            v.truncate(avant);
        }
    }
    v.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    v
}

/// Engage des colons dans les lieux dont c'est le tour.
fn pourvoir(
    (tick, catalogue, scenario): (Res<Tick>, Res<Catalogue>, Res<ScenarioEnCours>),
    (lieux, colonies, presence): (Res<Lieux>, Res<Colonies>, Presence),
    mut lus: MessageReader<Embauche>,
    mut emplois: ResMut<Emplois>,
    mut engages: MessageWriter<Engages>,
) {
    let t = tick.0;
    if emplois.0.values().any(|e| e.fin <= t) {
        emplois.0.retain(|_, e| e.fin > t);
    }
    let (Some(c), Some(s)) = (catalogue.colons(), catalogue.sante()) else { return };
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    // Deux lieux du même tour ne prennent pas les mêmes gens.
    let mut pris: BTreeSet<u32> = BTreeSet::new();
    for e in lus.read().filter(|e| (t / PERIODE + u64::from(e.lieu)).is_multiple_of(TOURS)) {
        let emploi: Option<Emploi> = lieux.genre(&catalogue, e.lieu).and_then(|g| g.emploi);
        let Some((pos, emploi)) = lieux.position(e.lieu).zip(emploi).filter(|(p, _)| presence.sure(p.tile)) else {
            continue;
        };
        let candidats = |cle: Cle| -> Vec<Candidat> {
            let en_etat = colonies.habitants(cle).iter().filter(|x| x.peut_travailler(s) && !pris.contains(&x.numero));
            let engager = en_etat.filter_map(|x| {
                let du_metier = metier(&catalogue, graine, x.numero) == Some(emploi.metier);
                let engage = Engage { cle, numero: x.numero, du_metier };
                x.libre(e.lieu, du_metier, t).then_some(Candidat { engage, experience: x.experience })
            });
            engager.collect()
        };
        let foyers = foyers(&colonies, pos, c.embauche, |t| presence.sure(t));
        let choisis = choisir(&foyers, usize::from(emploi.postes), e.novices, candidats);
        if choisis.is_empty() {
            emplois.0.remove(&e.lieu);
            continue;
        }
        pris.extend(choisis.iter().map(|x| x.engage.numero));
        emplois.0.insert(e.lieu, equipe(&choisis, emploi.postes, (c, s), t + BAIL));
        engages.write(Engages { lieu: e.lieu, fin: t + BAIL, colons: choisis.iter().map(|x| x.engage).collect() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::catalogue::IdRessource;

    const T: TileId = TileId { ix: 146, iy: 6837 };

    /// Trois logements : un métier sur trois personnes dans chacun.
    fn candidats(cle: Cle) -> Vec<Candidat> {
        let n = cle.1 as u32 * 10;
        let engage = |numero| Engage { cle, numero, du_metier: numero % 10 == 1 };
        (n..n + 3).map(|x| Candidat { engage: engage(x), experience: 0.0 }).collect()
    }

    #[test]
    fn les_gens_du_metier_d_abord_puis_les_plus_proches() {
        let foyers = [(10.0, (T, 1)), (20.0, (T, 2)), (30.0, (T, 3))];
        let numeros = |postes, novices| -> Vec<u32> {
            choisir(&foyers, postes, novices, candidats).iter().map(|x| x.engage.numero).collect()
        };
        assert_eq!(numeros(2, true), [11, 21]);
        assert_eq!(numeros(5, true), [11, 21, 31, 10, 12]);
        assert_eq!(numeros(5, false), [11, 21, 31]);
        assert_eq!(numeros(20, true).len(), 9);
    }

    #[test]
    fn un_novice_vaut_moins_et_l_experience_paie() {
        let c = ReglesColons {
            vivres: IdRessource(0),
            repas: 1.0,
            surface: 35.0,
            rayon: 1000.0,
            debit: 20.0,
            marche: 1.0,
            detour: 1.0,
            privation: 0.0,
            secours: 40.0,
            preavis: 0.0,
            entassement: 1.0,
            risque_entassement: 0.0,
            alerte_malades: 1.0,
            embauche: 3000.0,
            novice: 0.5,
            plein_emploi: 4.0,
            journee: None,
        };
        let s = ReglesSante { rendement_xp: 0.5, ..ReglesSante::uniformes(IdRessource(0), 0.5) };
        let gens = |experience, metiers: &[bool]| -> Equipe {
            let engage = |du_metier: bool| Engage { cle: (T, 1), numero: 1, du_metier };
            let v: Vec<_> = metiers.iter().map(|m| Candidat { engage: engage(*m), experience }).collect();
            equipe(&v, 4, (&c, &s), 9)
        };
        let plein = gens(0.0, &[true; 4]);
        assert_eq!((plein.ouvriers, plein.qualifies, plein.allure), (4, 4, 4.0));
        assert_eq!(gens(1.0, &[true; 4]).allure, 6.0);
        let mele = gens(0.0, &[true, false]);
        assert_eq!((mele.ouvriers, mele.qualifies, mele.allure), (2, 1, 1.5));
    }
}
