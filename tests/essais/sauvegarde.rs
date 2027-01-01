//! Instantanés du monde : écrits à leur tick, relus à l'identique, refusés d'un autre monde.

use beta1_common::geo::TileId;
use bevy::app::AppExit;

use crate::commun;
use beta1_server::app;
use beta1_server::arret::{Arret, ArretPlugin};
use beta1_server::etat::relever;
use beta1_server::horaire;
use beta1_server::sauvegarde::{self, SauvegardePlugin, decoder, encoder, entete_du_monde, instantanes};
use beta1_server::unites::Unite;

const T: TileId = TileId { ix: 145, iy: 6838 };
/// Le tour de l'instantané dans sa période.
const TOUR: u64 = horaire::INSTANTANE;

#[test]
fn a_l_arret_un_dernier_instantane() {
    let d = commun::dossier();
    let p = commun::ouvrir(&[&[T]]);
    let m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    let arret = Arret::default();
    // Une période jamais atteinte : le seul instantané est celui de l'arrêt.
    a.add_plugins((
        SauvegardePlugin { dossier: Some(d.clone()), periode: 1_000_000, gardes: sauvegarde::GARDES },
        ArretPlugin(arret.clone()),
    ));
    app::verifier(&mut a).unwrap();
    arret.commencer();
    app::avancer_de(&mut a, 30);
    assert!(a.should_exit().is_none() && instantanes(&d).is_empty());
    arret.demander();
    app::avancer_de(&mut a, 1);
    // Écrit avant que la partie s'arrête : rien à attendre.
    assert_eq!(a.should_exit(), Some(AppExit::Success));
    let liste = instantanes(&d);
    assert_eq!(liste.len(), 1);
    let (e, _) = decoder(&std::fs::read(&liste[0]).unwrap()).unwrap();
    let attendu = entete_du_monde(a.world());
    assert_eq!((e.tick, e.hash, e.affichage), (31, commun::hash(&a), attendu.affichage));
    assert_eq!(e.reprendre_dans(&attendu), Ok(()));
}

#[test]
fn instantanes_ecrits_relus_et_tries() {
    let d = commun::dossier();
    let p = commun::ouvrir(&[&[T]]);
    let m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 2, false);
    a.add_plugins(SauvegardePlugin { dossier: Some(d.clone()), periode: 50, gardes: sauvegarde::GARDES });
    app::verifier(&mut a).unwrap();
    // Deux instantanés, à leur tour après les ticks 50 et 100 ; on garde le hash d'état de chacun.
    app::avancer_de(&mut a, 50 + TOUR);
    let h50 = commun::hash(&a);
    app::avancer_de(&mut a, 50);
    let h100 = commun::hash(&a);
    let attendre = |n: usize| {
        let debut = std::time::Instant::now();
        while instantanes(&d).len() < n {
            assert!(debut.elapsed().as_secs() < 20, "instantanés pas écrits");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    attendre(2);
    let liste = instantanes(&d);
    assert!(liste[0].ends_with(sauvegarde::nom(100 + TOUR)), "{liste:?}");
    let attendu = entete_du_monde(a.world());
    let (e, etat) = decoder(&std::fs::read(&liste[0]).unwrap()).unwrap();
    assert_eq!((e.tick, e.hash), (100 + TOUR, h100));
    assert_eq!(e.reprendre_dans(&attendu), Ok(()));
    let unites: Vec<Unite> = etat.valeur("unites").unwrap();
    assert!(!unites.is_empty(), "le groupe du scénario est dans l'instantané");
    assert!(commun::zombies(&etat).iter().any(|t| !t.is_empty()), "et les zombies des tiles actives");
    // Relu puis réécrit : mêmes octets.
    assert_eq!(encoder(&e, &etat), std::fs::read(&liste[0]).unwrap());
    let (e50, _) = decoder(&std::fs::read(&liste[1]).unwrap()).unwrap();
    assert_eq!(e50.hash, h50);
    // Au-delà de GARDES, les plus anciens disparaissent.
    app::avancer_de(&mut a, 50 * sauvegarde::GARDES as u64);
    let debut = std::time::Instant::now();
    let dernier = sauvegarde::nom(100 + TOUR + 50 * sauvegarde::GARDES as u64);
    while !(instantanes(&d)[0].ends_with(&dernier) && instantanes(&d).len() == sauvegarde::GARDES) {
        assert!(debut.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(instantanes(&d).len(), sauvegarde::GARDES);

    // Un catalogue réglé autrement, mais où chaque numéro désigne le même objet : repris (H-01). D'autres objets, d'autres
    // tiles, un autre scénario, une autre saison : refusés, avec la raison.
    let regle = sauvegarde::Entete { catalogue: [7; 32], ..attendu.clone() };
    assert_eq!(e.reprendre_dans(&regle), Ok(()));
    let vide = sauvegarde::Entete { numerotation: Default::default(), ..regle.clone() };
    assert!(e.reprendre_dans(&vide).unwrap_err().starts_with("catalogue"));
    assert!(vide.reprendre_dans(&attendu).unwrap_err().contains("sans numérotation"));
    // Un autre affichage ou un autre exécutable ne change pas le monde : repris (H-01).
    let autre = sauvegarde::Entete { affichage: [7; 32], serveur: "0.0.0".into(), ..attendu.clone() };
    assert_eq!(e.reprendre_dans(&autre), Ok(()));
    let gardee = sauvegarde::partie_gardee(&d, &autre).unwrap().expect("la partie en cours");
    assert_eq!(gardee.entete.tick, 100 + TOUR + 50 * sauvegarde::GARDES as u64);
    let monde = app::Monde::new(commun::brest(), Some(commun::ouvrir(&[&[T]])), "officiel").unwrap();
    assert_eq!(sauvegarde::reprise::essayer(monde, gardee, 2), Ok(()));
    let autre = sauvegarde::Entete { publication: "x".into(), ..attendu.clone() };
    assert!(e.reprendre_dans(&autre).unwrap_err().starts_with("tiles"));
    let autre = sauvegarde::Entete { scenario: "essai".into(), ..attendu.clone() };
    assert!(e.reprendre_dans(&autre).unwrap_err().starts_with("scénario"));
    assert!(e.reprendre_au_banc(&autre).is_err(), "un autre scénario ne se mesure pas non plus");
    let autre = sauvegarde::Entete { saison: "2".into(), ..attendu.clone() };
    assert!(e.reprendre_dans(&autre).unwrap_err().starts_with("saison"));
    assert!(sauvegarde::partie_gardee(&d, &autre).unwrap_err().contains("saison « "));
    // Au banc d'essai, une autre saison passe ; un catalogue sans ces objets, non.
    assert_eq!(e.reprendre_au_banc(&autre), Ok(()));
    let autre = sauvegarde::Entete { saison: "2".into(), ..vide };
    assert!(e.reprendre_au_banc(&autre).unwrap_err().starts_with("catalogue"));
    assert!(sauvegarde::pour_le_banc(&instantanes(&d)[0], &attendu).is_ok());
    // Fichier abîmé : refusé.
    let mut o = std::fs::read(&instantanes(&d)[0]).unwrap();
    let n = o.len();
    o[n - 1] ^= 1;
    assert_eq!(decoder(&o).err().as_deref(), Some("somme du contenu fausse"));
    assert!(decoder(&o[..n - 1]).is_err());
}

/// Fichiers archivés, par nom.
fn archives(d: &std::path::Path) -> Vec<String> {
    let dossier = std::fs::read_dir(d.join(sauvegarde::ARCHIVES)).into_iter().flatten().flatten();
    let mut noms: Vec<String> = dossier.map(|e| e.file_name().into_string().unwrap()).collect();
    noms.sort();
    noms
}

/// Seuls les plus anciens instantanés de la partie en cours s'effacent ; ceux d'une autre saison, plus avancés ou non, et
/// les fichiers illisibles vont aux archives (H-01, H-07), et ne sont jamais repris.
#[test]
fn rotation_par_monde() {
    let d = commun::dossier();
    let p = commun::ouvrir(&[&[T]]);
    let m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    let mut a = app::app(m, 1, false);
    app::verifier(&mut a).unwrap();
    app::avancer_de(&mut a, 10);
    let etat = relever(a.world_mut());
    let attendu = entete_du_monde(a.world());
    assert!(attendu.serveur.contains('+'), "empreinte de l'exécutable : {}", attendu.serveur);
    let ecrire = |e: &sauvegarde::Entete| sauvegarde::ecrire(&d, e, &encoder(e, &etat), sauvegarde::GARDES).unwrap();
    let ticks =
        || -> Vec<u64> { instantanes(&d).iter().map(|f| sauvegarde::entete_du_fichier(f).unwrap().tick).collect() };

    // Une autre saison, plus avancée : une partie neuve peut commencer à côté.
    let ancien = sauvegarde::Entete { saison: "ancienne".into(), ..attendu.clone() };
    for tick in [2_188_000, 2_194_000, 2_200_000] {
        ecrire(&sauvegarde::Entete { tick, ..ancien.clone() });
    }
    assert_eq!(sauvegarde::verifier_neuve(&d, &attendu), Ok(()));
    // Un fichier illisible : c'est peut-être la partie, elle ne commence plus sans l'administrateur.
    std::fs::write(d.join(sauvegarde::nom(3_000_000)), b"abime").unwrap();
    let (reprise, ecartes) = sauvegarde::le_plus_recent(&d, &attendu);
    assert!(reprise.is_none() && ecartes.len() == 4, "{ecartes:?}");
    assert!(sauvegarde::verifier_neuve(&d, &attendu).unwrap_err().contains("--saison"));

    // Premier instantané du monde en cours : seul gardé, et repris ; tout le reste est archivé, rien n'est effacé.
    ecrire(&sauvegarde::Entete { tick: 6_000, ..attendu.clone() });
    assert_eq!(ticks(), [6_000]);
    let rangees = archives(&d);
    assert_eq!(rangees.len(), 4, "{rangees:?}");
    assert!(rangees[3].contains("illisible"), "{rangees:?}");
    let archive = sauvegarde::entete_du_fichier(&d.join(sauvegarde::ARCHIVES).join(&rangees[2])).unwrap();
    assert_eq!((archive.tick, archive.saison.as_str()), (2_200_000, "ancienne"));
    let (reprise, _) = sauvegarde::le_plus_recent(&d, &attendu);
    assert_eq!(reprise.unwrap().entete.tick, 6_000);

    // Puis la rotation habituelle : les GARDES plus récents du monde.
    for tick in [12_000, 18_000, 24_000] {
        ecrire(&sauvegarde::Entete { tick, ..attendu.clone() });
    }
    assert_eq!(ticks(), [24_000, 18_000, 12_000]);
    assert_eq!(archives(&d).len(), 4, "rien de plus archivé");

    // Une mise à jour règle le catalogue autrement : la partie continue, et ses instantanés d'avant vont aux archives
    // quand leur tour de partir vient.
    let regle = sauvegarde::Entete { catalogue: [7; 32], ..attendu.clone() };
    assert_eq!(sauvegarde::le_plus_recent(&d, &regle).0.unwrap().entete.tick, 24_000);
    ecrire(&sauvegarde::Entete { tick: 30_000, ..regle.clone() });
    assert_eq!((ticks(), archives(&d).len()), (vec![30_000, 24_000, 18_000], 5));

    // La partie remonte à un instantané plus ancien : les plus avancés ne passent pas devant elle, et restent aux archives.
    ecrire(&sauvegarde::Entete { tick: 20_000, ..regle.clone() });
    assert_eq!((ticks(), archives(&d).len()), (vec![20_000, 18_000], 7));

    // L'administrateur ouvre une saison (H-07) : partie neuve, la précédente aux archives.
    let nouvelle = sauvegarde::Entete { saison: "2".into(), ..regle };
    assert!(sauvegarde::le_plus_recent(&d, &nouvelle).0.is_none());
    ecrire(&sauvegarde::Entete { tick: 6_000, ..nouvelle.clone() });
    assert_eq!((ticks(), archives(&d).len()), (vec![6_000], 9));
    assert_eq!(sauvegarde::le_plus_recent(&d, &nouvelle).0.unwrap().entete.saison, "2");
}

/// Un instantané d'un format plus ancien se reprend après ses migrations (H-01) ; d'un format trop ancien ou à venir, il est
/// refusé, aucune partie ne commence par-dessus, et il va aux archives.
#[test]
fn les_autres_formats() {
    use beta1_server::sauvegarde::{FORMAT, migrations::PREMIER};
    let d = commun::dossier();
    let p = commun::ouvrir(&[&[T]]);
    let mut a = app::app(app::Monde::new(commun::brest(), Some(p), "officiel").unwrap(), 1, false);
    app::avancer_de(&mut a, 10);
    let etat = relever(a.world_mut());
    let attendu = entete_du_monde(a.world());
    let au_format = |format: u32, tick: u64| {
        let e = sauvegarde::Entete { tick, ..attendu.clone() };
        let mut b = encoder(&e, &etat);
        b[8..12].copy_from_slice(&format.to_le_bytes());
        // Avant le format 100, l'en-tête n'avait pas de numérotation.
        let (mut avant, mut numeros) = (beta1_common::codec::Writer::default(), beta1_common::codec::Writer::default());
        e.ecrire(&mut avant);
        e.numerotation.ecrire(&mut numeros);
        if format < 100 {
            b.drain(12 + avant.buf.len()..12 + avant.buf.len() + numeros.buf.len());
        }
        b
    };
    let (e, migre) = decoder(&au_format(PREMIER, 3_048_000)).unwrap();
    assert_eq!((e.tick, e.numerotation.est_vide(), migre.differences(&etat)), (3_048_000, true, vec![]));
    assert_eq!(e.reprendre_dans(&attendu), Ok(()));

    for format in [PREMIER - 1, FORMAT + 1] {
        assert!(decoder(&au_format(format, 1)).unwrap_err().starts_with(&format!("format {format}")));
        std::fs::write(d.join(sauvegarde::nom(3_000_000 + u64::from(format))), au_format(format, 1)).unwrap();
        assert!(sauvegarde::verifier_neuve(&d, &attendu).unwrap_err().contains(&format!("format {format}")));
    }
    let nouveau = sauvegarde::Entete { tick: 6_000, ..attendu.clone() };
    sauvegarde::ecrire(&d, &nouveau, &encoder(&nouveau, &etat), sauvegarde::GARDES).unwrap();
    assert_eq!(instantanes(&d).len(), 1);
    let noms = [PREMIER - 1, FORMAT + 1].map(|f| format!("monde-{:016}-format{f}.lbdf", 3_000_000 + u64::from(f)));
    assert_eq!(archives(&d), noms);
}

/// La partie officielle au format 99 n'avait pas de numérotation : celle du mod `base` doit être encore la sienne.
#[test]
fn numerotation_du_format_99() {
    use beta1_server::sauvegarde::migrations::NUMEROTATION_99;
    let mods = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mods");
    let base = beta1_server::catalogue::charger(&mods, &["base".to_owned()]).unwrap();
    let n = base.numerotation.empreinte();
    assert_eq!(n, NUMEROTATION_99, "{n:#018x}");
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
    let mut a = app::app(m, 1, false);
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
    app::avancer_de(&mut a, periode + TOUR - 90);
    let en_calcul = a.world().resource::<beta1_server::unites::Planifications>().en_cours();
    assert!(!en_calcul.is_empty(), "des itinéraires en calcul au tick de l'instantané");
    let debut = std::time::Instant::now();
    while instantanes(&d).is_empty() {
        assert!(debut.elapsed().as_secs() < 20, "instantané pas écrit");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (entete, etat) = decoder(&std::fs::read(&instantanes(&d)[0]).unwrap()).unwrap();
    assert_eq!(entete.tick, periode + TOUR);
    // Reprise dans une autre App, du même catalogue et des mêmes tiles.
    let mut m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    m.reprise = Some(std::sync::Arc::new(Reprise { entete, etat }));
    let mut b = app::app(m, 2, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 400);
}

/// Vraies tiles de Brest, un zombie par habitant, groupe armé : reprise exacte en plein combat.
#[test]
fn reprise_exacte_en_combat_a_brest() {
    use beta1_server::sauvegarde::reprise::Reprise;
    use std::sync::Arc;

    let Some(p) = commun::publication_de_brest() else { return };
    let d = commun::dossier();
    let periode = 400;
    let m = app::Monde::new(commun::brest(), Some(p.clone()), "officiel").unwrap();
    let mut a = app::app(m, 1, false);
    a.add_plugins(SauvegardePlugin { dossier: Some(d.clone()), periode, gardes: sauvegarde::GARDES });
    app::verifier(&mut a).unwrap();
    app::avancer_de(&mut a, periode + TOUR);
    let debut = std::time::Instant::now();
    while instantanes(&d).is_empty() {
        assert!(debut.elapsed().as_secs() < 30, "instantané pas écrit");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let octets = std::fs::read(&instantanes(&d)[0]).unwrap();
    let (entete, etat) = decoder(&octets).unwrap();
    let zombies: Vec<_> = commun::zombies(&etat).into_iter().flatten().collect();
    let chasse = zombies.iter().filter(|z| z.etat != beta1_server::zombies::Etat::Errance).count();
    eprintln!(
        "Brest : instantané de {} ko, {} zombies ({chasse} en chasse), {} unités",
        octets.len() / 1000,
        zombies.len(),
        etat.valeur::<Vec<Unite>>("unites").unwrap().len()
    );
    let mut m = app::Monde::new(commun::brest(), Some(p), "officiel").unwrap();
    m.reprise = Some(Arc::new(Reprise { entete, etat }));
    let mut b = app::app(m, 8, false);
    app::verifier(&mut b).unwrap();
    commun::avancer_ensemble(&mut a, &mut b, 600);
}
