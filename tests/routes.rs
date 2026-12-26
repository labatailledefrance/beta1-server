//! Routes : classes d'itinéraire, CCH contre Dijkstra, mise en service à tick fixé.

mod commun;

use std::path::Path;
use std::sync::Arc;

use ruzstd::encoding::{CompressionLevel, compress_to_vec};

use beta1_common::geo::TileId;
use beta1_common::graph::{RoadAttr, RoadGraph, Structure};
use beta1_common::rng::hash3;
use beta1_server::app;
use beta1_server::catalogue::{Catalogue, ChargePont, IdItineraire};
use beta1_server::routes::classes::metrique;
use beta1_server::routes::ponts::limiter;
use beta1_server::routes::{EN_SERVICE, Reseau, Routes};
use beta1_server::tiles::Publication;
use commun::{base, dossier, monde, publication};

/// Petit réseau :
///
/// ```text
///   0 ──autoroute, sens direct──▶ 1 ──route, pont de 26 t──▶ 2
///   │                                                        ▲
///   └──route──▶ 3 ──route─────────────────────────────────────┘   2 ──sentier── 4
/// ```
fn petit_reseau() -> RoadGraph {
    let route = RoadAttr { nature: 2, importance: 3, ..Default::default() };
    let aretes: [(u32, u32, u32, RoadAttr, Option<u32>); 5] = [
        (0, 1, 1_000_000, RoadAttr { nature: 0, direction: 1, ..route }, None),
        (1, 2, 1_000_000, route, Some(0)),
        (0, 3, 2_000_000, route, None),
        (3, 2, 2_000_000, route, None),
        (2, 4, 500_000, RoadAttr { nature: 7, ..route }, None),
    ];
    RoadGraph {
        nodes: (0..5).map(|k| [k * 16_000, 0]).collect(),
        u: aretes.iter().map(|a| a.0).collect(),
        v: aretes.iter().map(|a| a.1).collect(),
        length_mm: aretes.iter().map(|a| a.2).collect(),
        ids: (1..=5).collect(),
        first_rank: vec![0; 5],
        attrs: aretes.iter().map(|a| a.3).collect(),
        structure_of: aretes.iter().map(|a| a.4).collect(),
        structures: vec![Structure { bridge: Some(77), load_t: 26, width_dm: 0 }],
        geometry_start: vec![0; 6],
        points: vec![],
        order: vec![2, 0, 4, 1, 3],
    }
}

fn classe(c: &Catalogue, id: &str) -> IdItineraire {
    c.id_itineraire(id).unwrap()
}

#[test]
fn classes_du_mod_base() {
    let c = base();
    let ids: Vec<&str> = c.itineraires().iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["blinde", "camion", "char", "leger", "pieton", "porte-char"]);
    let camion = &c.itineraires()[classe(&c, "camion").0 as usize];
    assert_eq!((camion.masse_t, camion.largeur_dm, camion.vmax[0]), (32, 26, 90));
}

/// Une charge limite écrite à la main remplace celle de la chaîne (B-03) : le camion de 32 t passe
/// alors sur le pont.
#[test]
fn charge_ecrite_a_la_main() {
    let c = base();
    let camion = classe(&c, "camion");
    let mut g = petit_reseau();
    let charge = |pont| [ChargePont { pont, charge_t: 40 }];
    assert_eq!(limiter(&mut g, &charge(76)), 0);
    assert_eq!(g, petit_reseau(), "un autre pont ne change rien");
    assert_eq!(limiter(&mut g, &charge(77)), 1);
    let noeuds = |g| Reseau::construire(g, c.itineraires()).chemin(camion, 0, 2).unwrap().noeuds;
    assert_eq!((noeuds(petit_reseau()), noeuds(g)), (vec![0, 3, 2], vec![0, 1, 2]));
}

#[test]
fn ponts_sens_uniques_et_sentiers() {
    let c = base();
    let r = Reseau::construire(petit_reseau(), c.itineraires());
    let (camion, pieton) = (classe(&c, "camion"), classe(&c, "pieton"));
    // Le camion (32 t) évite le pont de 26 t : détour par 3.
    let ch = r.chemin(camion, 0, 2).unwrap();
    assert_eq!(ch.noeuds, [0, 3, 2]);
    assert_eq!(ch.arcs, [4, 6]);
    // 4 km de route à 1 chaussée hors agglomération : vitesse par défaut 60 km/h, 240 s.
    assert_eq!(ch.temps_ms, 240_000);
    // À pied, le pont tient : 0 → 1 → 2 (2 km au lieu de 4).
    assert_eq!(r.chemin(pieton, 0, 2).unwrap().noeuds, [0, 1, 2]);
    // L'autoroute est à sens unique : de 1 à 0, le piéton fait le tour par 2 et 3.
    assert_eq!(r.chemin(pieton, 1, 0).unwrap().noeuds, [1, 2, 3, 0]);
    // Le sentier est interdit à toutes les classes : 4 est inaccessible.
    for k in 0..r.classes() {
        assert!(r.chemin(IdItineraire(k as u8), 0, 4).is_none());
    }
    assert!(r.chemin(camion, 0, 99).is_none());
}

#[test]
fn cch_contre_dijkstra_sur_le_graphe_de_brest() {
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/generated/essai-ci/graphe.bin");
    let Ok(octets) = std::fs::read(&f) else {
        eprintln!("pas de graphe de Brest : essai sauté");
        return;
    };
    let g = RoadGraph::decode(&octets).unwrap();
    let c = base();
    let r = Reseau::construire(g.clone(), c.itineraires());
    let n = g.node_count() as u64;
    let mut trouves = 0;
    for (k, classe) in c.itineraires().iter().enumerate() {
        let w = metrique(&g, classe);
        for p in 0..200u64 {
            let (s, t) = ((hash3(1, p, 0) % n) as u32, (hash3(1, p, 1) % n) as u32);
            let attendu = commun::dijkstra(&g, &w, s, t);
            let ch = r.chemin(IdItineraire(k as u8), s, t);
            assert_eq!(ch.as_ref().map(|c| c.temps_ms), attendu, "{} : {s} → {t}", classe.id);
            if let Some(ch) = ch {
                trouves += 1;
                // Le chemin en arcs relie bien les nœuds.
                assert_eq!(ch.arcs.len() + 1, ch.noeuds.len());
                for (a, paire) in ch.arcs.iter().zip(ch.noeuds.windows(2)) {
                    assert_eq!(r.tete(*a), paire[1]);
                }
            }
        }
    }
    eprintln!("Brest : {trouves} chemins sur 800 paires, tous égaux à Dijkstra");
    assert!(trouves > 100);
}

#[test]
fn reseau_en_service_au_tick_fixe() {
    let d = dossier();
    publication(&d, &[&[TileId { ix: 145, iy: 6838 }]]);
    let compresser = |b: &[u8]| compress_to_vec(b, CompressionLevel::Fastest);
    std::fs::write(d.join("graphe.bin"), petit_reseau().encode(compresser).unwrap()).unwrap();
    let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    let mut a = app::app(monde(Some(p), vec![]), 2, false);
    app::avancer_de(&mut a, EN_SERVICE - 1);
    assert!(a.world().resource::<Routes>().0.is_none(), "pas avant le tick de service");
    app::avancer_de(&mut a, 1);
    let routes = a.world().resource::<Routes>().0.clone().expect("en service");
    let camion = classe(&base(), "camion");
    assert_eq!(routes.chemin(camion, 0, 2).unwrap().noeuds, [0, 3, 2]);
}

#[test]
fn sans_publication_pas_de_reseau() {
    let mut a = app::app(base(), 1, false);
    app::avancer_de(&mut a, EN_SERVICE + 1);
    assert!(a.world().resource::<Routes>().0.is_none());
}

/// Le petit réseau, avec une géométrie en ligne droite d'un nœud à l'autre.
fn petit_reseau_dessine() -> RoadGraph {
    let mut g = petit_reseau();
    g.points =
        (0..g.edge_count()).flat_map(|e| [g.u[e], g.v[e]]).map(|n| g.nodes[n as usize].map(|v| v as i32)).collect();
    g.geometry_start = (0..=g.edge_count() as u32).map(|e| 2 * e).collect();
    g
}

#[test]
fn itineraire_accroche_aux_deux_bouts() {
    use beta1_server::routes::grille::{absolue, depuis_absolue};
    let c = base();
    let r = Reseau::construire(petit_reseau_dessine(), c.itineraires());
    let pieton = classe(&c, "pieton");
    let (a, b) = (depuis_absolue(100.0, 5.0), depuis_absolue(2000.0, -5.0));
    let x = r.accrocher(pieton, a, 50.0).unwrap();
    assert_eq!((x.arete, x.segment), (0, 0));
    assert!((x.abscisse - 100.0).abs() < 1e-6 && (x.distance - 5.0).abs() < 1e-6);
    assert!(r.accrocher(pieton, depuis_absolue(100.0, 60.0), 50.0).is_none());
    let it = r.itineraire(pieton, a, b, 50.0).unwrap().0;
    let xs: Vec<[f64; 2]> = it.iter().map(|p| absolue(p.pos)).collect();
    assert!((xs[0][0] - 100.0).abs() < 0.01 && xs[0][1].abs() < 0.01, "{xs:?}");
    let fin = xs.last().unwrap();
    assert!((fin[0] - 2000.0).abs() < 0.01 && fin[1].abs() < 0.01, "{xs:?}");
    // À pied, par le pont (0 → 1 → 2), toujours vers l'est.
    assert!(xs.iter().any(|p| (p[0] - 1000.0).abs() < 0.01));
    assert!(xs.windows(2).all(|w| w[1][0] >= w[0][0]));
    // 8 km/h sur toute la route.
    assert!(it.iter().all(|p| (p.vitesse - 8.0 / 3.6).abs() < 0.01), "{it:?}");
    // Autoroute, puis route revêtue ; empierrée, celle-ci ne l'est plus : la pluie y fait de la boue (A-11).
    assert!(it.iter().all(|p| p.revetue), "{it:?}");
    let mut g = petit_reseau_dessine();
    g.attrs[1].nature = 5;
    let it = Reseau::construire(g, c.itineraires()).itineraire(pieton, a, b, 50.0).unwrap().0;
    let revetus: Vec<bool> = it.iter().map(|p| p.revetue).collect();
    assert!(revetus[0] && !revetus[revetus.len() - 1], "{it:?}");
    // Le long d'une même arête, à rebours.
    let it = r.itineraire(pieton, depuis_absolue(1900.0, 0.0), depuis_absolue(1200.0, 0.0), 50.0).unwrap().0;
    let xs: Vec<f64> = it.iter().map(|p| absolue(p.pos)[0]).collect();
    assert!((xs[0] - 1900.0).abs() < 0.01 && (xs.last().unwrap() - 1200.0).abs() < 0.01, "{xs:?}");
}

/// Une route à l'ouest d'un fleuve, une autre à l'est, et vingt kilomètres au nord la seule traversée : un pont du génie
/// les relie, et l'itinéraire le prend (A-07, A-08).
#[test]
fn un_pont_du_genie_raccourcit_un_long_itineraire() {
    use beta1_common::geo::Pos;
    use beta1_server::routes::grille::{Grille, absolue};
    use beta1_server::routes::itineraire::{Demande, calculer};
    use beta1_server::tiles::terrain::Terrain;
    let t = TileId { ix: 146, iy: 6837 };
    let au = |x: f32, y: f32| Pos { tile: t, local: [0.0, 0.0] }.offset([x, y]);
    let noeuds = [au(-3500.0, 0.0), au(-50.0, 0.0), au(100.0, 0.0), au(3500.0, 0.0), au(0.0, 20_000.0)];
    let aretes: [(u32, u32, u32); 4] = [(0, 1, 3_450_000), (2, 3, 3_400_000), (0, 4, 20_304_000), (4, 3, 20_304_000)];
    let mut g = RoadGraph {
        nodes: noeuds.iter().map(|&p| absolue(p).map(|v| (v * 16.0) as _)).collect(),
        u: aretes.iter().map(|a| a.0).collect(),
        v: aretes.iter().map(|a| a.1).collect(),
        length_mm: aretes.iter().map(|a| a.2).collect(),
        ids: (1..=4).collect(),
        first_rank: vec![0; 4],
        attrs: vec![RoadAttr { nature: 2, importance: 3, ..Default::default() }; 4],
        structure_of: vec![None; 4],
        structures: vec![],
        geometry_start: (0..=4).map(|e| 2 * e).collect(),
        points: vec![],
        order: vec![0, 3, 4, 1, 2],
    };
    g.points =
        (0..g.edge_count()).flat_map(|e| [g.u[e], g.v[e]]).map(|n| g.nodes[n as usize].map(|v| v as i32)).collect();
    let c = base();
    let mut terrain = Terrain::decoder(t, &commun::tile_fleuve(t, 20), None, None, None).unwrap();
    terrain.garder_les_gues(c.eaux().unwrap().gue);
    // Celle du but aussi : on ne va qu'où l'on sait se poser.
    let la_bas = au(3400.0, 5.0);
    let plaine = Terrain::decoder(la_bas.tile, &commun::tile_fleuve(la_bas.tile, 0), None, None, None).unwrap();
    let mut d = Demande {
        grille: Grille::new([(t, Arc::new(terrain)), (la_bas.tile, Arc::new(plaine))].into()),
        reseau: Some(Arc::new(Reseau::construire(g, c.itineraires()))),
        ponts: Arc::default(),
        classe: classe(&c, "camion"),
        vitesse: 7.0,
        vitesse_route: 20.0,
        depart: au(-3400.0, 5.0),
        but: la_bas,
    };
    let longueur = |d: &Demande| {
        let i = calculer(d).unwrap();
        let mut de = d.depart;
        let total: f32 = i.pas.iter().map(|p| std::mem::replace(&mut de, p.pos).distance(p.pos)).sum();
        (total, i.arcs.len())
    };
    let (detour, arcs) = longueur(&d);
    assert!((40_500.0..41_500.0).contains(&detour) && arcs == 4, "{detour} m, {arcs} arcs");
    d.ponts = Arc::new(vec![[au(-4.0, 0.0), au(44.0, 0.0)]]);
    let (court, arcs) = longueur(&d);
    assert!((6_800.0..7_000.0).contains(&court) && arcs == 2, "{court} m, {arcs} arcs");
}

#[test]
fn bout_sur_un_morceau_isole_reaccroche_au_reseau() {
    use beta1_server::routes::grille::{absolue, depuis_absolue};
    // Le petit réseau, plus une piste isolée de 20 m (nœuds 5 et 6) à 20 m au nord
    // de la route 0 → 1 (un parking, un chemin coupé du reste).
    let mut g = petit_reseau();
    g.nodes.extend([[90 * 16, 20 * 16], [110 * 16, 20 * 16]]);
    g.u.push(5);
    g.v.push(6);
    g.length_mm.push(20_000);
    g.ids.push(6);
    g.first_rank.push(0);
    g.attrs.push(RoadAttr { nature: 2, importance: 5, ..Default::default() });
    g.structure_of.push(None);
    g.order = vec![2, 0, 4, 1, 3, 5, 6];
    g.points =
        (0..g.edge_count()).flat_map(|e| [g.u[e], g.v[e]]).map(|n| g.nodes[n as usize].map(|v| v as i32)).collect();
    g.geometry_start = (0..=g.edge_count() as u32).map(|e| 2 * e).collect();
    let c = base();
    let r = Reseau::construire(g, c.itineraires());
    let pieton = classe(&c, "pieton");
    // Le départ est plus près de la piste (5 m) que de la route (15 m).
    let (a, b) = (depuis_absolue(100.0, 15.0), depuis_absolue(2000.0, -5.0));
    assert_eq!(r.accrocher(pieton, a, 50.0).map(|x| x.arete), Some(5));
    // L'itinéraire part pourtant de la route : la piste ne mène nulle part.
    let it = r.itineraire(pieton, a, b, 50.0).expect("itinéraire par la route").0;
    let debut = absolue(it[0].pos);
    assert!((debut[0] - 100.0).abs() < 0.01 && debut[1].abs() < 0.01, "{debut:?}");
}

/// Une boucle qu'un pont trop faible sépare du réseau : un char n'y accroche ni son départ ni son but (A-07). Le pont détruit,
/// personne ne le fait plus.
#[test]
fn hors_des_enclaves_de_sa_classe() {
    use beta1_server::routes::grille::{absolue, depuis_absolue};
    // La grande route 0 → 1, à 60 m au nord une rue 2 → 3, et entre elles un pont de 26 t.
    let noeuds = [[0, 0], [4000, 0], [1000, 60], [1200, 60], [1000, 0]];
    let aretes = [(0, 4, 1000), (4, 1, 3000), (4, 2, 60), (2, 3, 200)];
    let m = aretes.len();
    let mut g = RoadGraph {
        nodes: noeuds.iter().map(|n| n.map(|v| v * 16)).collect(),
        u: aretes.iter().map(|a| a.0).collect(),
        v: aretes.iter().map(|a| a.1).collect(),
        length_mm: aretes.iter().map(|a| a.2 * 1000).collect(),
        ids: (1..=m as u64).collect(),
        first_rank: vec![0; m],
        attrs: vec![RoadAttr { nature: 2, importance: 3, ..Default::default() }; m],
        structure_of: vec![None, None, Some(0), None],
        structures: vec![Structure { bridge: Some(77), load_t: 26, width_dm: 0 }],
        geometry_start: (0..=m as u32).map(|e| 2 * e).collect(),
        points: vec![],
        order: vec![0, 1, 3, 2, 4],
    };
    g.points =
        (0..g.edge_count()).flat_map(|e| [g.u[e], g.v[e]]).map(|n| g.nodes[n as usize].map(|v| v as i32)).collect();
    let c = base();
    let mut r = Reseau::construire(g, c.itineraires());
    let (pieton, char) = (classe(&c, "pieton"), classe(&c, "char"));
    let (rue, loin) = (depuis_absolue(1100.0, 55.0), depuis_absolue(3900.0, 0.0));
    let bouts = |r: &Reseau, c, de, vers, rayon| {
        let it = r.itineraire(c, de, vers, rayon)?.0;
        let y = |k: usize| absolue(it[k].pos)[1].round();
        Some((y(0), y(it.len() - 1)))
    };
    // Tous deux sont au plus près de la rue ; seul le piéton la prend.
    assert_eq!(r.accrocher(char, rue, 100.0).map(|x| x.arete), Some(3));
    assert_eq!(bouts(&r, pieton, rue, loin, 100.0), Some((60.0, 0.0)));
    assert_eq!(bouts(&r, char, rue, loin, 100.0), Some((0.0, 0.0)), "départ sur la grande route");
    assert_eq!(bouts(&r, char, loin, rue, 100.0), Some((0.0, 0.0)), "but sur la grande route");
    // D'un bout à l'autre de l'enclave, il y reste.
    assert_eq!(bouts(&r, char, rue, depuis_absolue(1190.0, 60.0), 100.0), Some((60.0, 60.0)));
    // Aucune autre route à portée.
    assert_eq!(bouts(&r, char, rue, loin, 40.0), None);
    let tous = (1u64 << c.itineraires().len()) - 1;
    r.couper(&[(2, tous)]);
    assert_eq!(bouts(&r, pieton, rue, loin, 100.0), Some((0.0, 0.0)));
}

#[test]
fn itineraires_sur_le_graphe_de_brest() {
    use beta1_server::routes::grille::{absolue, depuis_absolue};
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/generated/essai-ci/graphe.bin");
    let Ok(octets) = std::fs::read(&f) else {
        eprintln!("pas de graphe de Brest : essai sauté");
        return;
    };
    let g = RoadGraph::decode(&octets).unwrap();
    let c = base();
    let r = Reseau::construire(g.clone(), c.itineraires());
    let pieton = classe(&c, "pieton");
    let n = g.node_count() as u64;
    let (mut trouves, debut) = (0, std::time::Instant::now());
    for p in 0..100u64 {
        // Deux nœuds au hasard, décalés de 30 m : positions hors du réseau.
        let noeud = |k: u64| g.nodes[(hash3(2, p, k) % n) as usize];
        let (na, nb) = (noeud(0), noeud(1));
        let a = depuis_absolue(na[0] as f64 / 16.0 + 30.0, na[1] as f64 / 16.0);
        let b = depuis_absolue(nb[0] as f64 / 16.0, nb[1] as f64 / 16.0 - 30.0);
        let Some((it, _)) = r.itineraire(pieton, a, b, 800.0) else { continue };
        trouves += 1;
        assert!(it.first().unwrap().pos.distance(a) <= 800.0 && it.last().unwrap().pos.distance(b) <= 800.0);
        // Jamais plus court qu'à vol d'oiseau entre ses extrémités, et sans saut.
        let longueur: f32 = it.windows(2).map(|w| w[0].pos.distance(w[1].pos)).sum();
        assert!(longueur + 0.1 >= it[0].pos.distance(it.last().unwrap().pos));
        for w in it.windows(2) {
            let (x, y) = (absolue(w[0].pos), absolue(w[1].pos));
            assert!((x[0] - y[0]).hypot(x[1] - y[1]) < 5000.0, "saut de {x:?} à {y:?}");
        }
    }
    let ms = debut.elapsed().as_secs_f64() * 10.0;
    eprintln!("Brest : {trouves} itinéraires à pied sur 100 paires, {ms:.2} ms chacun");
    assert!(trouves > 50);
}

/// `cch.bin` (comme la chaîne l'écrit) : mêmes chemins que la structure construite ;
/// celui d'un autre graphe est refusé, et la structure construite.
#[test]
fn structure_lue_de_cch_bin() {
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/generated/essai-ci/graphe.bin");
    let g = match std::fs::read(&f) {
        Ok(octets) => RoadGraph::decode(&octets).unwrap(),
        Err(_) => petit_reseau(),
    };
    let ecrire = |g: &RoadGraph, nom: &str| {
        let (debut, tete, _) = g.csr();
        let csr = cch::graph::Graph { first_out: debut, head: tete, weight: vec![1; 2 * g.edge_count()] };
        let p = dossier().join(nom);
        cch::Cch::build(&csr, &g.order).save_struct(&p).unwrap();
        p
    };
    let c = base();
    let construit = Reseau::construire(g.clone(), c.itineraires());
    let (lu, refus) = Reseau::charger(g.clone(), c.itineraires(), Some(&ecrire(&g, "cch.bin")));
    assert_eq!(refus, None);
    let n = g.node_count() as u64;
    for k in 0..c.itineraires().len() {
        for p in 0..200u64 {
            let (s, t) = ((hash3(2, p, 0) % n) as u32, (hash3(2, p, 1) % n) as u32);
            let classe = IdItineraire(k as u8);
            assert_eq!(lu.chemin(classe, s, t), construit.chemin(classe, s, t), "{s} → {t}");
        }
    }
    // Structure d'un autre graphe : refusée.
    let mut autre = petit_reseau();
    autre.order.reverse();
    let (_, refus) = Reseau::charger(g, c.itineraires(), Some(&ecrire(&autre, "autre.bin")));
    assert!(refus.is_some());
}
