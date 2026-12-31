//! Constructions : pose d'un chantier ou d'une ligne, refus, bâtisseurs (et leur nombre),
//! matériaux pris au dépôt, approvisionnement par camion, unités écartées de l'emprise,
//! alerte de chantier bloqué, travail, cases fermées, empilement, déterminisme ; barre de vie
//! entamée par les zombies et le souffle, destruction, réparation, démontage ; mur et barbelés
//! franchis par les zombies (A-05) ; fossé, talus et engin du génie qui les bâtit (B-05).

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{
    C_BATISSEURS, C_BLOQUE, C_DEMONTAGE, C_MATERIAUX, C_OCCUPEE, Consigne, ElementPose, GenreAlerte, INTACTE,
    RefusChantier, ZonePose,
};
use beta1_server::aeronefs::{Aeronef, Vol};
use beta1_server::app::{self, Monde, Tick};
use beta1_server::catalogue::Catalogue;
use beta1_server::constructions::PoseJugee;
use beta1_server::constructions::installations::VueInstallations;
use beta1_server::constructions::{Construction, Emprise};
use beta1_server::corps::Corps;
use beta1_server::explosions::Tir;
use beta1_server::logistique::Depot;
use beta1_server::tiles::terrain::{P_BATI, P_PIETON, P_ZOMBIE};
use beta1_server::tiles::{self, TileActive, TilesActives};
use beta1_server::unites::{Mobile, Ordre, OrdreJoueur, Unite};
use beta1_server::vehicules::Carburant;
use beta1_server::zombies::{self, Zombie, Zombies};

/// Tile du groupe (tiles d'essai : bâti pour i < 100, rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Le chef de groupe, puis trois sapeurs.
const CHEF: u32 = 0;
const SAPEURS: [u32; 3] = [1, 2, 3];
/// Centre du premier chantier.
const ICI: Pos = Pos { tile: T, local: [0.0, 100.0] };

/// Mod `base` et un mod d'essai : un chef de groupe et trois sapeurs en (-60, 100) de `T`,
/// un mur bas de 4 × 1 m bâti en 30 s, un conteneur empilable qui coupe la vue, un bloc qu'un dépanneur lève, et un dépôt
/// à `x_depot` (rayon 80 m) qui a deux gabions ; sans zombie.
/// Comme [`catalogue`], avec des entrées de plus à la fin du scénario.
fn catalogue_avec(x_depot: f64, plus: &str) -> Catalogue {
    let scenario = format!(
        r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }}]
[[scenario.groupes]]
zone = "LAMB93"
x = 146440.0
y = 6837600.0
membres = ["chef-de-groupe", "sapeur", "sapeur", "sapeur"]
[[scenario.depots]]
zone = "LAMB93"
x = {x_depot}
y = 6837600.0
rayon = 80.0
stocks = {{ "gabions-hesco" = 2.0 }}
{plus}"#
    );
    let objets = [
        (
            "locales/fr/essai.ftl",
            "construction-essai-mur = Mur d'essai\nconstruction-essai-caisse = Caisse d'essai\nconstruction-essai-bloc = Bloc d'essai\n",
        ),
        (
            "constructions/essai-mur.toml",
            r#"[construction]
categorie = "defenses"
longueur = 4.0
largeur = 1.0
hauteur = 1.0
cout = { "gabions-hesco" = 1.0 }
batisseurs = ["sapeur"]
batisseurs_min = 2
duree = 0.5
portee_materiaux = 50.0
"#,
        ),
        (
            "constructions/essai-caisse.toml",
            r#"[construction]
categorie = "soutien"
longueur = 2.0
largeur = 2.0
hauteur = 1.5
niveaux = 2
batisseurs = ["sapeur"]
batisseurs_min = 1
duree = 0.25
"#,
        ),
        (
            "constructions/essai-bloc.toml",
            r#"[construction]
categorie = "defenses"
longueur = 2.0
largeur = 1.0
hauteur = 3.0
levage = true
batisseurs = ["depanneur-roues", "grue-mobile", "sapeur"]
batisseurs_min = 2
duree = 0.5
"#,
        ),
    ];
    commun::avec_objets("essai-chantier", &scenario, &objets)
}

fn monde(threads: usize, x_depot: f64) -> App {
    monde_avec(threads, x_depot, "")
}

fn monde_avec(threads: usize, x_depot: f64, plus: &str) -> App {
    let mut a = app_avec(threads, x_depot, plus);
    app::avancer_de(&mut a, 40);
    a
}

fn app_avec(threads: usize, x_depot: f64, plus: &str) -> App {
    let p = commun::ouvrir(&[&[T]]);
    let m = Monde::new(catalogue_avec(x_depot, plus), Some(p), "officiel").unwrap();
    app::app(m, threads, false)
}

/// Le serveur s'arrête en erreur dans les 40 premiers ticks.
fn arrete_en_erreur(plus: &str) -> bool {
    let mut a = app_avec(1, 146_500.0, plus);
    (0..40).any(|_| {
        app::avancer_de(&mut a, 1);
        a.should_exit().is_some_and(|e| e.is_error())
    })
}

fn id(a: &App, nom: &str) -> u16 {
    a.world().resource::<Catalogue>().id_construction(nom).expect(nom).0
}

fn construire(a: &mut App, unites: Vec<u32>, construction: u16, pos: Pos, cap: u8, niveau: u8) {
    let elements = vec![ElementPose { construction, pos, cap, niveau }];
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne: pose(elements, 0) });
}

/// Ordre `Construire` d'une pose d'un seul ordre.
fn pose(elements: Vec<ElementPose>, jeton: u16) -> Consigne {
    let zone = ZonePose::de(&elements).unwrap();
    Consigne::Construire { elements, zone, jeton }
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

fn position(a: &mut App, numero: u32) -> Pos {
    a.world_mut().query::<(&Unite, &Mobile)>().iter(a.world()).find(|(u, _)| u.numero == numero).unwrap().1.pos
}

fn constructions(a: &mut App) -> Vec<Construction> {
    let mut v: Vec<Construction> = a.world_mut().query::<&Construction>().iter(a.world()).cloned().collect();
    v.sort_unstable_by_key(|c| c.numero);
    v
}

fn ordre(a: &mut App, numero: u32) -> Ordre {
    a.world_mut()
        .query::<(&Unite, &Ordre)>()
        .iter(a.world())
        .find(|(u, _)| u.numero == numero)
        .map(|(_, o)| *o)
        .unwrap()
}

fn passage(a: &mut App, tile: TileId, k: usize) -> u8 {
    let e = a.world().resource::<TilesActives>().0[&tile];
    a.world().get::<TileActive>(e).unwrap().terrain.passage[k]
}

fn gabions(a: &mut App) -> f32 {
    let g = a.world().resource::<Catalogue>().id_ressource("gabions-hesco").unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).flat_map(|d| d.stock.lots.iter()).filter(|(r, _)| *r == g).map(|(_, q)| *q).sum()
}

/// Avance jusqu'à ce que `f` soit vrai, `max` ticks au plus ; rend le nombre de ticks.
fn jusqu_a(a: &mut App, max: u64, mut f: impl FnMut(&mut App) -> bool) -> u64 {
    for k in 0..max {
        if f(a) {
            return k;
        }
        app::avancer_de(a, 1);
    }
    panic!("condition jamais remplie en {max} ticks");
}

#[test]
fn poser_batir_et_fermer_le_passage() {
    let mut a = monde(1, 146_500.0);
    let mur = id(&a, "essai-mur");
    // Le chef et les sapeurs reçoivent l'ordre : seuls les sapeurs vont bâtir.
    construire(&mut a, vec![CHEF, 1, 2, 3], mur, ICI, 0, 0);
    app::avancer_de(&mut a, 1);
    let c = constructions(&mut a);
    assert_eq!(c.len(), 1, "un chantier posé");
    assert_eq!(c[0].numero, 4, "numéroté dans la suite des unités");
    assert_ne!(c[0].drapeaux & (C_BATISSEURS | C_MATERIAUX), 0);
    assert_eq!(ordre(&mut a, CHEF), Ordre::Tenir, "le chef ne sait pas bâtir");
    assert!(matches!(ordre(&mut a, 1), Ordre::Batir { .. }));
    // Un chantier qui le recouvre est refusé ; un autre, accolé au bout, est posé.
    construire(&mut a, vec![], mur, ICI.offset([1.0, 0.3]), 0, 0);
    construire(&mut a, vec![], mur, ICI.offset([4.0, 0.0]), 0, 0);
    app::avancer_de(&mut a, 1);
    assert_eq!(constructions(&mut a).len(), 2);
    // Les sapeurs y vont, prennent le gabion au dépôt et bâtissent : 30 s de travail.
    let ticks = jusqu_a(&mut a, 20 * 180, |a| constructions(a)[0].batie());
    assert!(ticks >= 600, "{ticks} ticks");
    assert_eq!(constructions(&mut a)[0].drapeaux, 0);
    assert!(constructions(&mut a)[0].manque.is_empty());
    // Les deux chantiers ont chacun leurs deux sapeurs ? Trois sapeurs : le second attend le
    // troisième, puis les autres quand le premier est bâti.
    jusqu_a(&mut a, 20 * 180, |a| constructions(a)[1].batie());
    assert_eq!(gabions(&mut a), 0.0, "deux gabions pris au dépôt");
    // Les cases du mur ont perdu le passage des piétons et des zombies, pas la vue (mur bas).
    app::avancer_de(&mut a, 2);
    let e = Emprise::new(ICI, 0, 4.0, 1.0);
    for (tile, k) in e.cases() {
        let p = passage(&mut a, tile, k);
        assert_eq!(p & (P_PIETON | P_ZOMBIE), 0, "case {k}");
        assert_eq!(p & P_BATI, 0, "case {k} : un mur bas ne coupe pas la vue");
    }
    // Plus de chantier : les sapeurs attendent sur place, sans chantier visé.
    app::avancer_de(&mut a, 40);
    for s in SAPEURS {
        assert!(matches!(ordre(&mut a, s), Ordre::Batir { chantier: None, but: None, .. }), "sapeur {s}");
    }
    // Un nouveau chantier dans la zone est repris sans nouvel ordre ; sans gabion, il attend.
    construire(&mut a, vec![], mur, ICI.offset([0.0, 6.0]), 0, 0);
    app::avancer_de(&mut a, 20 * 20);
    let c = constructions(&mut a);
    assert_eq!(c.len(), 3);
    assert_eq!(c[2].travail, 0);
    assert_ne!(c[2].drapeaux & C_MATERIAUX, 0, "attend une livraison");
    assert_eq!(c[2].drapeaux & C_BATISSEURS, 0, "ses bâtisseurs sont là");
}

#[test]
fn hors_de_portee_du_depot_le_chantier_attend() {
    let mut a = monde(1, 146_900.0);
    let mur = id(&a, "essai-mur");
    construire(&mut a, SAPEURS.to_vec(), mur, ICI, 64, 0);
    app::avancer_de(&mut a, 20 * 60);
    let c = &constructions(&mut a)[0];
    assert_eq!(c.travail, 0);
    assert_ne!(c.drapeaux & C_MATERIAUX, 0);
    assert_eq!(gabions(&mut a), 2.0);
    // Les sapeurs sont au bord de l'emprise.
    let e = Emprise::new(ICI, 64, 4.0, 1.0);
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    for (u, m) in q.iter(a.world()) {
        if SAPEURS.contains(&u.numero) {
            let d = e.distance(m.pos);
            assert!((0.5..3.0).contains(&d), "sapeur {} à {d} m de l'emprise", u.numero);
        }
    }
}

#[test]
fn les_batisseurs_portent_depuis_un_depot_proche() {
    // Un tas de 15 m de rayon (comme un dépôt au sol) à 40 m du chantier : les sapeurs y prennent
    // le gabion ; à 60 m, au-delà de la portée des matériaux du mur d'essai (50 m, catalogue), le
    // chantier attend. Le dépôt du scénario est loin.
    for (x, proche) in [(146_540.0, true), (146_560.0, false)] {
        let tas = format!(
            "[[scenario.depots]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6837600.0\nrayon = 15.0\nstocks = {{ \"gabions-hesco\" = 1.0 }}\n"
        );
        let mut a = monde_avec(1, 146_900.0, &tas);
        let mur = id(&a, "essai-mur");
        construire(&mut a, SAPEURS.to_vec(), mur, ICI, 0, 0);
        app::avancer_de(&mut a, 1);
        assert_eq!(constructions(&mut a).len(), 1, "chantier posé");
        if proche {
            jusqu_a(&mut a, 20 * 180, |a| constructions(a)[0].batie());
        } else {
            app::avancer_de(&mut a, 20 * 120);
            let c = &constructions(&mut a)[0];
            assert_eq!(c.travail, 0, "tas à 60 m");
            assert_ne!(c.drapeaux & C_MATERIAUX, 0, "tas à 60 m");
        }
    }
}

#[test]
fn empiler_puis_couper_la_vue() {
    let mut a = monde(1, 146_500.0);
    let caisse = id(&a, "essai-caisse");
    let ici = ICI.offset([0.0, -20.0]);
    // Sans l'élément du dessous, le niveau 1 est refusé ; au-delà du dernier niveau aussi.
    construire(&mut a, vec![], caisse, ici, 0, 1);
    app::avancer_de(&mut a, 1);
    assert!(constructions(&mut a).is_empty());
    construire(&mut a, SAPEURS.to_vec(), caisse, ici, 0, 0);
    app::avancer_de(&mut a, 1);
    construire(&mut a, vec![], caisse, ici, 0, 1);
    construire(&mut a, vec![], caisse, ici, 0, 2);
    app::avancer_de(&mut a, 1);
    let c = constructions(&mut a);
    assert_eq!(c.len(), 2);
    assert_eq!(c[1].niveau, 1);
    // Le second attend le premier (sans travail, son emprise n'est pas occupée pour autant),
    // puis s'élève : 3 m, plus haut que l'œil, il coupe la vue.
    jusqu_a(&mut a, 20 * 120, |a| {
        let c = constructions(a);
        if !c[0].batie() {
            assert_eq!(c[1].travail, 0, "niveau 1 sans dessous");
            assert_eq!(c[1].drapeaux & C_OCCUPEE, 0, "niveau 1 sans dessous : rien dans son emprise");
        }
        c.iter().all(Construction::batie)
    });
    app::avancer_de(&mut a, 2);
    for (tile, k) in Emprise::new(ici, 0, 2.0, 2.0).cases() {
        assert_ne!(passage(&mut a, tile, k) & P_BATI, 0, "case {k}");
    }
}

#[test]
fn meme_hash_quel_que_soit_le_nombre_de_threads() {
    let hash = |threads| {
        let mut a = monde(threads, 146_500.0);
        commun::hacher_a_chaque_tick(&mut a);
        let mur = id(&a, "essai-mur");
        construire(&mut a, SAPEURS.to_vec(), mur, ICI, 10, 0);
        construire(&mut a, vec![], mur, ICI.offset([0.0, 3.0]), 10, 0);
        app::avancer_de(&mut a, 2400);
        assert!(constructions(&mut a)[0].batie());
        commun::hash(&a)
    };
    assert_eq!(hash(1), hash(4));
}

#[test]
fn pas_de_chantier_sur_des_corps() {
    use beta1_server::corps::Corps;
    let mut a = monde(1, 146_500.0);
    let mur = id(&a, "essai-mur");
    a.world_mut().resource_mut::<Corps>().deposer(ICI, 2, 0);
    construire(&mut a, SAPEURS.to_vec(), mur, ICI, 0, 0);
    app::avancer_de(&mut a, 1);
    // Bâtisseurs et gabion sur place, mais l'emprise a des corps : le travail attend.
    jusqu_a(&mut a, 20 * 180, |a| constructions(a)[0].drapeaux & (C_BATISSEURS | C_MATERIAUX) == 0);
    app::avancer_de(&mut a, 40);
    let c = &constructions(&mut a)[0];
    assert_ne!(c.drapeaux & C_OCCUPEE, 0);
    assert_eq!(c.travail, 0);
    // Corps évacués : il reprend.
    assert_eq!(a.world_mut().resource_mut::<Corps>().enlever(ICI, 10, 0), 2);
    jusqu_a(&mut a, 20 * 180, |a| constructions(a)[0].batie());
}

/// Constructions du scénario (G-06) : un mur au cap 90 (vers l'est) et deux caisses empilées.
const BATIES: &str = r#"
[[scenario.constructions]]
zone = "LAMB93"
x = 146500.0
y = 6837620.0
type = "essai-mur"
cap = 90.0

[[scenario.constructions]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
type = "essai-caisse"

[[scenario.constructions]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
type = "essai-caisse"
niveau = 1
"#;

#[test]
fn constructions_du_scenario_baties_au_depart() {
    let mut a = monde_avec(1, 146_500.0, BATIES);
    assert!(a.should_exit().is_none());
    let c = constructions(&mut a);
    assert_eq!(c.len(), 3, "{c:?}");
    assert!(c.iter().all(|c| c.batie() && c.manque.is_empty()));
    // Le mur au cap 90 (l'est) : axe à 0 dans le jeu ; les caisses au nord (64), l'une sur l'autre.
    assert_eq!((c[0].cap, c[1].cap, c[2].cap), (0, 64, 64));
    assert_eq!((c[1].niveau, c[2].niveau), (0, 1));
    // Numéros avant ceux des unités : posées avant le groupe.
    let mut q = a.world_mut().query::<&Unite>();
    let premiere = q.iter(a.world()).map(|u| u.numero).min().unwrap();
    assert!(c.iter().all(|c| c.numero < premiere));
    // Les cases des caisses sont fermées, et la vue coupée (deux niveaux de 1,5 m).
    let k = beta1_server::tiles::terrain::case([0.0, 100.0]).unwrap();
    assert_eq!(passage(&mut a, T, k) & (P_PIETON | P_ZOMBIE | P_BATI), P_BATI);
    // Aucun membre du groupe dans une emprise.
    let cat = a.world().resource::<Catalogue>().clone();
    let emprises: Vec<Emprise> =
        c.iter().map(|c| Emprise::de(cat.construction(c.genre).unwrap(), c.pos, c.cap)).collect();
    let mut q = a.world_mut().query::<&Mobile>();
    for m in q.iter(a.world()) {
        assert!(emprises.iter().all(|e| !e.contient(m.pos, 0.0)), "{:?}", m.pos);
    }
}

/// La carte montre, partout dans le monde, les constructions bâties qui ont un rôle (C-02) : l'hôpital, pas le mur ni les
/// caisses.
#[test]
fn les_installations_se_relevent_pour_la_carte() {
    const HOPITAL: &str = r#"
[[scenario.constructions]]
zone = "LAMB93"
x = 146700.0
y = 6837700.0
type = "hopital-de-campagne"
"#;
    let mut a = monde_avec(1, 146_500.0, &format!("{BATIES}{HOPITAL}"));
    app::avancer_de(&mut a, 40);
    let genre = id(&a, "hopital-de-campagne");
    let hopital = constructions(&mut a).into_iter().find(|c| c.genre.0 == genre).unwrap();
    let vue = a.world().resource::<VueInstallations>().0.clone();
    let [seule] = vue.1.as_slice() else { panic!("{:?}", vue.1) };
    assert_eq!((seule.numero, seule.genre), (hopital.numero, genre));
    assert!(seule.pos.distance(hopital.pos) < 0.1 && vue.0 > 0);
    // Rien ne change : la même version, donc rien à envoyer.
    app::avancer_de(&mut a, 40);
    assert_eq!(a.world().resource::<VueInstallations>().0.0, vue.0);
}

/// Des zombies en chasse contournent des murs bâtis pendant qu'un chantier avance : repris d'un
/// instantané, le monde les voit fermés avant de recalculer les champs qui guident la chasse, et
/// un chantier fini au tick même de l'instantané ferme ses cases au suivant.
#[test]
fn reprise_exacte_avec_des_murs_et_des_zombies_en_chasse() {
    let p = commun::ouvrir(&[&[T]]);
    // Un instantané en plein chantier, un autre au tick même où il se finit (les zombies partent de
    // plus loin : ils n'atteignent pas les sapeurs avant).
    for (degage, fini) in [(0.0, false), (100.0, true)] {
        let scene = || {
            let mut m = Monde::new(catalogue_avec(146_500.0, BATIES), Some(p.clone()), "officiel").unwrap();
            let s = m.scenario.as_mut().unwrap();
            (s.densite_zombies, s.zones_peuplees) = (2.0, vec![T.zone()]);
            s.groupes[0].rayon_degage = degage;
            m
        };
        let mut a = app::app(scene(), 1, false);
        app::avancer_de(&mut a, 40);
        let mur = id(&a, "essai-mur");
        // Les constructions du scénario ont les premiers numéros.
        let sapeurs = SAPEURS.map(|n| n + 3).to_vec();
        construire(&mut a, sapeurs, mur, Pos { tile: T, local: [-52.0, 104.0] }, 0, 0);
        app::avancer_de(&mut a, 200);
        if fini {
            jusqu_a(&mut a, 3000, |a| constructions(a).iter().all(Construction::batie));
        }
        let r = commun::instantane(&mut a);
        let chasse = commun::zombies(&r.etat).iter().flatten().filter(|z| z.etat != zombies::Etat::Errance).count();
        let a_fermer: Vec<tiles::Bloquer> = r.etat.valeur("tiles.a_fermer").unwrap();
        assert!(chasse > 0 && a_fermer.is_empty() != fini, "{chasse} en chasse, {a_fermer:?}");
        let mut m = scene();
        m.reprise = Some(r);
        let mut b = app::app(m, 4, false);
        app::verifier(&mut b).unwrap();
        commun::avancer_ensemble(&mut a, &mut b, 300);
    }
}

#[test]
fn construction_du_scenario_dans_l_eau_arrete_le_serveur() {
    // La rivière des tiles d'essai, en j = 250 : y local de 1 m.
    let eau = "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837501.0\ntype = \"essai-caisse\"\n";
    assert!(arrete_en_erreur(eau));
}

#[test]
fn construction_empilee_sans_dessous_arrete_le_serveur() {
    let seule = "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837600.0\ntype = \"essai-caisse\"\nniveau = 1\n";
    assert!(arrete_en_erreur(seule));
}

#[test]
fn cap_du_groupe_au_depart() {
    // Le même groupe, tourné vers l'est (90°) : ses membres regardent l'est (0 rad).
    let est = "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146600.0\ny = 6837600.0\ncap = 90.0\nmembres = [\"fusilier\", \"fusilier\"]\n";
    let mut a = monde_avec(1, 146_500.0, est);
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    let mut v: Vec<(u32, f32)> = q.iter(a.world()).map(|(u, m)| (u.numero, m.cap)).collect();
    v.sort_by_key(|x| x.0);
    // Le premier groupe, sans cap : le nord ; le second : l'est.
    assert!(v[..4].iter().all(|(_, c)| (c - std::f32::consts::FRAC_PI_2).abs() < 1e-6), "{v:?}");
    assert!(v[4..].iter().all(|(_, c)| c.abs() < 1e-6), "{v:?}");
}

#[test]
fn seuls_barbeles_et_chevaux_de_frise_se_traversent() {
    let c = catalogue_avec(146_500.0, "");
    let traversees = c.constructions().iter().filter(|t| t.obstacle.traversee.is_some());
    assert_eq!(traversees.map(|t| t.id.as_str()).collect::<Vec<_>>(), ["chevaux-de-frise", "reseau-barbeles"]);
    // Sans bloc `obstacle`, elle arrête les zombies, au coût par défaut.
    let mur = c.construction(c.id_construction("essai-mur").unwrap()).unwrap();
    assert_eq!((mur.obstacle.cout, mur.obstacle.traversee), (40, None));
}

#[test]
fn seul_le_filet_se_pose_par_dessus() {
    let c = commun::base();
    let t = |id: &str| c.construction(c.id_construction(id).unwrap()).unwrap().clone();
    assert!(t("filet-de-camouflage").par_dessus());
    for id in ["tente", "zone-de-poser-helicoptere", "hopital-de-campagne", "emplacement-avion", "sacs-de-sable"] {
        assert!(!t(id).par_dessus(), "{id}");
    }
}

#[test]
fn une_ligne_d_un_seul_ordre_et_ses_refus() {
    let mut a = monde(1, 146_500.0);
    let mur = id(&a, "essai-mur");
    let e = |x: f32, y: f32, niveau| ElementPose { construction: mur, pos: ICI.offset([x, y]), cap: 0, niveau };
    // Cinq murs : bout à bout, un qui recouvre le précédent, un dans la rivière (j = 250),
    // un au niveau 1 (le mur n'en a qu'un).
    let elements =
        vec![e(0.0, 0.0, 0), e(4.0, 0.0, 0), e(6.0, 0.0, 0), e(8.0, 0.0, 0), e(0.0, -99.5, 0), e(12.0, 0.0, 1)];
    ordonner(&mut a, SAPEURS.to_vec(), pose(elements, 7));
    app::avancer_de(&mut a, 1);
    assert_eq!(constructions(&mut a).len(), 3, "trois murs posés");
    let messages = a.world().resource::<bevy::ecs::message::Messages<PoseJugee>>();
    let jugees: Vec<PoseJugee> = messages.get_cursor().read(messages).cloned().collect();
    assert_eq!(jugees.len(), 1);
    assert_eq!((jugees[0].jeton, jugees[0].elements), (7, 6));
    assert_eq!(
        jugees[0].refus,
        vec![(2, RefusChantier::Occupee), (4, RefusChantier::Terrain), (5, RefusChantier::Inconnu)]
    );
    // Les sapeurs bâtissent toute la ligne (une zone qui la couvre), sans autre ordre.
    assert!(matches!(ordre(&mut a, 1), Ordre::Batir { rayon, .. } if rayon >= 60.0));
}

#[test]
fn une_pose_en_plusieurs_ordres_a_une_seule_zone() {
    let mut a = monde(1, 146_500.0);
    let mur = id(&a, "essai-mur");
    let e = |x: f32| ElementPose { construction: mur, pos: ICI.offset([x, 0.0]), cap: 0, niveau: 0 };
    let zone = ZonePose::de(&[e(0.0), e(4.0), e(150.0), e(200.0)]).unwrap();
    for (jeton, elements) in [vec![e(0.0), e(4.0)], vec![e(150.0), e(200.0)]].into_iter().enumerate() {
        ordonner(&mut a, vec![1, 2], Consigne::Construire { elements, zone, jeton: jeton as u16 });
    }
    app::avancer_de(&mut a, 1);
    assert_eq!(constructions(&mut a).len(), 4);
    let zone_de = |a: &mut App, n: u32| match ordre(a, n) {
        Ordre::Batir { zone, rayon, .. } => (zone, rayon),
        o => panic!("{o:?}"),
    };
    let entiere = (zone.centre, f32::from(zone.rayon));
    assert_eq!((zone_de(&mut a, 1), zone_de(&mut a, 2)), (entiere, entiere), "pas la zone de la dernière part");
    // Un clic sur l'un de ses chantiers, au bord : toute la pose ; à côté : 60 m autour du point.
    ordonner(&mut a, vec![3], Consigne::Batir { zone: ICI.offset([201.5, 0.3]) });
    app::avancer_de(&mut a, 1);
    assert_eq!(zone_de(&mut a, 3), entiere);
    ordonner(&mut a, vec![3], Consigne::Batir { zone: ICI.offset([80.0, 0.0]) });
    app::avancer_de(&mut a, 1);
    assert_eq!(zone_de(&mut a, 3), (ICI.offset([80.0, 0.0]), 60.0));
    // Une zone qui ne couvre pas ses éléments ne compte pas : la leur.
    let ailleurs = ZonePose { centre: ICI.offset([-200.0, 0.0]), rayon: 60 };
    ordonner(&mut a, vec![3], Consigne::Construire { elements: vec![e(100.0)], zone: ailleurs, jeton: 2 });
    app::avancer_de(&mut a, 1);
    let (centre, rayon) = zone_de(&mut a, 3);
    assert!(centre.distance(e(100.0).pos) < 0.1 && rayon == 60.0, "{centre:?} {rayon}");
}

#[test]
fn des_batisseurs_en_plus_vont_plus_vite() {
    // Mur d'essai, minimum deux : à pied d'œuvre, chaque sapeur fait une part de travail par tick
    // (deux : la durée du catalogue ; trois : les deux tiers) ; sous le minimum, rien.
    for sapeurs in [vec![1, 2], vec![1, 2, 3]] {
        let mut a = monde(1, 146_500.0);
        let mur = id(&a, "essai-mur");
        let n = sapeurs.len() as u32;
        construire(&mut a, sapeurs, mur, ICI, 0, 0);
        jusqu_a(&mut a, 20 * 120, |a| constructions(a).first().is_some_and(|c| u32::from(c.presents) == n));
        let avant = constructions(&mut a)[0].travail;
        app::avancer_de(&mut a, 100);
        let fait = constructions(&mut a)[0].travail - avant;
        // L'expérience ajoute parfois les parts d'un tick : un peu plus, jamais moins.
        assert!((100 * n..=110 * n).contains(&fait), "{n} sapeurs : {fait} parts en 100 ticks");
        assert_eq!(constructions(&mut a)[0].duree, 600 * 2, "30 s à deux");
    }
}

#[test]
fn une_unite_sur_le_trace_s_ecarte() {
    let mut a = monde(1, 146_500.0);
    let mur = id(&a, "essai-mur");
    // Le chef de groupe tient sa position ; on pose un mur sur lui.
    let chef = position(&mut a, CHEF);
    construire(&mut a, SAPEURS.to_vec(), mur, chef, 0, 0);
    let emprise = Emprise::new(chef, 0, 4.0, 1.0);
    jusqu_a(&mut a, 20 * 30, |a| !emprise.contient(position(a, CHEF), 0.3));
    assert!(matches!(ordre(&mut a, CHEF), Ordre::Rejoindre { .. }), "il tient à côté");
    jusqu_a(&mut a, 20 * 180, |a| constructions(a)[0].batie());
    assert!(!emprise.contient(position(&mut a, CHEF), 0.3));
}

#[test]
fn un_camion_approvisionne_les_chantiers_de_la_zone() {
    // Le dépôt du scénario (deux gabions) est à 400 m, hors de portée ; un GBC 180 près du groupe.
    let camion = "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146440.0\ny = 6837640.0\nmembres = [\"gbc-180\"]\n";
    let mut a = monde_avec(1, 146_900.0, camion);
    let mur = id(&a, "essai-mur");
    construire(&mut a, SAPEURS.to_vec(), mur, ICI, 0, 0);
    construire(&mut a, vec![], mur, ICI.offset([4.0, 0.0]), 0, 0);
    app::avancer_de(&mut a, 1);
    // Le camion (numéro 4, après le groupe) : approvisionner la zone, sans autre ordre.
    ordonner(&mut a, vec![4], Consigne::Approvisionner { zone: ICI });
    app::avancer_de(&mut a, 1);
    assert!(matches!(ordre(&mut a, 4), Ordre::Approvisionner { .. }));
    jusqu_a(&mut a, 20 * 900, |a| constructions(a).iter().all(Construction::batie));
    // Plus rien n'y manque : il tient ; les deux gabions sont venus du dépôt lointain.
    jusqu_a(&mut a, 20 * 10, |a| ordre(a, 4) == Ordre::Tenir);
    assert_eq!(gabions(&mut a), 0.0);
}

#[test]
fn un_camion_livre_chaque_bout_d_une_grande_pose() {
    // Deux murs à 200 m l'un de l'autre, d'une même pose : un gabion posé près de l'un ne sert pas
    // l'autre (portée de 50 m). Le dépôt du scénario (deux gabions) est hors de portée des deux.
    let camion = "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146440.0\ny = 6837640.0\nmembres = [\"gbc-180\"]\n";
    let mut a = monde_avec(1, 146_900.0, camion);
    let mur = id(&a, "essai-mur");
    let e = |x: f32| ElementPose { construction: mur, pos: ICI.offset([x, 0.0]), cap: 0, niveau: 0 };
    ordonner(&mut a, SAPEURS.to_vec(), pose(vec![e(0.0), e(200.0)], 0));
    app::avancer_de(&mut a, 1);
    ordonner(&mut a, vec![4], Consigne::Approvisionner { zone: ICI });
    app::avancer_de(&mut a, 1);
    assert!(matches!(ordre(&mut a, 4), Ordre::Approvisionner { rayon, .. } if rayon > 100.0));
    jusqu_a(&mut a, 20 * 1200, |a| constructions(a).iter().all(Construction::batie));
    jusqu_a(&mut a, 20 * 10, |a| ordre(a, 4) == Ordre::Tenir);
    assert_eq!(gabions(&mut a), 0.0);
}

#[test]
fn un_aeronef_pose_bloque_le_chantier() {
    let nh90 = "[[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = 146600.0\ny = 6837600.0\ntype = \"nh90-caiman-tth\"\n";
    let mut a = monde_avec(1, 146_600.0, nh90);
    let mur = id(&a, "essai-mur");
    let (e, pos) =
        a.world_mut().query::<(Entity, &Aeronef, &Vol)>().single(a.world()).map(|(e, _, v)| (e, v.pos)).unwrap();
    // Tous ceux qui savent bâtir : l'aéronef a pu prendre un numéro avant eux.
    let tous: Vec<u32> = a.world_mut().query::<&Unite>().iter(a.world()).map(|u| u.numero).collect();
    construire(&mut a, tous, mur, pos, 0, 0);
    let pret = |c: &Construction| c.presents >= 2 && c.manque.is_empty();
    jusqu_a(&mut a, 20 * 240, |a| constructions(a).first().is_some_and(pret));
    app::avancer_de(&mut a, 20 * 5);
    let c = &constructions(&mut a)[0];
    assert_ne!(c.drapeaux & C_OCCUPEE, 0, "sous le fuselage");
    let travail = c.travail;
    app::avancer_de(&mut a, 20 * 30);
    assert_eq!(constructions(&mut a)[0].travail, travail, "le travail attend");
    // Parti, le mur se bâtit.
    a.world_mut().despawn(e);
    jusqu_a(&mut a, 20 * 120, |a| constructions(a)[0].batie());
}

#[test]
fn un_chantier_prive_de_materiaux_declenche_l_alerte() {
    // Dépôt hors de portée : les sapeurs attendent au bord du chantier.
    let mut a = monde(1, 146_900.0);
    let mur = id(&a, "essai-mur");
    construire(&mut a, SAPEURS.to_vec(), mur, ICI, 0, 0);
    let bloque = |a: &mut App| alertes(a, GenreAlerte::ChantierBloque).contains(&4);
    app::avancer_de(&mut a, 20 * 90);
    assert!(!bloque(&mut a), "pas avant 2 min");
    assert_eq!(constructions(&mut a)[0].drapeaux & C_BLOQUE, 0);
    jusqu_a(&mut a, 20 * 120, |a| bloque(a));
    assert_ne!(constructions(&mut a)[0].drapeaux & (C_BLOQUE | C_MATERIAUX), 0);
}

/// Les constructions du scénario ([`BATIES`]), intactes : le mur (0), les deux caisses empilées (1, 2) ;
/// puis le chef (3) et les sapeurs (4 à 6).
fn monde_bati() -> App {
    let mut a = monde_avec(1, 146_500.0, BATIES);
    assert!(constructions(&mut a).iter().all(|c| c.batie() && c.vie_vue() == INTACTE && c.ouvrage().is_none()));
    a
}

/// Change une construction, par numéro.
fn changer(a: &mut App, numero: u32, f: impl Fn(&mut Construction)) {
    let mut q = a.world_mut().query::<&mut Construction>();
    q.iter_mut(a.world_mut()).filter(|c| c.numero == numero).for_each(|mut c| f(&mut c));
}

/// Les alertes de ce genre, par numéro.
fn alertes(a: &App, genre: GenreAlerte) -> Vec<u32> {
    commun::alertes(a).into_iter().filter(|x| x.1 == genre).map(|x| x.0).collect()
}

/// Les cases de l'emprise laissent passer (`true`) ou arrêtent les piétons et les zombies.
fn ouvertes(a: &mut App, e: &Emprise) -> bool {
    let p: Vec<u8> = e.cases().into_iter().map(|(t, k)| passage(a, t, k) & (P_PIETON | P_ZOMBIE | P_BATI)).collect();
    let ouverte = p.iter().all(|x| *x == P_PIETON | P_ZOMBIE);
    assert!(ouverte || p.iter().all(|x| x & (P_PIETON | P_ZOMBIE) == 0), "{p:?}");
    ouverte
}

/// Des zombies de plus, dans cet `etat`, aux `places` de la tile, leur but au nord, en y = 126 ; sans
/// humain (retirés), rien d'autre ne les attire.
fn assaillants(a: &mut App, etat: zombies::Etat, places: &[[f32; 2]]) {
    let humains: Vec<Entity> = a.world_mut().query_filtered::<Entity, With<Unite>>().iter(a.world()).collect();
    for e in humains {
        a.world_mut().despawn(e);
    }
    let genre = a.world().resource::<Catalogue>().id_zombie("ordinaire").unwrap();
    let e = a.world().resource::<TilesActives>().0[&T];
    let mut z = a.world_mut().get_mut::<Zombies>(e).unwrap();
    for (k, &local) in places.iter().enumerate() {
        let mut zombie = Zombie::new(ASSAILLANT + k as u32, genre, local, 0.0);
        (zombie.etat, zombie.but, zombie.fin) = (etat, Pos { tile: T, local: [local[0], 126.0] }, 1_000_000);
        z.occupation[beta1_server::tiles::terrain::case(local).unwrap()] += 1;
        z.ajouter(zombie);
    }
}

/// Numéro du premier des [`assaillants`].
const ASSAILLANT: u32 = 90_000;

/// Assaillants passés au nord du mur (y de 118 à 122, cases entières).
fn passes(a: &App) -> usize {
    let e = a.world().resource::<TilesActives>().0[&T];
    let z = a.world().get::<Zombies>(e).unwrap();
    z.liste.iter().filter(|z| z.id >= ASSAILLANT && z.local[1] > 122.0).count()
}

#[test]
fn assez_entasses_les_zombies_passent_le_mur() {
    // Le mur haut de 1 m demande seize zombies ou corps sur 100 m² à son pied (A-05).
    let trois = [[-1.0, 117.5], [0.5, 117.5], [1.0, 117.5]];
    // Trois zombies, et vingt corps devant chaque moitié du mur : ils montent dessus et passent tous.
    let mut a = monde_bati();
    assaillants(&mut a, zombies::Etat::Chasse, &trois);
    let mut corps = a.world_mut().resource_mut::<Corps>();
    for x in [-1.0, 1.0] {
        corps.deposer(Pos { tile: T, local: [x, 117.5] }, 20, 0);
    }
    app::avancer_de(&mut a, 20 * 20);
    assert_eq!(passes(&a), 3);
    // Sans les corps, le mur les arrête.
    let mut a = monde_bati();
    assaillants(&mut a, zombies::Etat::Chasse, &trois);
    app::avancer_de(&mut a, 20 * 20);
    assert_eq!(passes(&a), 0);
    // Dix-huit zombies, trois par case : le premier rang passe sur le dos des autres.
    let mut a = monde_bati();
    let foule: Vec<[f32; 2]> = (0..18).map(|k| [(k % 6) as f32 * 0.6 - 1.5, 117.0 - (k / 6) as f32 * 2.0]).collect();
    assaillants(&mut a, zombies::Etat::Chasse, &foule);
    app::avancer_de(&mut a, 20 * 20);
    assert!(passes(&a) >= 3, "{} passés", passes(&a));
}

/// Un point de contrôle à la place du mur : une porte de 8 m sur 4, en travers du chemin.
#[test]
fn un_point_de_controle_laisse_passer_les_notres_pas_les_zombies() {
    let porte = || monde_avec(1, 146_500.0, &BATIES.replacen("essai-mur", "point-de-controle", 1));
    let mut a = porte();
    let c = constructions(&mut a)[0].clone();
    let e = Emprise::de(a.world().resource::<Catalogue>().construction(c.genre).unwrap(), c.pos, c.cap);
    for (t, k) in e.cases() {
        assert_eq!(passage(&mut a, t, k) & (P_PIETON | P_ZOMBIE | P_BATI), P_PIETON);
    }
    // Un sapeur va droit au nord : il passe dessous.
    let vers = |a: &mut App, y: f32| {
        let but = Pos { tile: T, local: [0.0, y] };
        ordonner(a, vec![4], Consigne::Rejoindre { but });
        jusqu_a(a, 20 * 90, |a| position(a, 4).distance(but) < 3.0);
    };
    vers(&mut a, 112.0);
    ordonner(&mut a, vec![4], Consigne::Rejoindre { but: Pos { tile: T, local: [0.0, 130.0] } });
    jusqu_a(&mut a, 20 * 30, |a| e.distance(position(a, 4)) == 0.0);
    vers(&mut a, 130.0);
    // Trois zombies en chasse s'y heurtent, et la frappent.
    let mut a = porte();
    assaillants(&mut a, zombies::Etat::Chasse, &[[-1.0, 117.5], [0.5, 117.5], [1.0, 117.5]]);
    app::avancer_de(&mut a, 20 * 20);
    assert_eq!(passes(&a), 0);
    assert!(constructions(&mut a)[0].vie < 1.0);
}

#[test]
fn les_barbeles_ralentissent_les_zombies() {
    // Même place que le mur, sur 10 m : 4 m de cases à traverser au cinquième de leur vitesse.
    let mut a = monde_avec(1, 146_500.0, &BATIES.replacen("essai-mur", "reseau-barbeles", 1));
    assaillants(&mut a, zombies::Etat::Chasse, &[[-1.0, 117.5], [0.5, 117.5], [1.0, 117.5]]);
    app::avancer_de(&mut a, 20 * 4);
    assert_eq!(passes(&a), 0, "sans eux, ils seraient déjà passés");
    app::avancer_de(&mut a, 20 * 10);
    assert_eq!(passes(&a), 3);
    // Ils les ont écrasés en passant.
    let vie = constructions(&mut a)[0].vie;
    assert!(vie < 1.0 && vie > 0.9, "{vie}");
}

#[test]
fn les_zombies_en_chasse_frappent_le_mur_qui_les_arrete() {
    // Trois zombies au pied du mur, leur but 6 m derrière. En chasse, ils le frappent ; en errance, non.
    for (etat, frappe) in [(zombies::Etat::Chasse, true), (zombies::Etat::Errance, false)] {
        let mut a = monde_bati();
        assaillants(&mut a, etat, &[[-1.0, 117.5], [0.5, 117.5], [1.0, 117.5]]);
        app::avancer_de(&mut a, 20 * 10);
        let c = constructions(&mut a);
        assert_eq!(c.len(), 3);
        if frappe {
            // Un point par seconde chacun, sur 3 600 : une trentaine en dix secondes.
            let perdu = (1.0 - c[0].vie) * 3600.0;
            assert!((15.0..=33.0).contains(&perdu), "{perdu} points");
            assert_eq!(c[0].drapeaux, C_BATISSEURS, "à réparer");
            assert_eq!(alertes(&a, GenreAlerte::ConstructionAttaquee), [0]);
        } else {
            assert_eq!(c[0].vie, 1.0);
            assert!(alertes(&a, GenreAlerte::ConstructionAttaquee).is_empty());
        }
        assert!(c[1..].iter().all(|c| c.vie == 1.0), "les caisses, à l'écart, n'ont rien");
    }
}

#[test]
fn detruite_elle_tombe_avec_ce_qu_elle_porte_et_rouvre_ses_cases() {
    let mut a = monde_bati();
    let caisses = Emprise::new(Pos { tile: T, local: [0.0, 100.0] }, 64, 2.0, 2.0);
    let mur = Emprise::new(Pos { tile: T, local: [0.0, 120.0] }, 0, 4.0, 1.0);
    assert!(!ouvertes(&mut a, &caisses) && !ouvertes(&mut a, &mur));
    // La caisse du dessous : celle du dessus tombe avec elle, pas le mur.
    changer(&mut a, 1, |c| c.vie = 0.0);
    app::avancer_de(&mut a, 25);
    assert_eq!(constructions(&mut a).iter().map(|c| c.numero).collect::<Vec<_>>(), [0]);
    assert!(ouvertes(&mut a, &caisses) && !ouvertes(&mut a, &mur));
    // Une seule alerte pour la tile, qui retombe.
    assert_eq!(alertes(&a, GenreAlerte::ConstructionDetruite), [1]);
    app::avancer_de(&mut a, 20 * 31);
    assert!(alertes(&a, GenreAlerte::ConstructionDetruite).is_empty());
    // La place est libre : on peut y rebâtir.
    let caisse = id(&a, "essai-caisse");
    construire(&mut a, vec![], caisse, Pos { tile: T, local: [0.0, 100.0] }, 64, 0);
    app::avancer_de(&mut a, 1);
    assert_eq!(constructions(&mut a).len(), 2);
}

#[test]
fn une_case_partagee_reste_fermee_tant_qu_une_construction_la_ferme() {
    // Deux murs de part et d'autre de la limite d'une case : le premier (y de 119,5 à 120,5) et un
    // second accolé (y de 120,6 à 121,6) ferment tous deux la rangée de cases de 120 à 122 m.
    let voisin = "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = 146500.0\ny = 6837621.1\ntype = \"essai-mur\"\ncap = 90.0\n";
    let mut a = monde_avec(1, 146_500.0, &format!("{BATIES}{voisin}"));
    assert_eq!(constructions(&mut a).len(), 4);
    let case = |y: f32| beta1_server::tiles::terrain::case([0.5, y]).unwrap();
    changer(&mut a, 0, |c| c.vie = 0.0);
    app::avancer_de(&mut a, 3);
    assert_eq!(constructions(&mut a).len(), 3);
    assert_eq!(passage(&mut a, T, case(119.0)) & (P_PIETON | P_ZOMBIE), P_PIETON | P_ZOMBIE, "elle seule");
    assert_eq!(passage(&mut a, T, case(121.0)) & (P_PIETON | P_ZOMBIE), 0, "le voisin la ferme encore");
    changer(&mut a, 3, |c| c.vie = 0.0);
    app::avancer_de(&mut a, 3);
    assert_eq!(passage(&mut a, T, case(121.0)) & (P_PIETON | P_ZOMBIE), P_PIETON | P_ZOMBIE);
}

#[test]
fn le_souffle_d_une_bombe_detruit_un_mur() {
    let mut a = monde_bati();
    let bombe = a.world().resource::<Catalogue>().id_bombe("aasm-hammer").unwrap();
    let tick = a.world().resource::<Tick>().0 + 10;
    a.world_mut().write_message(Tir { pos: Pos { tile: T, local: [1.0, 121.5] }, bombe, tick, id: 1 });
    app::avancer_de(&mut a, 9);
    assert_eq!(constructions(&mut a).len(), 3, "rien avant l'explosion");
    app::avancer_de(&mut a, 3);
    assert!(constructions(&mut a).iter().all(|c| c.numero != 0), "le mur, à 1,5 m");
}

#[test]
fn les_batisseurs_reparent_avec_des_materiaux_au_prorata() {
    let mut a = monde_bati();
    changer(&mut a, 0, |c| c.vie = 0.5);
    app::avancer_de(&mut a, 1);
    let c = &constructions(&mut a)[0];
    assert_eq!((c.drapeaux, c.vie_vue()), (C_BATISSEURS, 128), "bâtie, à réparer");
    ordonner(&mut a, SAPEURS.map(|n| n + 3).to_vec(), Consigne::Batir { zone: ICI });
    let ticks = jusqu_a(&mut a, 20 * 180, |a| constructions(a)[0].vie == 1.0);
    // La moitié de 30 s à deux, un peu moins à trois.
    assert!(ticks >= 200, "{ticks} ticks");
    assert!((gabions(&mut a) - 1.5).abs() < 1e-3, "un demi-gabion sur les deux du dépôt");
    app::avancer_de(&mut a, 1);
    let c = &constructions(&mut a)[0];
    assert!(c.batie() && c.manque.is_empty() && c.reparation.is_none() && c.drapeaux == 0, "{c:?}");
}

#[test]
fn demonter_rend_un_quart_des_materiaux() {
    let mut a = monde_bati();
    let mur = Emprise::new(Pos { tile: T, local: [0.0, 120.0] }, 0, 4.0, 1.0);
    // Sans unité : marqué, il attend des bâtisseurs ; on peut y renoncer.
    ordonner(&mut a, vec![], Consigne::Demonter { constructions: vec![0], annuler: false });
    app::avancer_de(&mut a, 1);
    assert_eq!(constructions(&mut a)[0].drapeaux, C_BATISSEURS | C_DEMONTAGE);
    ordonner(&mut a, vec![], Consigne::Demonter { constructions: vec![0], annuler: true });
    app::avancer_de(&mut a, 1);
    assert_eq!((constructions(&mut a)[0].drapeaux, constructions(&mut a)[0].ouvrage()), (0, None));
    // Donné aux sapeurs, ils y vont : commencé, le mur n'est plus bâti et rouvre ses cases.
    ordonner(&mut a, SAPEURS.map(|n| n + 3).to_vec(), Consigne::Demonter { constructions: vec![0], annuler: false });
    jusqu_a(&mut a, 20 * 180, |a| !constructions(a)[0].batie());
    app::avancer_de(&mut a, 2);
    assert_eq!(constructions(&mut a)[0].numero, 0, "pas encore démonté");
    assert!(ouvertes(&mut a, &mur));
    jusqu_a(&mut a, 20 * 60, |a| constructions(a).iter().all(|c| c.numero != 0));
    app::avancer_de(&mut a, 2);
    assert!((gabions(&mut a) - 2.25).abs() < 1e-3, "un quart de gabion rendu");
    let mut q = a.world_mut().query::<&Depot>();
    let sol: Vec<Pos> = q.iter(a.world()).filter(|d| d.sol).map(|d| d.pos).collect();
    assert_eq!(sol.len(), 1, "au sol, à sa place");
    assert!(sol[0].distance(mur.centre) < 0.1);
}

#[test]
fn on_demonte_une_pile_par_le_haut() {
    let mut a = monde_bati();
    let caisses = Emprise::new(Pos { tile: T, local: [0.0, 100.0] }, 64, 2.0, 2.0);
    // La caisse du dessous : celle qu'elle porte est à démonter aussi, et d'abord.
    ordonner(&mut a, SAPEURS.map(|n| n + 3).to_vec(), Consigne::Demonter { constructions: vec![1], annuler: false });
    app::avancer_de(&mut a, 1);
    assert!(constructions(&mut a)[1..].iter().all(|c| c.demontage));
    // On n'y empile plus rien.
    let caisse = id(&a, "essai-caisse");
    jusqu_a(&mut a, 20 * 180, |a| {
        let c = constructions(a);
        let haut = c.iter().any(|c| c.numero == 2);
        assert!(!haut || c.iter().any(|c| c.numero == 1 && c.batie()), "le dessous d'abord");
        !haut
    });
    construire(&mut a, vec![], caisse, caisses.centre, 64, 1);
    app::avancer_de(&mut a, 1);
    assert!(constructions(&mut a).iter().all(|c| c.niveau == 0));
    jusqu_a(&mut a, 20 * 180, |a| constructions(a).len() == 1);
    app::avancer_de(&mut a, 2);
    assert!(ouvertes(&mut a, &caisses));
}

/// Déplacer : ce qu'on quitte et ce qu'on pose sont dans la même zone, et le démontage passe d'abord.
#[test]
fn on_releve_avant_de_reposer_ailleurs() {
    let mut a = monde_bati();
    let mur = id(&a, "essai-mur");
    let ancien = Pos { tile: T, local: [0.0, 120.0] };
    // Le nouvel emplacement est plus près des sapeurs que l'ancien.
    let nouveau = Pos { tile: T, local: [-30.0, 100.0] };
    let element = |pos| ElementPose { construction: mur, pos, cap: 0, niveau: 0 };
    let zone = ZonePose::de(&[element(nouveau), element(ancien)]).unwrap();
    // Le mur et une caisse, d'un seul ordre ; à la caisse, on renonce.
    ordonner(&mut a, vec![], Consigne::Demonter { constructions: vec![0, 2], annuler: false });
    ordonner(&mut a, vec![], Consigne::Demonter { constructions: vec![2], annuler: true });
    let consigne = Consigne::Construire { elements: vec![element(nouveau)], zone, jeton: 0 };
    ordonner(&mut a, SAPEURS.map(|n| n + 3).to_vec(), consigne);
    app::avancer_de(&mut a, 1);
    let c = constructions(&mut a);
    assert_eq!(c.iter().map(|c| c.demontage).collect::<Vec<_>>(), [true, false, false, false], "{c:?}");
    jusqu_a(&mut a, 20 * 180, |a| {
        let c = constructions(a);
        assert_eq!(c.last().unwrap().travail, 0, "le nouveau attend que l'ancien soit relevé");
        c[0].numero != 0
    });
    jusqu_a(&mut a, 20 * 180, |a| constructions(a).last().unwrap().batie());
    assert_eq!(constructions(&mut a).len(), 3);
}

#[test]
fn un_chantier_disparait_aussitot() {
    let mut a = monde(1, 146_500.0);
    let mur = id(&a, "essai-mur");
    construire(&mut a, vec![], mur, ICI, 0, 0);
    app::avancer_de(&mut a, 1);
    let numero = constructions(&mut a)[0].numero;
    ordonner(&mut a, vec![], Consigne::Demonter { constructions: vec![numero], annuler: false });
    app::avancer_de(&mut a, 2);
    assert!(constructions(&mut a).is_empty());
    assert_eq!(gabions(&mut a), 2.0, "rien ne lui avait été livré");
    // Livré, mais pas commencé (un chantier demande deux sapeurs) : tout est rendu.
    construire(&mut a, vec![1], mur, ICI, 0, 0);
    jusqu_a(&mut a, 20 * 120, |a| constructions(a).first().is_some_and(|c| c.manque.is_empty()));
    assert!((gabions(&mut a) - 1.0).abs() < 1e-3);
    let c = constructions(&mut a)[0].clone();
    assert_eq!(c.travail, 0);
    ordonner(&mut a, vec![], Consigne::Demonter { constructions: vec![c.numero], annuler: false });
    app::avancer_de(&mut a, 2);
    assert!(constructions(&mut a).is_empty());
    assert!((gabions(&mut a) - 2.0).abs() < 1e-3);
    // Entamé, il ne demande personne pour le défaire : la moitié bâtie ne rend que son quart, l'autre rend tout.
    construire(&mut a, vec![1], mur, ICI, 0, 0);
    jusqu_a(&mut a, 20 * 120, |a| constructions(a).first().is_some_and(|c| c.manque.is_empty()));
    let numero = constructions(&mut a)[0].numero;
    changer(&mut a, numero, |c| c.travail = c.duree / 2);
    let moitie = constructions(&mut a)[0].travail as f32 / constructions(&mut a)[0].duree as f32;
    ordonner(&mut a, vec![], Consigne::Demonter { constructions: vec![numero], annuler: false });
    app::avancer_de(&mut a, 2);
    assert!(constructions(&mut a).is_empty());
    assert!((gabions(&mut a) - (2.0 - 0.75 * moitie)).abs() < 1e-3);
}

/// Reprise d'un instantané au tick où une pile en cours de démontage est détruite (ses cases se
/// rouvrent au suivant) ; ses bâtisseurs vont ensuite réparer le mur.
#[test]
fn reprise_exacte_au_tick_d_une_destruction() {
    let p = commun::ouvrir(&[&[T]]);
    let scene = || Monde::new(catalogue_avec(146_500.0, BATIES), Some(p.clone()), "officiel").unwrap();
    let mut a = app::app(scene(), 1, false);
    app::avancer_de(&mut a, 40);
    ordonner(&mut a, vec![4, 5, 6], Consigne::Demonter { constructions: vec![2], annuler: false });
    jusqu_a(&mut a, 20 * 180, |a| constructions(a).iter().any(|c| c.demontage && !c.batie()));
    changer(&mut a, 0, |c| c.vie = 0.3);
    changer(&mut a, 1, |c| c.vie = 0.0);
    app::avancer_de(&mut a, 1);
    assert_eq!(constructions(&mut a).len(), 1);
    let r = commun::instantane(&mut a);
    let a_rouvrir: Vec<tiles::Debloquer> = r.etat.valeur("tiles.a_rouvrir").unwrap();
    assert!(!a_rouvrir.is_empty());
    let mut m = scene();
    m.reprise = Some(r);
    let mut b = app::app(m, 4, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 600);
    assert!(constructions(&mut b)[0].reparation.is_some() || constructions(&mut b)[0].vie == 1.0);
}

/// Un EGAME de plus, numéroté après le groupe.
const EGAME: u32 = 4;
const PARC: &str = "[[scenario.groupes]]\nzone = \"LAMB93\"\nx = 146460.0\ny = 6837600.0\nmembres = [\"egame\"]\n";

/// Change le réservoir de l'EGAME, et rend ce qu'il a.
fn reservoir(a: &mut App, litres: Option<f32>) -> f32 {
    let mut q = a.world_mut().query::<(&Unite, &mut Carburant)>();
    let (_, mut c) = q.iter_mut(a.world_mut()).find(|(u, _)| u.numero == EGAME).unwrap();
    if let Some(l) = litres {
        (c.litres, c.au_plein) = (l, false);
    }
    c.litres
}

#[test]
fn un_engin_leve_seul_un_talus_et_brule_son_carburant() {
    let mut a = monde_avec(1, 146_500.0, PARC);
    let talus = id(&a, "talus");
    construire(&mut a, vec![1, 2, 3, EGAME], talus, ICI, 0, 0);
    app::avancer_de(&mut a, 1);
    assert_eq!(ordre(&mut a, 1), Ordre::Tenir, "un talus ne se lève pas à la pelle");
    assert!(matches!(ordre(&mut a, EGAME), Ordre::Batir { .. }));
    // Il s'arrête au bord, la caisse hors de l'emprise, et vaut trente bâtisseurs.
    jusqu_a(&mut a, 20 * 120, |a| constructions(a)[0].presents == 30);
    app::avancer_de(&mut a, 40);
    let (travail, litres) = (constructions(&mut a)[0].travail, reservoir(&mut a, None));
    app::avancer_de(&mut a, 200);
    assert_eq!(constructions(&mut a)[0].travail - travail, 200 * 30);
    // 30 L/h, soit un douzième de litre en dix secondes.
    let brule = litres - reservoir(&mut a, None);
    assert!((0.07..0.10).contains(&brule), "{brule} L");
    // À sec, il n'avance plus.
    reservoir(&mut a, Some(0.0));
    app::avancer_de(&mut a, 3);
    let travail = constructions(&mut a)[0].travail;
    app::avancer_de(&mut a, 40);
    assert_eq!((constructions(&mut a)[0].presents, constructions(&mut a)[0].travail), (0, travail));
    // Le plein fait, il finit : le talus ferme le passage et coupe la vue.
    reservoir(&mut a, Some(100.0));
    let numero = constructions(&mut a)[0].numero;
    changer(&mut a, numero, |c| c.travail = c.duree - 60);
    jusqu_a(&mut a, 20 * 20, |a| constructions(a)[0].batie());
    app::avancer_de(&mut a, 2);
    let e = Emprise::new(ICI, 0, 4.0, 4.0);
    assert!(!ouvertes(&mut a, &e));
    assert!(e.cases().into_iter().all(|(t, k)| passage(&mut a, t, k) & P_BATI != 0));
}

/// Un mur Bremer ou un conteneur ne se porte pas : sans grue, des sapeurs n'y font rien, et vont bâtir ailleurs s'ils le
/// peuvent. Avec elle, ils l'aident ; sans elle, ils ne le démontent pas non plus.
#[test]
fn ce_qui_se_leve_attend_sa_grue() {
    const DEPANNEUR: u32 = EGAME;
    let mut a = monde_avec(1, 146_500.0, &PARC.replace("egame", "depanneur-roues"));
    let (bloc, caisse) = (id(&a, "essai-bloc"), id(&a, "essai-caisse"));
    construire(&mut a, SAPEURS.to_vec(), bloc, ICI, 0, 0);
    app::avancer_de(&mut a, 1);
    jusqu_a(&mut a, 20 * 120, |a| constructions(a)[0].presents == 3);
    app::avancer_de(&mut a, 60);
    let c = constructions(&mut a)[0].clone();
    assert_eq!((c.travail, c.presents, c.drapeaux), (0, 3, C_BATISSEURS));
    // Une caisse à côté se porte : ils y vont, puis reviennent attendre.
    construire(&mut a, vec![], caisse, ICI.offset([12.0, 0.0]), 0, 0);
    jusqu_a(&mut a, 20 * 120, |a| constructions(a).get(1).is_some_and(Construction::batie));
    jusqu_a(&mut a, 20 * 60, |a| constructions(a)[0].presents == 3);
    assert_eq!(constructions(&mut a)[0].travail, 0);
    // Le dépanneur arrive : trois hommes et ses douze bras.
    ordonner(&mut a, vec![DEPANNEUR], Consigne::Batir { zone: ICI });
    jusqu_a(&mut a, 20 * 120, |a| constructions(a)[0].presents == 15);
    assert_eq!(constructions(&mut a)[0].drapeaux & C_BATISSEURS, 0);
    jusqu_a(&mut a, 20 * 60, |a| constructions(a)[0].batie());
    // À sec, il ne lève plus rien : le démontage attend.
    reservoir(&mut a, Some(0.0));
    let numero = constructions(&mut a)[0].numero;
    ordonner(&mut a, SAPEURS.to_vec(), Consigne::Demonter { constructions: vec![numero], annuler: false });
    jusqu_a(&mut a, 20 * 60, |a| constructions(a)[0].presents == 3);
    let travail = constructions(&mut a)[0].travail;
    app::avancer_de(&mut a, 60);
    assert_eq!(constructions(&mut a)[0].travail, travail);
}

/// Une grue où personne n'est aux commandes ne retient pas les sapeurs au chantier qu'elle devrait lever : ils vont bâtir
/// ce qui se porte. L'un d'eux au volant, elle lève.
#[test]
fn une_grue_sans_conducteur_ne_retient_personne() {
    const GRUE: u32 = EGAME;
    let mut a = monde_avec(1, 146_500.0, &PARC.replace("egame", "grue-mobile"));
    let (bloc, caisse) = (id(&a, "essai-bloc"), id(&a, "essai-caisse"));
    construire(&mut a, [&SAPEURS[..], &[GRUE]].concat(), bloc, ICI, 0, 0);
    app::avancer_de(&mut a, 1);
    jusqu_a(&mut a, 20 * 120, |a| constructions(a)[0].presents == 3);
    construire(&mut a, vec![], caisse, ICI.offset([12.0, 0.0]), 0, 0);
    jusqu_a(&mut a, 20 * 120, |a| constructions(a).get(1).is_some_and(Construction::batie));
    assert_eq!(constructions(&mut a)[0].travail, 0);
    ordonner(&mut a, vec![SAPEURS[0]], Consigne::Embarquer { vehicule: GRUE });
    jusqu_a(&mut a, 20 * 240, |a| constructions(a)[0].batie());
}

#[test]
fn un_engin_trouve_ne_travaille_qu_avec_quelqu_un_aux_commandes() {
    const BULLDOZER: u32 = EGAME;
    let mut a = monde_avec(1, 146_500.0, &PARC.replace("egame", "bulldozer"));
    let talus = id(&a, "talus");
    construire(&mut a, vec![BULLDOZER], talus, ICI, 0, 0);
    app::avancer_de(&mut a, 20 * 30);
    assert_eq!(constructions(&mut a)[0].presents, 0);
    let consigne = Consigne::Embarquer { vehicule: BULLDOZER };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![1], consigne });
    // Il garde son ordre : quelqu'un à bord, il y va, et vaut trente-cinq bâtisseurs.
    jusqu_a(&mut a, 20 * 180, |a| constructions(a)[0].presents == 35);
}

#[test]
fn un_fosse_arrete_les_zombies_et_leurs_coups_n_y_font_rien() {
    // À la place du mur : on voit par-dessus.
    let mut a = monde_avec(1, 146_500.0, &BATIES.replacen("essai-mur", "fosse", 1));
    let e = Emprise::new(Pos { tile: T, local: [0.0, 120.0] }, 0, 4.0, 4.0);
    assert!(!ouvertes(&mut a, &e));
    assert!(e.cases().into_iter().all(|(t, k)| passage(&mut a, t, k) & P_BATI == 0));
    assaillants(&mut a, zombies::Etat::Chasse, &[[-1.0, 117.5], [0.5, 117.5], [1.0, 117.5]]);
    app::avancer_de(&mut a, 20 * 10);
    assert_eq!(passes(&a), 0);
    assert_eq!(constructions(&mut a)[0].vie, 1.0);
    assert!(alertes(&a, GenreAlerte::ConstructionAttaquee).is_empty());
}

/// Deux tentes bord à bord, une troisième à trente mètres.
const TENTES: &str = r#"
[[scenario.constructions]]
zone = "LAMB93"
x = 146600.0
y = 6837460.0
type = "tente"

[[scenario.constructions]]
zone = "LAMB93"
x = 146607.0
y = 6837460.0
type = "tente"

[[scenario.constructions]]
zone = "LAMB93"
x = 146640.0
y = 6837460.0
type = "tente"
"#;

/// Le feu gagne une tente, puis sa voisine, pas celle d'à côté ; il les détruit (A-06). Repris d'un instantané en
/// plein feu, il brûle au même rythme.
#[test]
fn le_feu_passe_d_une_tente_a_l_autre() {
    let p = commun::ouvrir(&[&[T]]);
    let scene = || Monde::new(catalogue_avec(146_500.0, TENTES), Some(p.clone()), "officiel").unwrap();
    let mut a = app::app(scene(), 1, false);
    app::avancer_de(&mut a, 40);
    assert_eq!(constructions(&mut a).len(), 3);
    let brulent = |a: &App| alertes(a, GenreAlerte::ConstructionEnFeu);
    jusqu_a(&mut a, 20 * 120, |a| {
        commun::flamme(a, Pos { tile: T, local: [95.0, -40.0] });
        !brulent(a).is_empty()
    });
    assert_eq!(brulent(&a), [0]);
    app::avancer_de(&mut a, 20 * 10);
    assert!(constructions(&mut a)[0].vie_vue() < INTACTE);
    let mut m = scene();
    m.reprise = Some(commun::instantane(&mut a));
    let mut b = app::app(m, 4, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 20 * 60);
    jusqu_a(&mut a, 20 * 600, |a| constructions(a).len() == 1);
    app::avancer_de(&mut a, 20 * 60);
    let reste = constructions(&mut a);
    assert_eq!((reste[0].numero, reste[0].vie_vue()), (2, INTACTE));
}
