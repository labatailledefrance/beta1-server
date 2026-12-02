//! Instantanés du monde : écrits à leur tick, relus à l'identique, refusés d'un autre monde.

mod commun;

use beta1_common::geo::TileId;
use beta1_server::app;
use beta1_server::catalogue::Catalogue;
use beta1_server::determinisme::StateHash;
use beta1_server::sauvegarde::{self, SauvegardePlugin, decoder, encoder, entete_du_monde, instantanes};
use beta1_server::tiles::Donnees;

const T: TileId = TileId { ix: 145, iy: 6838 };

#[test]
fn instantanes_ecrits_relus_et_tries() {
    let d = commun::dossier();
    let p = commun::ouvrir(&[&[T]]);
    let m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    a.add_plugins(SauvegardePlugin { dossier: Some(d.clone()), periode: 50 });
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
    let autre = sauvegarde::Entete { serveur: "0.0.0".into(), ..attendu };
    assert!(e.reprendre_dans(&autre).unwrap_err().starts_with("serveur"));
    // Fichier abîmé : refusé.
    let mut o = std::fs::read(&instantanes(&d)[0]).unwrap();
    let n = o.len();
    o[n - 1] ^= 1;
    assert_eq!(decoder(&o).err().as_deref(), Some("somme du contenu fausse"));
    assert!(decoder(&o[..n - 1]).is_err());
}
