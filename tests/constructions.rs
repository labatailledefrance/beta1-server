//! Constructions : pose d'un chantier ou d'une ligne, refus, bâtisseurs (et leur nombre),
//! matériaux pris au dépôt, approvisionnement par camion, unités écartées de l'emprise,
//! alerte de chantier bloqué, travail, cases fermées, empilement, déterminisme.

mod commun;

use std::path::Path;

use bevy::prelude::*;

use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{
    C_BATISSEURS, C_BLOQUE, C_MATERIAUX, C_OCCUPEE, Consigne, ElementPose, GenreAlerte, RefusChantier,
};
use beta1_server::alertes::Alertes;
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::{self, Catalogue};
use beta1_server::constructions::PoseJugee;
use beta1_server::constructions::{Construction, Emprise};
use beta1_server::determinisme::StateHash;
use beta1_server::logistique::Depot;
use beta1_server::tiles::terrain::{P_BATI, P_PIETON, P_ZOMBIE};
use beta1_server::tiles::{self, TileActive, TilesActives};
use beta1_server::unites::{Mobile, Ordre, OrdreJoueur, Unite};
use beta1_server::zombies;

/// Tile du groupe (tiles d'essai : bâti pour i < 100, rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Le chef de groupe, puis trois sapeurs.
const CHEF: u32 = 0;
const SAPEURS: [u32; 3] = [1, 2, 3];
/// Centre du premier chantier.
const ICI: Pos = Pos { tile: T, local: [0.0, 100.0] };

/// Mod `base` et un mod d'essai : un chef de groupe et trois sapeurs en (-60, 100) de `T`,
/// un mur bas de 4 × 1 m bâti en 30 s, un conteneur empilable qui coupe la vue, et un dépôt
/// à `x_depot` (rayon 80 m) qui a deux gabions ; sans zombie.
/// Comme [`catalogue`], avec des entrées de plus à la fin du scénario.
fn catalogue_avec(x_depot: f64, plus: &str) -> Catalogue {
    let d = commun::dossier();
    std::os::unix::fs::symlink(Path::new(env!("CARGO_MANIFEST_DIR")).join("mods/base"), d.join("base")).unwrap();
    for dossier in ["scenarios", "constructions", "locales/fr"] {
        std::fs::create_dir_all(d.join("essai-chantier").join(dossier)).unwrap();
    }
    std::fs::write(
        d.join("essai-chantier/mod.toml"),
        "id = \"essai-chantier\"\nversion = \"0.1.0\"\ndependances = [\"base\"]\n",
    )
    .unwrap();
    std::fs::write(
        d.join("essai-chantier/locales/fr/essai.ftl"),
        "construction-essai-mur = Mur d'essai\nconstruction-essai-caisse = Caisse d'essai\n",
    )
    .unwrap();
    std::fs::write(
        d.join("essai-chantier/constructions/essai-mur.toml"),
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
    )
    .unwrap();
    std::fs::write(
        d.join("essai-chantier/constructions/essai-caisse.toml"),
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
    )
    .unwrap();
    std::fs::write(
        d.join("essai-chantier/scenarios/officiel.toml"),
        format!(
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
        ),
    )
    .unwrap();
    catalogue::charger(&d, &["base".to_owned(), "essai-chantier".to_owned()]).unwrap()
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
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites,
        consigne: Consigne::Construire { elements, jeton: 0 },
    });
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
    q.iter(a.world()).flat_map(|d| d.stocks.iter()).filter(|(r, _)| *r == g).map(|(_, q)| *q).sum()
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
    let mut a = monde(2, 146_500.0);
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
    let mut a = monde(2, 146_900.0);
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
        let mut a = monde_avec(2, 146_900.0, &tas);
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
    let mut a = monde(2, 146_500.0);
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
        let mur = id(&a, "essai-mur");
        construire(&mut a, SAPEURS.to_vec(), mur, ICI, 10, 0);
        construire(&mut a, vec![], mur, ICI.offset([0.0, 3.0]), 10, 0);
        app::avancer_de(&mut a, 2400);
        assert!(constructions(&mut a)[0].batie());
        a.world().resource::<StateHash>().0
    };
    assert_eq!(hash(1), hash(4));
}

#[test]
fn pas_de_chantier_sur_des_corps() {
    use beta1_server::corps::Corps;
    let mut a = monde(2, 146_500.0);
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
    let mut a = monde_avec(2, 146_500.0, BATIES);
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
        let mut a = app::app(scene(), 2, false);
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
fn seul_le_filet_se_pose_par_dessus() {
    let c = commun::base();
    let t = |id: &str| c.construction(c.id_construction(id).unwrap()).unwrap().clone();
    assert!(beta1_server::constructions::par_dessus(&t("filet-de-camouflage")));
    for id in ["tente", "zone-de-poser-helicoptere", "hopital-de-campagne", "emplacement-avion", "sacs-de-sable"] {
        assert!(!beta1_server::constructions::par_dessus(&t(id)), "{id}");
    }
}

#[test]
fn une_ligne_d_un_seul_ordre_et_ses_refus() {
    let mut a = monde(2, 146_500.0);
    let mur = id(&a, "essai-mur");
    let e = |x: f32, y: f32, niveau| ElementPose { construction: mur, pos: ICI.offset([x, y]), cap: 0, niveau };
    // Cinq murs : bout à bout, un qui recouvre le précédent, un dans la rivière (j = 250),
    // un au niveau 1 (le mur n'en a qu'un).
    let elements =
        vec![e(0.0, 0.0, 0), e(4.0, 0.0, 0), e(6.0, 0.0, 0), e(8.0, 0.0, 0), e(0.0, -99.5, 0), e(12.0, 0.0, 1)];
    ordonner(&mut a, SAPEURS.to_vec(), Consigne::Construire { elements, jeton: 7 });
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
    let mut a = monde(2, 146_500.0);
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
    let mut a = monde_avec(2, 146_900.0, camion);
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
fn un_chantier_prive_de_materiaux_declenche_l_alerte() {
    // Dépôt hors de portée : les sapeurs attendent au bord du chantier.
    let mut a = monde(2, 146_900.0);
    let mur = id(&a, "essai-mur");
    construire(&mut a, SAPEURS.to_vec(), mur, ICI, 0, 0);
    let bloque = |a: &mut App| {
        a.world().resource::<Alertes>().liste.iter().any(|x| x.genre == GenreAlerte::ChantierBloque && x.unite == 4)
    };
    app::avancer_de(&mut a, 20 * 90);
    assert!(!bloque(&mut a), "pas avant 2 min");
    assert_eq!(constructions(&mut a)[0].drapeaux & C_BLOQUE, 0);
    jusqu_a(&mut a, 20 * 120, |a| bloque(a));
    assert_ne!(constructions(&mut a)[0].drapeaux & (C_BLOQUE | C_MATERIAUX), 0);
}
