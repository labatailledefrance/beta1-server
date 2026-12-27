//! Bâtiments contenants (B-02) : entrer, combattre à l'intérieur, sortir.

use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use beta1_common::catalogue::Extinction;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::Consigne;
use beta1_server::app::{self, Tick, secondes};
use beta1_server::batiments::{BatimentPerdu, BatimentsTile, Degats, FeuxBatiments};
use beta1_server::commandement::Organigramme;
use beta1_server::incendies::Flammes;
use beta1_server::incendies::eau::Arrosage;
use beta1_server::tiles::terrain::Batiment;
use beta1_server::tiles::{TileActive, TilesActives};
use beta1_server::unites::{Dedans, Feu, Mobile, Mordue, Ordre, OrdreJoueur, Unite};
use beta1_server::zombies::batiments::ZombiesDedans;
use beta1_server::zombies::chasse::Abattus;
use beta1_server::zombies::rangees::{self, Rangees};
use beta1_server::zombies::{Etat, Zombie, Zombies};

/// Tile du groupe du scénario officiel ; le groupe est à (-100, 100).
const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Bâtiment d'essai : sa porte, à 20 m du groupe, et sa capacité.
const BATIMENT: u64 = 7;
const PORTE: [f32; 2] = [-81.0, 101.0];
const CAPACITE: u32 = 4;

/// Monde du scénario officiel sur deux tiles d'essai, avec un bâtiment de quatre places
/// près du groupe.
fn monde(threads: usize) -> App {
    let p = commun::ouvrir(&[&[T, EST]]);
    let m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut t = a.world_mut().get_mut::<TileActive>(e).unwrap();
    Arc::make_mut(&mut t.terrain).batiments =
        Arc::new(vec![Batiment { id: BATIMENT, porte: PORTE, capacite: CAPACITE, plancher: 0, hauteur: 6.0 }]);
    sans_zombies(&mut a);
    a
}

fn sans_zombies(a: &mut App) {
    let mut q = a.world_mut().query::<&mut Zombies>();
    for mut z in q.iter_mut(a.world_mut()) {
        z.liste.clear();
        z.occupation.iter_mut().for_each(|o| *o = 0);
    }
    a.world_mut().resource_mut::<beta1_server::zombies::chasse::Bruits>().0.clear();
}

fn numeros(a: &mut App) -> Vec<u32> {
    let mut q = a.world_mut().query::<&Unite>();
    let mut v: Vec<u32> = q.iter(a.world()).map(|u| u.numero).collect();
    v.sort_unstable();
    v
}

/// Unités entrées, par numéro, avec leur position.
fn dedans(a: &mut App) -> Vec<(u32, Pos)> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile, &Dedans)>();
    let mut v: Vec<(u32, Pos)> = q.iter(a.world()).map(|(u, m, _)| (u.numero, m.pos)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

fn porte() -> Pos {
    Pos { tile: T, local: PORTE }
}

/// Pose `n` zombies devant la porte, à moins de 50 cm.
fn zombies_a_la_porte(a: &mut App, n: u32) {
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    for k in 0..n {
        let local = [PORTE[0] + 0.1 * k as f32, PORTE[1] - 0.2];
        let c = beta1_server::tiles::terrain::case(local).unwrap();
        z.occupation[c] += 1;
        z.liste.push(Zombie::new(90_000 + k, genre, local, 0.0));
    }
}

fn entres(a: &App) -> u32 {
    a.world().resource::<ZombiesDedans>().nombre(T, BATIMENT)
}

/// Le groupe envoyé au bâtiment y entre jusqu'à sa capacité, par numéro ; les autres
/// attendent devant ; entrés, ils se tiennent devant la porte ; un autre ordre les en fait
/// sortir, `Tenir` les y laisse.
#[test]
fn entrer_jusqu_a_la_capacite_puis_sortir() {
    let mut a = monde(1);
    let tous = numeros(&mut a);
    assert_eq!(tous.len(), 8);
    ordonner(&mut a, tous.clone(), Consigne::Entrer { tile: T, batiment: BATIMENT });
    app::avancer_de(&mut a, 20 * 20);
    let d = dedans(&mut a);
    // Les premiers arrivés entrent.
    assert_eq!(d.len(), CAPACITE as usize, "{d:?}");
    assert!(d.iter().all(|(_, p)| p.distance(porte()) < 1e-3));
    // Les autres attendent devant.
    let mut q = a.world_mut().query_filtered::<(&Unite, &Mobile), Without<Dedans>>();
    assert!(q.iter(a.world()).all(|(_, m)| m.pos.distance(porte()) < 6.0));
    // Tenir : ils restent dedans.
    ordonner(&mut a, vec![d[0].0], Consigne::Tenir);
    app::avancer_de(&mut a, 20);
    assert_eq!(dedans(&mut a).len(), CAPACITE as usize);
    // Rejoindre : le premier sort, un de ceux qui attendaient entre à sa place.
    let premier = d[0].0;
    ordonner(&mut a, vec![premier], Consigne::Rejoindre { but: porte().offset([30.0, 0.0]) });
    app::avancer_de(&mut a, 20 * 20);
    let d: Vec<u32> = dedans(&mut a).iter().map(|x| x.0).collect();
    assert!(!d.contains(&premier), "{d:?}");
    assert_eq!(d.len(), CAPACITE as usize, "{d:?}");
}

/// Entrer jusqu'à la capacité : les quatre premiers dedans.
fn quatre_dedans(threads: usize) -> App {
    let mut a = monde(threads);
    let tous = numeros(&mut a);
    ordonner(&mut a, tous[..CAPACITE as usize].to_vec(), Consigne::Entrer { tile: T, batiment: BATIMENT });
    ordonner(&mut a, tous[CAPACITE as usize..].to_vec(), Consigne::Rejoindre { but: porte().offset([0.0, 80.0]) });
    app::avancer_de(&mut a, 20 * 20);
    assert_eq!(dedans(&mut a).len(), CAPACITE as usize);
    a
}

/// Des zombies arrivés à la porte entrent au lieu de mordre ; les occupants armés les
/// abattent à l'intérieur, sur leurs munitions ; les corps tombent devant la porte.
#[test]
fn les_zombies_entrent_et_les_occupants_les_abattent() {
    let mut a = quatre_dedans(1);
    let avant = a.world().resource::<Abattus>().0;
    let tires = |a: &mut App| -> u64 {
        let mut q = a.world_mut().query_filtered::<&Feu, With<Dedans>>();
        q.iter(a.world()).map(Feu::total).sum()
    };
    let t0 = tires(&mut a);
    zombies_a_la_porte(&mut a, 6);
    app::avancer_de(&mut a, 2);
    assert!(entres(&a) > 0, "des zombies entrés");
    app::avancer_de(&mut a, 20 * 5);
    assert_eq!(entres(&a), 0, "tous abattus");
    assert_eq!(a.world().resource::<Abattus>().0 - avant, 6);
    assert!(tires(&mut a) > t0, "munitions consommées");
    let mut q = a.world_mut().query_filtered::<&Unite, (With<Dedans>, With<Mordue>)>();
    assert_eq!(q.iter(a.world()).count(), 0, "personne de mordu");
}

/// Sans armes, les zombies entrés exposent les occupants, qui deviennent zombies devant la
/// porte et entrent à leur tour ; le bâtiment vide, ses zombies en sortent.
#[test]
fn sans_armes_les_occupants_sont_exposes_puis_les_zombies_sortent() {
    let mut a = quatre_dedans(1);
    let mut q = a.world_mut().query_filtered::<Entity, With<Dedans>>();
    for e in q.iter(a.world()).collect::<Vec<_>>() {
        a.world_mut().entity_mut(e).remove::<Feu>();
    }
    // Les autres, restés dehors, abattraient les zombies qui sortent.
    let mut q = a.world_mut().query_filtered::<Entity, (With<Unite>, Without<Dedans>)>();
    for e in q.iter(a.world()).collect::<Vec<_>>() {
        a.world_mut().despawn(e);
    }
    zombies_a_la_porte(&mut a, 6);
    app::avancer_de(&mut a, 20 * 10);
    let mut q = a.world_mut().query_filtered::<&Unite, With<Mordue>>();
    assert!(q.iter(a.world()).count() > 0, "des occupants mordus");
    // Assez longtemps pour que tous soient zombies : le bâtiment se vide.
    app::avancer_de(&mut a, 20 * 120);
    assert!(dedans(&mut a).is_empty());
    assert_eq!(entres(&a), 0, "zombies sortis");
    // Sans plus aucun humain, la tile s'est désactivée (A-01) : ses zombies sont rangés à leur place.
    let mut q = a.world_mut().query::<(&TileActive, &Zombies)>();
    let mut places: Vec<Pos> =
        q.iter(a.world()).flat_map(|(t, z)| z.liste.iter().map(move |z| Pos { tile: t.id, local: z.local })).collect();
    for (t, r) in a.world().resource::<Rangees>().toutes() {
        places.extend((0..r.places() as usize).map(|k| Pos { tile: *t, local: rangees::decoder(&r.octets, k).0 }));
    }
    let devant = places.iter().filter(|p| p.distance(porte()) < 400.0).count();
    assert!(devant >= 10, "{devant} zombies dehors (6 entrés, 4 occupants)");
}

/// Même hash d'état à 1 et 8 threads, avec un combat à l'intérieur ; l'instantané
/// garde occupants et zombies entrés.
#[test]
fn combat_interieur_deterministe_et_sauvegarde() {
    use beta1_server::unites::Dedans;
    use beta1_server::zombies::batiments::ZombiesDedans;
    let mut hashes = Vec::new();
    for threads in [1, 8] {
        let mut a = quatre_dedans(threads);
        commun::hacher_a_chaque_tick(&mut a);
        zombies_a_la_porte(&mut a, 30);
        app::avancer_de(&mut a, 30);
        let r = commun::instantane(&mut a);
        assert!(!r.etat.valeur::<Vec<(u32, Dedans)>>("unites.dedans").unwrap().is_empty());
        let dedans: ZombiesDedans = r.etat.valeur("zombies.dedans").unwrap();
        assert!(!dedans.0.is_empty(), "zombies entrés dans l'instantané");
        app::avancer_de(&mut a, 20 * 10);
        hashes.push((a.world().resource::<Tick>().0, commun::hash(&a)));
    }
    assert_eq!(hashes[0], hashes[1]);
}

/// Assez de place dans le bâtiment pour tout le groupe.
fn agrandir(a: &mut App) {
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut t = a.world_mut().get_mut::<TileActive>(e).unwrap();
    Arc::make_mut(&mut t.terrain).batiments =
        Arc::new(vec![Batiment { id: BATIMENT, porte: PORTE, capacite: 10, plancher: 0, hauteur: 6.0 }]);
}

/// `n` zombies en chasse, à une quarantaine de mètres du chef du groupe.
fn charge(a: &mut App, n: u32) {
    let chef = {
        let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
        q.iter(a.world()).min_by_key(|(u, _)| (u.rang, u.numero)).map(|(_, m)| m.pos).unwrap()
    };
    let genre = commun::base().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    for k in 0..n {
        let local = chef.offset([-45.0 + (k % 10) as f32 * 2.0, 40.0 + (k / 10) as f32 * 2.0]).local;
        let c = beta1_server::tiles::terrain::case(local).unwrap();
        z.occupation[c] += 1;
        let mut x = Zombie::new(80_000 + k, genre, local, 0.0);
        (x.etat, x.but, x.alerte, x.fin) = (Etat::Chasse, chef, 1, 1_000_000);
        z.liste.push(x);
    }
}

fn ordres(a: &mut App) -> Vec<Ordre> {
    let mut q = a.world_mut().query::<&Ordre>();
    q.iter(a.world()).copied().collect()
}

/// Réflexe d'abri : un groupe sans ordre, chargé par plus de zombies qu'il n'a de
/// membres, entre de lui-même dans le bâtiment voisin ; un nouvel ordre l'annule.
#[test]
fn le_groupe_charge_se_met_a_l_abri() {
    let mut a = monde(1);
    agrandir(&mut a);
    charge(&mut a, 20);
    app::avancer_de(&mut a, 20 * 3);
    let o = ordres(&mut a);
    assert!(o.iter().all(|o| matches!(o, Ordre::Entrer { batiment: BATIMENT, .. })), "{o:?}");
    // Un nouvel ordre l'annule ; le réflexe ne revient pas sur un groupe qui a un ordre.
    let tous = numeros(&mut a);
    ordonner(&mut a, tous, Consigne::Rejoindre { but: porte().offset([0.0, 60.0]) });
    app::avancer_de(&mut a, 20 * 2);
    assert!(ordres(&mut a).iter().all(|o| matches!(o, Ordre::Rejoindre { .. })));
}

/// Arrivé là où on l'a envoyé, un groupe tient sa place : le réflexe d'abri vaut pour lui comme pour un groupe sans ordre.
#[test]
fn le_groupe_arrive_se_met_a_l_abri() {
    let mut a = monde(1);
    agrandir(&mut a);
    let tous = numeros(&mut a);
    ordonner(&mut a, tous, Consigne::Rejoindre { but: Pos { tile: T, local: [-100.0, 85.0] } });
    app::avancer_de(&mut a, secondes(40));
    assert!(ordres(&mut a).iter().all(|o| matches!(o, Ordre::Rejoindre { .. })));
    charge(&mut a, 20);
    app::avancer_de(&mut a, secondes(3));
    let o = ordres(&mut a);
    assert!(o.iter().all(|o| matches!(o, Ordre::Entrer { batiment: BATIMENT, .. })), "{o:?}");
}

/// Réflexe d'abri : un seul zombie en chasse ne fait pas reculer un groupe presque complet ; il
/// suffit à celui qui a perdu la moitié de l'effectif de son modèle.
#[test]
fn le_groupe_reduit_de_moitie_s_abrite_devant_un_seul_zombie() {
    for (vivants, abrite) in [(8, false), (4, true)] {
        let mut a = monde(1);
        agrandir(&mut a);
        let modele = commun::base().id_formation("groupe-de-combat");
        assert!(modele.is_some());
        for f in a.world_mut().resource_mut::<Organigramme>().formations.values_mut() {
            f.modele = modele;
        }
        let (tick, genre) = (a.world().resource::<Tick>().0, commun::base().id_zombie("ordinaire").unwrap());
        let mut q = a.world_mut().query::<(Entity, &Unite)>();
        let mut unites: Vec<(u32, Entity)> = q.iter(a.world()).map(|(e, u)| (u.numero, e)).collect();
        unites.sort_unstable();
        for &(_, e) in &unites[vivants..] {
            a.world_mut().despawn(e);
        }
        // Au combat sans tirer (mordu) : le zombie est encore là quand le réflexe juge.
        for &(_, e) in &unites[..vivants] {
            a.world_mut().entity_mut(e).remove::<Feu>().insert(Mordue { depuis: tick, au: tick + 100_000, genre });
        }
        charge(&mut a, 1);
        app::avancer_de(&mut a, 20 * 2);
        let o = ordres(&mut a);
        assert_eq!(o.len(), vivants);
        assert_eq!(o.iter().all(|o| matches!(o, Ordre::Entrer { batiment: BATIMENT, .. })), abrite, "{o:?}");
        assert!(abrite || o.iter().all(|o| *o == Ordre::Tenir), "{o:?}");
    }
}

/// Le bâtiment d'essai, connu du feu : une maçonnerie, à 4 m au nord de sa porte.
fn connu_du_feu(a: &mut App) -> Pos {
    let centre = porte().offset([0.0, 10.0]);
    let b = BatimentsTile::new(vec![BATIMENT], vec![centre.local], vec![6.0], vec![2]);
    a.world_mut().resource_mut::<FeuxBatiments>().tiles.insert(T, Arc::new(b));
    centre
}

/// Un bâtiment en feu s'évacue : ses occupants en sortent et s'en écartent, sans perte ; personne n'y
/// entre plus.
#[test]
fn un_batiment_en_feu_s_evacue() {
    let mut a = quatre_dedans(1);
    let centre = connu_du_feu(&mut a);
    let tick = a.world().resource::<Tick>().0;
    a.world_mut().resource_mut::<FeuxBatiments>().programmer(tick + 1, T, 0, false);
    app::avancer_de(&mut a, secondes(6));
    assert_eq!(a.world().resource::<FeuxBatiments>().en_feu, 1);
    assert!(dedans(&mut a).is_empty());
    app::avancer_de(&mut a, secondes(60));
    let mut q = a.world_mut().query::<&Mobile>();
    let ecarts: Vec<f32> = q.iter(a.world()).map(|m| m.pos.distance(centre) - 6.0).collect();
    assert!(ecarts.len() == 8 && ecarts.iter().all(|d| *d >= 24.0), "{ecarts:?}");
    let tous = numeros(&mut a);
    ordonner(&mut a, tous, Consigne::Entrer { tile: T, batiment: BATIMENT });
    for _ in 0..30 {
        app::avancer_de(&mut a, secondes(1));
        assert!(dedans(&mut a).is_empty());
    }
    assert!(ordres(&mut a).iter().all(|o| !matches!(o, Ordre::Entrer { .. })));
}

/// Un bâtiment perdu emporte ses occupants et les zombies qui y étaient entrés.
#[test]
fn un_batiment_perdu_emporte_ceux_qui_y_sont() {
    let mut a = quatre_dedans(1);
    let occupants: Vec<u32> = dedans(&mut a).iter().map(|x| x.0).collect();
    zombies_a_la_porte(&mut a, 30);
    app::avancer_de(&mut a, 2);
    let (n, avant) = (entres(&a), a.world().resource::<Abattus>().0);
    assert!(n > 0, "des zombies entrés");
    let centre = porte().offset([0.0, 10.0]);
    a.world_mut().write_message(BatimentPerdu { tile: T, batiment: BATIMENT, centre, rayon: 6.0, effondre: true });
    app::avancer_de(&mut a, 1);
    let restent = numeros(&mut a);
    assert!(restent.len() == 4 && restent.iter().all(|x| !occupants.contains(x)), "{restent:?}");
    assert!(a.world().resource::<Abattus>().0 - avant >= u64::from(n));
}

/// Un bâtiment en feu qui reçoit assez d'eau s'éteint, et n'est pas perdu.
#[test]
fn assez_d_eau_eteint_un_batiment() {
    let mut a = monde(1);
    let centre = connu_du_feu(&mut a);
    let tick = a.world().resource::<Tick>().0;
    a.world_mut().resource_mut::<FeuxBatiments>().programmer(tick + 1, T, 0, false);
    app::avancer_de(&mut a, secondes(1));
    let en_feu = |a: &App| a.world().resource::<FeuxBatiments>().en_feu;
    // Dix litres par mètre carré, pour un rayon de 6 m : un peu plus d'une tonne.
    for (litres, reste) in [(600.0, 1), (600.0, 0)] {
        let extinction = Extinction { rayon: 5.0, duree: 600.0, retardant: false };
        a.world_mut().write_message(Arrosage { pos: centre, litres, extinction });
        app::avancer_de(&mut a, 1);
        assert_eq!(en_feu(&a), reste);
    }
    app::avancer_de(&mut a, secondes(60));
    let f = a.world().resource::<FeuxBatiments>();
    assert_eq!((f.en_feu, f.brules), (0, 0));
}

/// Des flammes allument une bonne part des bâtiments dont elles atteignent les murs, et aucun autre ; elles attendent que
/// le feu connaisse ceux de leur tile (A-06).
#[test]
fn les_flammes_allument_les_batiments_qu_elles_atteignent() {
    let mut a = monde(1);
    let centre = porte().offset([0.0, 60.0]);
    let en_feu = |a: &App| a.world().resource::<FeuxBatiments>().en_feu;
    a.world_mut().write_message(Flammes { pos: centre, rayon: 8.0 });
    app::avancer_de(&mut a, 1);
    // Vingt maisons autour des flammes, vingt à 100 m de là, et un blockhaus au milieu.
    let ici = (0..20).map(|k| centre.offset([(k % 5) as f32 - 2.0, (k / 5) as f32 - 2.0]).local);
    let loin = (0..20).map(|k| centre.offset([100.0 + k as f32, 0.0]).local);
    let centres: Vec<[f32; 2]> = ici.chain(loin).chain([centre.local]).collect();
    let classes = (0..41).map(|i| if i == 40 { 6 } else { 2 }).collect();
    let b = BatimentsTile::new((100..141).collect(), centres, vec![5.0; 41], classes);
    a.world_mut().resource_mut::<FeuxBatiments>().tiles.insert(T, Arc::new(b));
    assert_eq!(en_feu(&a), 0);
    app::avancer_de(&mut a, 3);
    let feux = &a.world().resource::<Degats>().tiles[&T].feux;
    let allumes = |v: &[u8]| v.iter().filter(|f| **f > 0).count();
    let n = allumes(&feux[..20]);
    assert!((6..=18).contains(&n), "{n} en feu sur vingt");
    assert_eq!((allumes(&feux[20..]), en_feu(&a)), (0, n as u64));
}
