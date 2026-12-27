//! Instruction dans un camp d'entraînement (G-06, A-18) : des miliciens deviennent un groupe de combat, sous
//! la garde du génie ; l'acquis gardé ; les refus ; déterminisme et reprise.

use bevy::prelude::*;

use crate::commun;
use beta1_common::catalogue::IdFormation;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAction, GenreAlerte};
use beta1_server::actions::ActionsEnCours;
use beta1_server::app::{self, Monde, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::commandement::Organigramme;
use beta1_server::lieux::Lieux;
use beta1_server::meteo::Horloge;
use beta1_server::sante::{Blessure, Sante};
use beta1_server::tiles::Donnees;
use beta1_server::unites::{Eleve, Feu, Mobile, Ordre, OrdreJoueur, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };

/// Le camp, au milieu de la tile d'essai.
const CAMP: Pos = Pos { tile: T, local: [0.0, 0.0] };

/// Dix miliciens et un fusilier au camp de Coëtquidan, tenu par `garnison` ouvriers ; un lieu qui n'est pas
/// un camp à côté.
fn catalogue(garnison: usize) -> Catalogue {
    let groupe = |x: f32, membres: &[String]| {
        format!("[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6837500.0\nmembres = {membres:?}\n")
    };
    let de = |n: usize, genre: &str| vec![genre.to_owned(); n];
    let eleves = [de(10, "milicien"), de(1, "fusilier")].concat();
    commun::avec_scenario(
        "essai-instruction",
        &format!(
            "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = []\n\
             tiles_actives = [{{ zone = \"LAMB93\", x = [146, 146], y = [6837, 6837] }}]\n{}{}",
            groupe(146_500.0, &eleves),
            groupe(146_600.0, &de(garnison, "ouvrier")),
        ),
    )
}

fn monde(garnison: usize, threads: usize) -> App {
    let publication = commun::ouvrir(&[&[T]]);
    let ailleurs = CAMP.offset([300.0, 0.0]);
    commun::ecrire_lieux(&publication.racine, "militaire", &[("Camp de Coëtquidan", CAMP), ("Quartier", ailleurs)]);
    let mut a = app::app(Monde::new(catalogue(garnison), Some(publication), "officiel").unwrap(), threads, false);
    let (lieux, c) = (a.world().resource::<Lieux>(), a.world().resource::<Catalogue>());
    let camps = lieux.de("militaire").filter(|x| lieux.genre(c, x.0).is_some_and(|t| t.instruction));
    assert_eq!(camps.map(|x| x.1).collect::<Vec<_>>(), [CAMP], "un seul des deux lieux est un camp");
    app::avancer_de(&mut a, secondes(2));
    a
}

fn genre(a: &App, id: &str) -> beta1_common::catalogue::IdUnite {
    a.world().resource::<Catalogue>().id_unite(id).unwrap()
}

/// Numéros des unités de ce type, croissants.
fn du_genre(a: &mut App, id: &str) -> Vec<u32> {
    let g = genre(a, id);
    let mut q = a.world_mut().query::<&Unite>();
    let mut v: Vec<u32> = q.iter(a.world()).filter(|u| u.genre == g).map(|u| u.numero).collect();
    v.sort_unstable();
    v
}

fn entite(a: &mut App, numero: u32) -> Entity {
    let mut q = a.world_mut().query::<(Entity, &Unite)>();
    q.iter(a.world()).find(|(_, u)| u.numero == numero).unwrap().0
}

fn instruire(a: &mut App, unites: &[u32], formation: &str) -> IdFormation {
    let modele = a.world().resource::<Catalogue>().id_formation(formation).unwrap();
    let consigne = Consigne::Instruire { modele: modele.0 };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: unites.to_vec(), consigne });
    modele
}

/// Ce que chacune a appris (s) ; `None` : rien.
fn faits(a: &mut App, unites: &[u32]) -> Vec<Option<f32>> {
    unites
        .iter()
        .map(|&n| {
            let e = entite(a, n);
            a.world().get::<Eleve>(e).map(|x| x.fait)
        })
        .collect()
}

/// Il ne leur reste que `reste` s à apprendre.
fn presque(a: &mut App, unites: &[u32], modele: IdFormation, reste: f32) {
    let duree = a.world().resource::<Catalogue>().formation(modele).unwrap().instruction.as_ref().unwrap().duree;
    for &n in unites {
        let e = entite(a, n);
        a.world_mut().get_mut::<Eleve>(e).unwrap().fait = duree - reste;
    }
}

/// Neuf des dix miliciens font un groupe de combat, la plus aguerrie à sa tête ; le dixième attend.
#[test]
fn des_miliciens_deviennent_un_groupe_de_combat() {
    let mut a = monde(10, 1);
    let miliciens = du_genre(&mut a, "milicien");
    let aguerrie = miliciens[7];
    let e = entite(&mut a, aguerrie);
    a.world_mut().get_mut::<Sante>(e).unwrap().experience = 0.2;
    let formations = a.world().resource::<Organigramme>().formations.len();
    let modele = instruire(&mut a, &miliciens, "groupe-de-combat");
    app::avancer_de(&mut a, 1);
    assert_eq!(*a.world().get::<Ordre>(e).unwrap(), Ordre::Instruire { modele });
    presque(&mut a, &miliciens, modele, 43_200.0);
    app::avancer_de(&mut a, secondes(2));
    let action = |a: &App| {
        let v = &a.world().resource::<ActionsEnCours>().0.unites;
        v.iter().find(|x| x.1.numero == aguerrie).map(|x| (x.1.genre, x.1.part))
    };
    assert_eq!(action(&a), Some((GenreAction::Instruction, 50)));

    presque(&mut a, &miliciens, modele, 3.0);
    app::avancer_de(&mut a, secondes(5));
    let attend = du_genre(&mut a, "milicien");
    assert_eq!(attend, [miliciens[9]], "à expérience égale, les plus petits numéros d'abord");
    let u = *a.world().get::<Unite>(e).unwrap();
    assert_eq!((u.genre, u.rang), (genre(&a, "chef-de-groupe"), 0));
    let types = a.world().resource::<Catalogue>().formation(modele).unwrap().membres.clone();
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Feu, Option<&Eleve>)>();
    let mut groupe: Vec<_> = q.iter(a.world()).filter(|x| x.0.formation == u.formation).collect();
    groupe.sort_unstable_by_key(|x| x.0.rang);
    assert_eq!(groupe.iter().map(|x| x.0.genre).collect::<Vec<_>>(), types);
    assert!(
        groupe.iter().all(|(_, m, f, eleve)| m.pos.distance(CAMP) < 100.0 && f.munitions() == 0 && eleve.is_none())
    );
    assert!((a.world().get::<Sante>(e).unwrap().experience - 0.2).abs() < 0.01, "elle garde son expérience");
    let o = a.world().resource::<Organigramme>();
    assert_eq!(o.formations.len(), formations + 1);
    assert!(matches!(o.formations[&u.formation].consigne, Consigne::Rejoindre { .. }), "rassemblée au camp");
    assert!(commun::alertes(&a).contains(&(aguerrie, GenreAlerte::InstructionFinie)));
    app::avancer_de(&mut a, secondes(61));
    assert!(!commun::alertes(&a).iter().any(|x| x.1 == GenreAlerte::InstructionFinie));
    assert_eq!(du_genre(&mut a, "milicien"), attend);
}

/// Sans la garnison entière, le temps ne court pas ; appelée ailleurs, une unité garde ce qu'elle a appris,
/// et le perd si elle change d'instruction.
#[test]
fn la_garnison_et_l_acquis() {
    let mut a = monde(9, 1);
    let miliciens = du_genre(&mut a, "milicien");
    instruire(&mut a, &miliciens, "groupe-de-combat");
    app::avancer_de(&mut a, secondes(3));
    assert_eq!(faits(&mut a, &miliciens[..2]), [Some(0.0); 2], "neuf ouvriers au lieu de dix");

    let mut a = monde(10, 1);
    let miliciens = du_genre(&mut a, "milicien");
    let deux = &miliciens[..2];
    instruire(&mut a, deux, "groupe-de-combat");
    app::avancer_de(&mut a, secondes(4));
    let acquis = faits(&mut a, deux);
    assert!(acquis[0].is_some_and(|x| x >= 3.0), "{acquis:?}");
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: deux.to_vec(), consigne: Consigne::Tenir });
    app::avancer_de(&mut a, secondes(3));
    assert_eq!(faits(&mut a, deux), acquis, "en pause");
    instruire(&mut a, &miliciens[..1], "groupe-de-combat");
    instruire(&mut a, &miliciens[1..2], "groupe-sapeurs");
    app::avancer_de(&mut a, secondes(1));
    let repris = faits(&mut a, deux);
    assert!(repris[0] > acquis[0] && repris[1].is_some_and(|x| x <= 1.0), "{acquis:?} puis {repris:?}");
}

/// Ni un type que l'instruction n'admet pas, ni un fantassin sans expérience, ni hors d'un camp : l'ordre
/// d'avant reste.
#[test]
fn qui_n_est_pas_admis_garde_son_ordre() {
    let mut a = monde(10, 1);
    let (miliciens, fusilier) = (du_genre(&mut a, "milicien"), du_genre(&mut a, "fusilier"));
    let ordre = |a: &mut App, n: u32| {
        let e = entite(a, n);
        *a.world().get::<Ordre>(e).unwrap()
    };
    let avant = ordre(&mut a, fusilier[0]);
    for formation in ["groupe-de-combat", "equipe-forces-speciales", "regiment-infanterie"] {
        instruire(&mut a, &fusilier, formation);
        app::avancer_de(&mut a, 1);
        assert_eq!(ordre(&mut a, fusilier[0]), avant, "{formation}");
    }
    let e = entite(&mut a, fusilier[0]);
    a.world_mut().get_mut::<Sante>(e).unwrap().experience = 0.31;
    let modele = instruire(&mut a, &fusilier, "equipe-forces-speciales");
    app::avancer_de(&mut a, 1);
    assert_eq!(ordre(&mut a, fusilier[0]), Ordre::Instruire { modele }, "aguerri");

    a.insert_resource(Lieux::default());
    instruire(&mut a, &miliciens, "groupe-de-combat");
    app::avancer_de(&mut a, 1);
    assert!(!matches!(ordre(&mut a, miliciens[0]), Ordre::Instruire { .. }), "hors d'un camp");
}

/// Un amputé n'est pas admis ; un convalescent garde ce qu'il a appris sans rien apprendre de plus (A-18).
#[test]
fn un_inapte_n_apprend_rien() {
    let mut a = monde(10, 1);
    let miliciens = du_genre(&mut a, "milicien");
    let deux = &miliciens[..2];
    let [convalescent, ampute] = [0, 1].map(|k| entite(&mut a, deux[k]));
    a.world_mut().get_mut::<Sante>(ampute).unwrap().blesse_guerre = true;
    instruire(&mut a, deux, "groupe-de-combat");
    app::avancer_de(&mut a, secondes(4));
    let acquis = faits(&mut a, deux);
    assert!(acquis[0].is_some_and(|x| x >= 3.0) && acquis[1].is_none(), "{acquis:?}");
    let blessure = Blessure::Convalescence { fin: u64::MAX, amputee: false };
    a.world_mut().get_mut::<Sante>(convalescent).unwrap().blessure = blessure;
    app::avancer_de(&mut a, secondes(4));
    assert_eq!(faits(&mut a, deux), acquis);
}

/// Même hash à 1 et 16 threads, et après la reprise d'un instantané pris juste avant la fin.
#[test]
fn meme_hash_et_reprise() {
    let vivre = |threads| {
        let mut a = monde(10, threads);
        commun::hacher_a_chaque_tick(&mut a);
        let miliciens = du_genre(&mut a, "milicien");
        let modele = instruire(&mut a, &miliciens, "groupe-de-combat");
        app::avancer_de(&mut a, 1);
        presque(&mut a, &miliciens, modele, 4.0);
        app::avancer_de(&mut a, secondes(2));
        a
    };
    let (mut a, mut b) = (vivre(1), vivre(16));
    let mut m = Monde::new(catalogue(10), a.world().resource::<Donnees>().0.clone(), "officiel").unwrap();
    m.reprise = Some(commun::instantane(&mut a));
    let mut c = app::app(m, 4, false);
    app::verifier(&mut c).unwrap();
    // L'heure n'est pas de l'état : la même, comme le serveur la relit au démarrage.
    *c.world_mut().resource_mut::<Horloge>() = *a.world().resource::<Horloge>();
    commun::avancer_ensemble(&mut a, &mut c, secondes(10));
    app::avancer_de(&mut b, secondes(10));
    assert_eq!(commun::hash(&a), commun::hash(&b));
    assert_eq!((du_genre(&mut a, "milicien").len(), du_genre(&mut c, "milicien").len()), (1, 1));
}
