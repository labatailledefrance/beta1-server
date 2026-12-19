//! Instantanés du monde : écrits à leur tick, relus à l'identique, refusés d'un autre monde.

mod commun;

use beta1_common::geo::TileId;
use beta1_server::app;
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::sauvegarde::{self, SauvegardePlugin, decoder, encoder, entete_du_monde, instantanes, photographier};
use beta1_server::tiles::Donnees;

const T: TileId = TileId { ix: 145, iy: 6838 };

#[test]
fn instantanes_ecrits_relus_et_tries() {
    let d = commun::dossier();
    let p = commun::ouvrir(&[&[T]]);
    let m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    a.add_plugins(SauvegardePlugin { dossier: Some(d.clone()), periode: 50, gardes: sauvegarde::GARDES });
    app::verifier(&mut a).unwrap();
    // Deux instantanés aux ticks 50 et 100 ; on garde le hash d'état de chacun.
    app::avancer_de(&mut a, 50);
    let h50 = a.world().resource::<StateHash>().0;
    app::avancer_de(&mut a, 50);
    let h100 = a.world().resource::<StateHash>().0;
    let attendre = |n: usize| {
        let debut = std::time::Instant::now();
        while instantanes(&d).len() < n {
            assert!(debut.elapsed().as_secs() < 20, "instantanés pas écrits");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    attendre(2);
    let liste = instantanes(&d);
    assert!(liste[0].ends_with(sauvegarde::nom(100)), "{liste:?}");
    let attendu = entete_du_monde(a.world().resource::<Catalogue>(), a.world().resource::<Donnees>());
    let (e, etat) = decoder(&std::fs::read(&liste[0]).unwrap()).unwrap();
    assert_eq!((e.tick, e.hash), (100, h100));
    assert_eq!(e.reprendre_dans(&attendu), Ok(()));
    assert!(!etat.unites.is_empty(), "le groupe du scénario est dans l'instantané");
    assert!(etat.tiles.iter().any(|t| !t.zombies.is_empty()), "et les zombies des tiles actives");
    // Relu puis réécrit : mêmes octets.
    assert_eq!(encoder(&e, &etat), std::fs::read(&liste[0]).unwrap());
    let (e50, _) = decoder(&std::fs::read(&liste[1]).unwrap()).unwrap();
    assert_eq!(e50.hash, h50);
    // Au-delà de GARDES, les plus anciens disparaissent.
    app::avancer_de(&mut a, 50 * sauvegarde::GARDES as u64);
    let debut = std::time::Instant::now();
    let dernier = sauvegarde::nom(100 + 50 * sauvegarde::GARDES as u64);
    while !(instantanes(&d)[0].ends_with(&dernier) && instantanes(&d).len() == sauvegarde::GARDES) {
        assert!(debut.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(instantanes(&d).len(), sauvegarde::GARDES);

    // Un autre catalogue, d'autres tiles, un autre serveur : refusés, avec la raison.
    let autre = sauvegarde::Entete { catalogue: [7; 32], ..attendu.clone() };
    assert!(e.reprendre_dans(&autre).unwrap_err().starts_with("catalogue"));
    let autre = sauvegarde::Entete { publication: "x".into(), ..attendu.clone() };
    assert!(e.reprendre_dans(&autre).unwrap_err().starts_with("tiles"));
    let autre = sauvegarde::Entete { serveur: "0.0.0".into(), ..attendu.clone() };
    assert!(e.reprendre_dans(&autre).unwrap_err().starts_with("serveur"));
    // Au banc d'essai, un autre serveur passe ; un autre catalogue, non.
    assert_eq!(e.reprendre_au_banc(&autre), Ok(()));
    let autre = sauvegarde::Entete { catalogue: [7; 32], ..autre };
    assert!(e.reprendre_au_banc(&autre).unwrap_err().starts_with("catalogue"));
    assert!(sauvegarde::pour_le_banc(&instantanes(&d)[0], &attendu).is_ok());
    // Fichier abîmé : refusé.
    let mut o = std::fs::read(&instantanes(&d)[0]).unwrap();
    let n = o.len();
    o[n - 1] ^= 1;
    assert_eq!(decoder(&o).err().as_deref(), Some("somme du contenu fausse"));
    assert!(decoder(&o[..n - 1]).is_err());
}

/// Après une mise à jour, les instantanés d'un monde précédent plus avancé (ticks plus hauts)
/// ne passent pas devant le monde en cours : ils sont supprimés au premier instantané, le
/// monde en cours est gardé et repris ; le plus récent d'un monde fini est archivé.
#[test]
fn rotation_par_monde() {
    let d = commun::dossier();
    let p = commun::ouvrir(&[&[T]]);
    let m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    app::verifier(&mut a).unwrap();
    app::avancer_de(&mut a, 10);
    let etat = photographier(a.world_mut()).unwrap();
    let attendu = entete_du_monde(a.world().resource::<Catalogue>(), a.world().resource::<Donnees>());
    assert!(attendu.serveur.contains('+'), "empreinte de l'exécutable : {}", attendu.serveur);
    let ecrire = |e: &sauvegarde::Entete| sauvegarde::ecrire(&d, e, &encoder(e, &etat), sauvegarde::GARDES).unwrap();
    let ticks =
        || -> Vec<u64> { instantanes(&d).iter().map(|f| sauvegarde::entete_du_fichier(f).unwrap().tick).collect() };

    // Monde précédent : un autre serveur, plus avancé ; et un fichier illisible.
    let ancien = sauvegarde::Entete { serveur: "0.1.0+ancien".into(), ..attendu.clone() };
    for tick in [2_188_000, 2_194_000, 2_200_000] {
        ecrire(&sauvegarde::Entete { tick, ..ancien.clone() });
    }
    std::fs::write(d.join(sauvegarde::nom(3_000_000)), b"abime").unwrap();
    assert_eq!(instantanes(&d).len(), 4);
    let (reprise, ecartes) = sauvegarde::le_plus_recent(&d, &attendu);
    assert!(reprise.is_none() && ecartes.len() == 4, "{ecartes:?}");

    // Premier instantané du monde en cours : seul gardé, et repris ; le plus récent du monde
    // précédent est archivé (H-07), jamais repris ; le fichier illisible disparaît.
    ecrire(&sauvegarde::Entete { tick: 6_000, ..attendu.clone() });
    assert_eq!(ticks(), [6_000]);
    let archives: Vec<_> =
        std::fs::read_dir(d.join(sauvegarde::ARCHIVES)).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(archives.len(), 1, "{archives:?}");
    let archive = sauvegarde::entete_du_fichier(&archives[0]).unwrap();
    assert_eq!((archive.tick, archive.serveur.as_str()), (2_200_000, "0.1.0+ancien"));
    let (reprise, _) = sauvegarde::le_plus_recent(&d, &attendu);
    assert_eq!(reprise.unwrap().entete.tick, 6_000);

    // Puis la rotation habituelle : les GARDES plus récents du monde.
    for tick in [12_000, 18_000, 24_000] {
        ecrire(&sauvegarde::Entete { tick, ..attendu.clone() });
    }
    assert_eq!(ticks(), [24_000, 18_000, 12_000]);
    assert_eq!(std::fs::read_dir(d.join(sauvegarde::ARCHIVES)).unwrap().count(), 1, "rien de plus archivé");
}

/// Une mise à jour qui change le format des instantanés finit un monde aussi : son dernier est
/// archivé, pas supprimé (H-07).
#[test]
fn un_autre_format_est_archive() {
    let d = commun::dossier();
    let p = commun::ouvrir(&[&[T]]);
    let mut a = app::app(app::Monde::new(commun::brest(), Some(p), "officiel").unwrap(), 2, false);
    app::avancer_de(&mut a, 10);
    let etat = photographier(a.world_mut()).unwrap();
    let e = entete_du_monde(a.world().resource::<Catalogue>(), a.world().resource::<Donnees>());
    // Trois instantanés du format précédent, dont l'en-tête ne se lit plus.
    let avant = sauvegarde::FORMAT - 1;
    for tick in [3_048_000, 3_054_000, 3_060_000] {
        let mut b = encoder(&sauvegarde::Entete { tick, ..e.clone() }, &etat);
        b[8..12].copy_from_slice(&avant.to_le_bytes());
        std::fs::write(d.join(sauvegarde::nom(tick)), &b).unwrap();
        assert!(sauvegarde::entete_du_fichier(&d.join(sauvegarde::nom(tick))).is_err());
    }
    let nouveau = sauvegarde::Entete { tick: 6_000, ..e };
    sauvegarde::ecrire(&d, &nouveau, &encoder(&nouveau, &etat), sauvegarde::GARDES).unwrap();
    assert_eq!(instantanes(&d).len(), 1);
    let archives: Vec<String> = std::fs::read_dir(d.join(sauvegarde::ARCHIVES))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    assert_eq!(archives, [format!("monde-0000000003060000-format{avant}.lbdf")]);
}

/// Un monde repris de son instantané continue comme s'il ne s'était pas arrêté : même hash
/// d'état, tick après tick, que le monde continué (ordre de marche en cours compris).
#[test]
fn reprise_exacte() {
    use beta1_common::protocol::Consigne;
    use beta1_server::sauvegarde::reprise::Reprise;
    use beta1_server::unites::{OrdreJoueur, Unite};

    let d = commun::dossier();
    let p = commun::ouvrir(&[&[T]]);
    let periode = 100;
    let m = app::Monde::new(commun::brest(), Some(p.clone()), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    a.add_plugins(SauvegardePlugin { dossier: Some(d.clone()), periode, gardes: sauvegarde::GARDES });
    app::verifier(&mut a).unwrap();
    app::avancer_de(&mut a, 90);
    // Ordre au tick 91 : l'itinéraire est encore en calcul au tick de l'instantané (repris à 121).
    let mut q = a.world_mut().query::<(&Unite, &beta1_server::unites::Mobile)>();
    let (unites, depart): (Vec<u32>, _) = {
        let v: Vec<_> = q.iter(a.world()).map(|(u, m)| (u.numero, m.pos)).collect();
        (v.iter().map(|x| x.0).collect(), v[0].1)
    };
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites,
        consigne: Consigne::Rejoindre { but: depart.offset([40.0, 0.0]) },
    });
    app::avancer_de(&mut a, periode - 90);
    let en_calcul = a.world().resource::<beta1_server::unites::Planifications>().en_cours();
    assert!(!en_calcul.is_empty(), "des itinéraires en calcul au tick de l'instantané");
    let debut = std::time::Instant::now();
    while instantanes(&d).is_empty() {
        assert!(debut.elapsed().as_secs() < 20, "instantané pas écrit");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (entete, etat) = decoder(&std::fs::read(&instantanes(&d)[0]).unwrap()).unwrap();
    assert_eq!(entete.tick, periode);
    // Reprise dans une autre App, du même catalogue et des mêmes tiles.
    let mut m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    m.reprise = Some(std::sync::Arc::new(Reprise { entete, etat }));
    let mut b = app::app(m, 2, false);
    app::verifier(&mut b).unwrap();
    let hash = |x: &bevy::prelude::App| x.world().resource::<StateHash>().0;
    let tick = |x: &bevy::prelude::App| x.world().resource::<beta1_server::app::Tick>().0;
    assert_eq!((tick(&b), hash(&b)), (tick(&a), hash(&a)), "même point de départ");
    for k in 1..=400 {
        app::avancer_de(&mut a, 1);
        app::avancer_de(&mut b, 1);
        if hash(&b) != hash(&a) {
            let (x, y) = (photographier(a.world_mut()).unwrap(), photographier(b.world_mut()).unwrap());
            let differe = [
                ("tiles", x.tiles != y.tiles),
                ("stocks", x.stocks != y.stocks),
                ("unités", x.unites != y.unites),
                ("aéronefs", x.aeronefs != y.aeronefs),
                ("dépôts", x.depots != y.depots),
                ("constructions", x.constructions != y.constructions),
                ("bombes", x.bombes != y.bombes),
                ("feux", x.incendies != y.incendies),
                ("corps", x.corps != y.corps),
                ("bruits", x.bruits != y.bruits),
                ("compteurs", x.compteurs != y.compteurs),
            ];
            let premiere = x
                .tiles
                .iter()
                .zip(&y.tiles)
                .flat_map(|(p, q)| p.zombies.iter().zip(&q.zombies))
                .filter(|(p, q)| p != q)
                .take(2)
                .collect::<Vec<_>>();
            panic!("écart au tick {} ({k} après la reprise) : {differe:?}\n{premiere:#?}", tick(&a));
        }
    }
}

/// Vraies tiles de Brest, un zombie par habitant, groupe armé : reprise exacte en plein combat.
#[test]
fn reprise_exacte_en_combat_a_brest() {
    use beta1_server::sauvegarde::reprise::Reprise;
    use std::path::Path;
    use std::sync::Arc;

    let sortie = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/generated/essai-ci/sortie");
    if !sortie.join("paquets").is_dir() {
        eprintln!("pas de tiles de Brest : essai sauté");
        return;
    }
    let pub_ = commun::dossier();
    std::fs::create_dir_all(pub_.join("departements")).unwrap();
    std::os::unix::fs::symlink(sortie.canonicalize().unwrap(), pub_.join("departements/D029")).unwrap();
    commun::ecrire_index(&pub_, commun::index_des_paquets(&sortie.join("paquets")));
    std::fs::write(pub_.join("COMPLET"), "").unwrap();
    let p = Arc::new(beta1_server::tiles::Publication::ouvrir(&pub_, 4).unwrap());
    let d = commun::dossier();
    let periode = 400;
    let m = app::Monde::new(commun::brest(), Some(p.clone()), "officiel").unwrap();
    let mut a = app::app(m, 8, false);
    a.add_plugins(SauvegardePlugin { dossier: Some(d.clone()), periode, gardes: sauvegarde::GARDES });
    app::verifier(&mut a).unwrap();
    app::avancer_de(&mut a, periode);
    let debut = std::time::Instant::now();
    while instantanes(&d).is_empty() {
        assert!(debut.elapsed().as_secs() < 30, "instantané pas écrit");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let octets = std::fs::read(&instantanes(&d)[0]).unwrap();
    let (entete, etat) = decoder(&octets).unwrap();
    let zombies: usize = etat.tiles.iter().map(|t| t.zombies.len()).sum();
    let chasse =
        etat.tiles.iter().flat_map(|t| &t.zombies).filter(|z| z.etat != beta1_server::zombies::Etat::Errance).count();
    eprintln!(
        "Brest : instantané de {} ko, {zombies} zombies ({chasse} en chasse), {} unités",
        octets.len() / 1000,
        etat.unites.len()
    );
    let mut m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    m.reprise = Some(Arc::new(Reprise { entete, etat }));
    let mut b = app::app(m, 8, false);
    app::verifier(&mut b).unwrap();
    let hash = |x: &bevy::prelude::App| x.world().resource::<StateHash>().0;
    for k in 1..=600 {
        app::avancer_de(&mut a, 1);
        app::avancer_de(&mut b, 1);
        assert_eq!(hash(&b), hash(&a), "écart {k} ticks après la reprise");
    }
}
