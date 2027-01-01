//! Santé, moral et usure (A-16 à A-18) : provisions de l'inventaire (D-05) complétées au dépôt et
//! alerte sans dépôt, blessé grave opéré à l'hôpital de campagne ou mort sans lui, pansement par
//! l'infirmier, véhicule sanitaire, amputation, blessé psychique, débandade, perte du chef, deuil des civils, décontamination,
//! mises à jour étalées sur la seconde, déterminisme.

use bevy::prelude::*;

use crate::commun::{self, alertes};
use beta1_common::catalogue::{IdRessource, Provisions};
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, GenreAlerte};
use beta1_server::app::{self, Monde, Tick};
use beta1_server::catalogue::Catalogue;
use beta1_server::corps::{Corps, Tombe};
use beta1_server::logistique::Depot;
use beta1_server::sante::{self, Blesse, Blessure, CivilsPerdus, Deces, PERIODE, Sante, UnitePerdue, creneau};
use beta1_server::unites::{ABord, Feu, OrdreJoueur, Unite};
use beta1_server::vehicules::Passagers;

/// Tile des groupes (tiles d'essai : bâti pour i < 100, rivière en j = 250, mer en j = 0).
const T: TileId = TileId { ix: 146, iy: 6837 };
/// Numéros (à partir de 1) : huit fantassins près du dépôt et de l'hôpital, puis un fusilier isolé,
/// puis un infirmier à côté des huit, puis un véhicule sanitaire près de l'isolé.
const ISOLE: u32 = 9;
const INFIRMIER: u32 = 10;
const VSS: u32 = 11;

/// Mod `base` et un mod d'essai : un groupe de combat en (-100, 100) de `T`, à côté d'un dépôt
/// (vivres, eau, soins) et d'un hôpital de campagne bâti ; un fusilier seul en (300, 300), loin
/// de tout, un Griffon VSS à 20 m de lui ; un infirmier seul en (-90, 100) ; sans zombie. Règles de santé de
/// `base`, sauf un délai de chirurgie d'une minute, un ramassage des corps d'un par seconde et ces `autres` valeurs.
fn catalogue(autres: &[(&str, &str)]) -> Catalogue {
    let mut sante = commun::fichier_de_base("sante/sante.toml", &[]);
    let siennes =
        [("delai_chirurgie", "delai_chirurgie = 60.0"), ("debit_decontamination", "debit_decontamination = 60.0")];
    for (champ, ligne) in siennes.iter().chain(autres) {
        let avant = sante.lines().find(|l| l.split(" = ").next() == Some(*champ)).unwrap().to_owned();
        sante = sante.replace(&format!("\n{avant}\n"), &format!("\n{ligne}\n"));
    }
    let scenario = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 146], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146400.0
y = 6837600.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "mitrailleur", "fusilier", "fusilier", "fusilier", "mitrailleur"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146800.0
y = 6837800.0
membres = ["fusilier"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146410.0
y = 6837600.0
membres = ["infirmier"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146820.0
y = 6837800.0
membres = ["griffon-vss"]
[[scenario.depots]]
zone = "LAMB93"
x = 146420.0
y = 6837600.0
rayon = 60.0
stocks = { "rations-de-combat" = 100.0, "eau-potable" = 1000.0, "medicaments" = 10.0, "materiel-medical" = 50.0, "sang-et-produits-sanguins" = 10.0 }
[[scenario.constructions]]
type = "hopital-de-campagne"
zone = "LAMB93"
x = 146400.0
y = 6837620.0
"#;
    commun::avec_objets("essai-sante", scenario, &[("sante/sante.toml", &sante)])
}

fn monde(threads: usize) -> App {
    monde_de(threads, &[])
}

/// Le monde d'essai, où ces champs des règles de santé ont une autre valeur : (champ, sa ligne).
fn monde_de(threads: usize, autres: &[(&str, &str)]) -> App {
    let p = commun::ouvrir(&[&[T]]);
    let m = Monde::new(catalogue(autres), Some(p), "officiel").unwrap();
    let mut a = app::app(m, threads, false);
    app::avancer_de(&mut a, 40);
    a
}

fn ressource(a: &App, id: &str) -> IdRessource {
    a.world().resource::<Catalogue>().id_ressource(id).unwrap()
}

/// Santé de chaque unité, par numéro.
fn santes(a: &mut App) -> Vec<(u32, Sante)> {
    let mut q = a.world_mut().query::<(&Unite, &Sante)>();
    let mut v: Vec<_> = q.iter(a.world()).map(|(u, s)| (u.numero, *s)).collect();
    v.sort_unstable_by_key(|x| x.0);
    v
}

fn sante(a: &mut App, numero: u32) -> Option<Sante> {
    santes(a).into_iter().find(|x| x.0 == numero).map(|x| x.1)
}

/// Change la santé des unités `numeros`.
fn changer(a: &mut App, numeros: &[u32], f: impl Fn(&mut Sante)) {
    let mut q = a.world_mut().query::<(&Unite, &mut Sante)>();
    for (u, mut s) in q.iter_mut(a.world_mut()) {
        if numeros.contains(&u.numero) {
            f(&mut s);
        }
    }
}

fn depot(a: &mut App) -> Depot {
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).find(|d| d.numero == 0).unwrap().clone()
}

#[test]
fn chacun_a_sa_sante_sauf_les_vehicules() {
    let mut a = monde(1);
    let v = santes(&mut a);
    assert_eq!(v.len(), 10);
    assert!(v.iter().all(|(_, s)| s.moral == 1.0 && s.fatigue == 0.0 && s.experience == 0.0));
}

/// Provisions qu'un fusilier emporte au complet.
fn plein(a: &App) -> Provisions {
    let c = a.world().resource::<Catalogue>();
    sante::plein(c.unite(c.id_unite("fusilier").unwrap()))
}

#[test]
fn chacun_mange_ses_provisions_et_les_refait_au_depot() {
    let mut a = monde(1);
    let (rations, eau) = (ressource(&a, "rations-de-combat"), ressource(&a, "eau-potable"));
    let plein = plein(&a);
    assert!(plein.rations > 1.0 && plein.eau > 2.0 && plein.materiel > 0.0);
    // Le chef de groupe n'a pas d'optique, donc pas de piles : `tests/piles.rs` les suit.
    let sans_piles = |p: Provisions| Provisions { piles: 0.0, ..p };
    let complet = |s: &Sante| sans_piles(s.provisions) == sans_piles(plein);
    assert!(santes(&mut a).iter().all(|(n, s)| *n == INFIRMIER || complet(s)), "au complet au départ");
    changer(&mut a, &(1..=ISOLE).collect::<Vec<_>>(), |s| {
        s.faim = 0.6;
        s.soif = 0.8;
    });
    app::avancer_de(&mut a, PERIODE);
    for (n, s) in santes(&mut a) {
        assert!(s.faim < 0.01 && s.soif < 0.01, "{n} : nourri de son inventaire ({s:?})");
    }
    // Au dépôt, l'inventaire se complète en dix secondes ; l'isolé garde ce qui lui reste.
    app::avancer_de(&mut a, 11 * PERIODE);
    for (n, s) in santes(&mut a).into_iter().filter(|x| x.0 != INFIRMIER) {
        let p = s.provisions;
        if n == ISOLE {
            assert_eq!((p.rations, p.eau), (plein.rations - 1.0, plein.eau - 2.0));
        } else {
            assert_eq!(sans_piles(p), sans_piles(plein), "{n}");
        }
    }
    let d = depot(&mut a);
    assert_eq!(d.quantite(rations), 100.0 - 8.0);
    assert_eq!(d.quantite(eau), 1000.0 - 16.0);
}

#[test]
fn inventaire_vide_servi_au_depot_alerte_sans_depot() {
    let mut a = monde(1);
    changer(&mut a, &(1..=ISOLE).collect::<Vec<_>>(), |s| {
        s.provisions = Provisions::default();
        s.faim = 0.6;
        s.soif = 0.8;
    });
    app::avancer_de(&mut a, 2 * PERIODE);
    for (n, s) in santes(&mut a) {
        if n == ISOLE {
            assert!(s.faim > 0.6 && s.soif > 0.8, "{n} : personne ne le sert");
        } else {
            assert!(s.faim < 0.01 && s.soif < 0.01, "{n} : servi au dépôt ({s:?})");
        }
    }
    assert!(alertes(&a).contains(&(ISOLE, GenreAlerte::Vivres)));
    assert!(!alertes(&a).iter().any(|x| x.0 < ISOLE && x.1 == GenreAlerte::Vivres));
}

/// Loin de l'eau potable, l'isolé ne touche à l'eau d'une citerne que quand il a grand soif.
#[test]
fn faute_d_eau_potable_il_boit_de_l_autre() {
    let mut a = monde(1);
    let douteuse = ressource(&a, "eau-non-potable");
    let ou = Pos { tile: T, local: [300.0, 300.0] };
    a.world_mut().spawn(Depot::fixe(9_000, ou, 60.0, vec![(douteuse, 100.0)]));
    let mut boire = |soif: f32| {
        changer(&mut a, &[ISOLE], |s| (s.provisions.eau, s.soif) = (0.0, soif));
        app::avancer_de(&mut a, 2 * PERIODE);
        let reste =
            a.world_mut().query::<&Depot>().iter(a.world()).find(|d| d.numero == 9_000).unwrap().quantite(douteuse);
        (sante(&mut a, ISOLE).unwrap().soif, reste)
    };
    let (soif, reste) = boire(0.6);
    assert!(soif >= 0.6 && reste == 100.0, "{soif}, {reste}");
    let (soif, reste) = boire(0.8);
    assert!(soif < 0.01 && reste == 98.0, "{soif}, {reste}");
}

#[test]
fn blesse_grave_opere_a_l_hopital_ou_mort_sans() {
    let mut a = monde(1);
    let medicaments = ressource(&a, "medicaments");
    a.world_mut().write_message(Blesse { unite: 2, grave: true });
    a.world_mut().write_message(Blesse { unite: ISOLE, grave: true });
    app::avancer_de(&mut a, 40);
    // Près de l'hôpital, il est opéré tout de suite ; l'isolé attend, l'alerte levée.
    assert!(matches!(sante(&mut a, 2).unwrap().blessure, Blessure::Operee { .. }));
    assert!(sante(&mut a, 2).unwrap().inapte());
    assert!(depot(&mut a).quantite(medicaments) < 10.0);
    assert!(matches!(sante(&mut a, ISOLE).unwrap().blessure, Blessure::Grave { .. }));
    assert!(alertes(&a).contains(&(ISOLE, GenreAlerte::BlesseGrave)));
    let corps = a.world().resource::<Corps>().total();
    // Une minute plus tard, l'isolé est mort de ses blessures : son corps reste, il ne se relève pas.
    app::avancer_de(&mut a, 1300);
    assert!(sante(&mut a, ISOLE).is_none());
    assert_eq!(a.world().resource::<Corps>().total(), corps + 1);
    assert!(sante(&mut a, 2).is_some());
}

#[test]
fn l_infirmier_panse_un_blesse_leger() {
    let mut a = monde(1);
    // Sans matériel médical au dépôt, le pansement ne peut venir que de sa trousse.
    let materiel = ressource(&a, "materiel-medical");
    let mut q = a.world_mut().query::<&mut Depot>();
    for mut d in q.iter_mut(a.world_mut()) {
        d.stock.lots.retain(|x| x.0 != materiel);
    }
    let pansement = a.world().resource::<Catalogue>().sante().unwrap().materiel_legere;
    let trousse = sante(&mut a, INFIRMIER).unwrap().provisions.materiel;
    // Le blessé et l'infirmier sont du même créneau : les soins passent par leurs santés lues.
    assert_eq!(creneau(3), creneau(INFIRMIER));
    // Son propre pansement a déjà servi.
    changer(&mut a, &[3], |s| {
        s.provisions.materiel = 0.0;
        s.blessure = Blessure::Legere { gueri_au: 0 };
    });
    app::avancer_de(&mut a, PERIODE);
    let s = sante(&mut a, 3).unwrap();
    assert!(matches!(s.blessure, Blessure::Legere { gueri_au } if gueri_au > 0), "pansé : {s:?}");
    assert_eq!(s.provisions.materiel, 0.0, "le pansement employé");
    assert_eq!(sante(&mut a, INFIRMIER).unwrap().provisions.materiel, trousse - pansement, "pris à sa trousse");
}

#[test]
fn a_bord_du_sanitaire_un_blesse_grave_tient() {
    let mut a = monde(1);
    let consigne = Consigne::Embarquer { vehicule: VSS };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![ISOLE], consigne });
    app::avancer_de(&mut a, 1200);
    let mut q = a.world_mut().query::<(&Unite, &ABord)>();
    let porteur = q.iter(a.world()).find(|(u, _)| u.numero == ISOLE).map(|(_, b)| b.vehicule);
    assert_eq!(porteur, Some(VSS));
    let meurt = |a: &mut App| match sante(a, ISOLE).unwrap().blessure {
        Blessure::Grave { meurt_au } => meurt_au,
        autre => panic!("{autre:?}"),
    };
    let r = *a.world().resource::<Catalogue>().sante().unwrap();
    let trousse = sante(&mut a, ISOLE).unwrap().provisions.materiel;
    a.world_mut().write_message(Blesse { unite: ISOLE, grave: true });
    app::avancer_de(&mut a, 40);
    let avant = meurt(&mut a);
    // Vingt secondes : la part du délai que l'équipage lui rend.
    app::avancer_de(&mut a, 20 * PERIODE);
    let sursis = ((1.0 - r.stabilisation) * PERIODE as f32).round() as u64;
    assert_eq!(meurt(&mut a), avant + 20 * sursis);
    assert_eq!(sante(&mut a, ISOLE).unwrap().provisions.materiel, trousse, "l'équipage a de quoi");
    // Mort à bord, il rend sa place.
    let mut q = a.world_mut().query::<(&Unite, &Passagers)>();
    let mut a_bord = |a: &App| q.iter(a.world()).find(|(u, _)| u.numero == VSS).map(|(_, p)| p.liste.clone());
    assert_eq!(a_bord(&a), Some(vec![ISOLE]));
    a.world_mut().write_message(Deces { unite: ISOLE });
    app::avancer_de(&mut a, 2 * PERIODE);
    assert!(sante(&mut a, ISOLE).is_none());
    assert_eq!(a_bord(&a), Some(vec![]));
}

/// Opérés puis amputés, un infirmier prend un poste à l'hôpital, sans arme, et soigne encore ; un fusilier, dont le métier n'en
/// a pas, reste blessé de guerre. Tous deux perdent leur expérience.
#[test]
fn un_ampute_prend_un_poste_de_son_metier_ou_reste_blesse_de_guerre() {
    const FUSILIER: u32 = 2;
    let mut a = monde_de(
        1,
        &[
            ("part_amputation", "part_amputation = 1.0"),
            ("duree_chirurgie", "duree_chirurgie = 1.0"),
            ("duree_convalescence", "duree_convalescence = 2.0"),
        ],
    );
    let deux = [FUSILIER, INFIRMIER];
    changer(&mut a, &deux, |s| s.experience = 0.5);
    for unite in deux {
        a.world_mut().write_message(Blesse { unite, grave: true });
    }
    app::avancer_de(&mut a, 2 * PERIODE);
    assert!(deux.iter().all(|&n| sante(&mut a, n).unwrap().inapte()));
    app::avancer_de(&mut a, 8 * PERIODE);
    let mut q = a.world_mut().query::<(&Unite, &Sante, Option<&Feu>)>();
    let de = |n: u32| q.iter(a.world()).find(|x| x.0.numero == n).map(|(u, s, f)| (u.genre, *s, f.is_some())).unwrap();
    let c = a.world().resource::<Catalogue>();
    let [(fusilier, s, arme), (infirmier, t, desarme)] = deux.map(de);
    assert_eq!((fusilier, s.blesse_guerre, arme), (c.id_unite("fusilier").unwrap(), true, true));
    assert_eq!((infirmier, t.inapte(), desarme), (c.id_unite("infirmier-hospitalier").unwrap(), false, false));
    assert!(c.unite(infirmier).unwrap().infirmier);
    assert_eq!((s.experience, t.experience), (0.0, 0.0));
}

/// À bout d'usure, un soldat devient inapte ; il ne se remet qu'en tile sûre, et revient juste sous le seuil (A-18).
#[test]
fn un_blesse_psychique_ne_se_remet_qu_en_tile_sure() {
    let mut a = monde_de(1, &[("duree_psychique", "duree_psychique = 3.0")]);
    let armees: Vec<Entity> = a.world_mut().query_filtered::<Entity, With<Feu>>().iter(a.world()).collect();
    for e in armees {
        a.world_mut().entity_mut(e).remove::<Feu>();
    }
    commun::poser_zombie(&mut a, Pos { tile: T, local: [450.0, -450.0] }, 0.0);
    changer(&mut a, &[ISOLE], |s| s.usure = 0.9);
    app::avancer_de(&mut a, 6 * PERIODE);
    let s = sante(&mut a, ISOLE).unwrap();
    assert!(s.inapte() && s.psychique == 3.0, "un zombie dans la tile : {s:?}");
    assert!(alertes(&a).contains(&(ISOLE, GenreAlerte::BlessePsychique)));
    commun::sans_zombies(&mut a);
    app::avancer_de(&mut a, 6 * PERIODE);
    let s = sante(&mut a, ISOLE).unwrap();
    assert!(!s.inapte() && (0.74..=0.75).contains(&s.usure), "{s:?}");
}

/// La mort de civils pèse sur les soldats qui sont là, sans jamais compter plus, d'un coup, que celle d'un ami (A-18).
#[test]
fn des_civils_perdus_pesent_au_plus_comme_un_ami() {
    let mut a = monde(1);
    let pos = Pos { tile: T, local: [-100.0, 100.0] };
    for (nombre, attendu) in [(2, 0.98), (200, 0.93)] {
        a.world_mut().write_message(CivilsPerdus { pos, nombre });
        app::avancer_de(&mut a, 2 * PERIODE);
        for (n, s) in santes(&mut a) {
            let attendu = if n == ISOLE { 1.0 } else { attendu };
            assert!((s.moral - attendu).abs() < 1e-3, "{n}, {nombre} civils : {}", s.moral);
        }
    }
}

/// Chaque blessure, à chaque étape, s'écrit dans l'instantané et s'y relit (A-13).
#[test]
fn chaque_blessure_se_garde_dans_l_instantane() {
    let mut a = monde(1);
    let fin = a.world().resource::<Tick>().0 + 900;
    let blessures = [
        Blessure::Legere { gueri_au: 0 },
        Blessure::Legere { gueri_au: fin },
        Blessure::Grave { meurt_au: fin },
        Blessure::Operee { hopital: 3, fin },
        Blessure::Convalescence { fin, amputee: true },
    ];
    for (numero, b) in (1..).zip(blessures) {
        changer(&mut a, &[numero], |s| s.blessure = b);
    }
    commun::instantane(&mut a);
}

#[test]
fn debandade_puis_ressaisie() {
    let mut a = monde(1);
    changer(&mut a, &[3], |s| s.moral = 0.1);
    app::avancer_de(&mut a, 20);
    let s = sante(&mut a, 3).unwrap();
    assert!(s.debandade.is_some() && !s.peut_tirer());
    // Les alertes ont leur tick dans la seconde : celle-ci suit au tour d'après.
    app::avancer_de(&mut a, 20);
    assert!(alertes(&a).contains(&(3, GenreAlerte::Debandade)));
    changer(&mut a, &[3], |s| s.moral = 0.5);
    app::avancer_de(&mut a, 20);
    assert!(sante(&mut a, 3).unwrap().debandade.is_none());
}

#[test]
fn decontamination_en_tas() {
    let mut a = monde(1);
    let corps = ressource(&a, "corps");
    let zone = Pos { tile: T, local: [-100.0, 150.0] };
    let tas = zone.offset([25.0, 0.0]);
    a.world_mut().write_message(Tombe { pos: tas, nombre: 20 });
    // Cinq sacs mortuaires au dépôt : les fantassins n'en ont pas sur eux.
    let sacs = ressource(&a, "sacs-mortuaires");
    let mut q = a.world_mut().query::<&mut Depot>();
    q.iter_mut(a.world_mut()).find(|d| d.numero == 0).unwrap().ajouter(sacs, 5.0);
    app::avancer_de(&mut a, 1);
    assert_eq!(a.world().resource::<Corps>().en(tas), 20);
    a.world_mut().write_message(OrdreJoueur {
        origine: 0,
        unites: vec![2, 3],
        consigne: Consigne::Decontaminer { zone },
    });
    app::avancer_de(&mut a, 2400);
    assert_eq!(a.world().resource::<Corps>().en(tas), 0, "tous ramassés");
    let mut q = a.world_mut().query::<&Depot>();
    let ramasses: f32 = q.iter(a.world()).filter(|d| d.sol).map(|d| d.quantite(corps)).sum();
    assert_eq!(ramasses, 20.0, "en tas au centre de la zone");
    // Un sac par corps tant qu'il y en a, pris un à un ; ceux qui ne ramassent pas n'en prennent pas.
    assert_eq!(depot(&mut a).quantite(sacs), 0.0);
    assert!(santes(&mut a).iter().all(|(_, s)| s.provisions.sacs == 0.0));
    // Le travail donne de l'expérience (l'usure gagnée retombe au repos, en tile sûre).
    assert!(sante(&mut a, 2).unwrap().experience > 0.0);
    assert_eq!(sante(&mut a, 4).unwrap().experience, 0.0);
}

/// Auprès des corps, un fantassin sans sac mortuaire risque d'en tomber malade ; avec, non (A-17).
#[test]
fn les_corps_rendent_malade_sans_sac() {
    let malades = |sacs: f32| {
        let mut a = monde_de(
            1,
            &[
                ("maladie_par_heure", "maladie_par_heure = 1.0"),
                ("risque_decontamination", "risque_decontamination = 100.0"),
                ("debit_decontamination", "debit_decontamination = 2.0"),
            ],
        );
        let groupe: Vec<u32> = (1..ISOLE).collect();
        changer(&mut a, &groupe, |s| s.provisions.sacs = sacs);
        let zone = Pos { tile: T, local: [-100.0, 150.0] };
        a.world_mut().write_message(Tombe { pos: zone.offset([25.0, 0.0]), nombre: 60 });
        app::avancer_de(&mut a, 1);
        let consigne = Consigne::Decontaminer { zone };
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites: groupe, consigne });
        app::avancer_de(&mut a, 120 * PERIODE);
        santes(&mut a).iter().filter(|(_, s)| s.malade.is_some()).count()
    };
    let (sans, avec) = (malades(0.0), malades(50.0));
    assert!(sans > 3 && avec < 2, "{sans} malades sans sacs, {avec} avec");
}

#[test]
fn meme_hash_a_1_et_4_threads() {
    let hash = |threads| {
        let mut a = monde(threads);
        commun::hacher_a_chaque_tick(&mut a);
        a.world_mut().write_message(Blesse { unite: 3, grave: false });
        a.world_mut().write_message(Blesse { unite: ISOLE, grave: true });
        changer(&mut a, &[5], |s| s.moral = 0.1);
        changer(&mut a, &[6, 7], |s| s.faim = 0.9);
        app::avancer_de(&mut a, 1600);
        (commun::hash(&a), santes(&mut a).len())
    };
    let un = hash(1);
    assert_eq!(un.1, 9);
    assert_eq!(un, hash(4));
}

#[test]
fn chacun_a_son_tick_dans_la_seconde() {
    let mut a = monde(1);
    // Sous le seuil des vivres : personne ne va manger.
    changer(&mut a, &(1..=ISOLE).collect::<Vec<_>>(), |s| s.faim = 0.1);
    let mut avant = santes(&mut a);
    let mut vus = vec![0u32; avant.len()];
    for _ in 0..2 * PERIODE {
        app::avancer_de(&mut a, 1);
        let t = a.world().resource::<Tick>().0;
        let apres = santes(&mut a);
        for (k, ((n, s0), (_, s1))) in avant.iter().zip(&apres).enumerate() {
            // La faim ne monte qu'au tick de son créneau, une fois par seconde.
            assert_eq!(s1.faim > s0.faim, creneau(*n) == t % PERIODE, "unité {n} au tick {t}");
            vus[k] += u32::from(s1.faim > s0.faim);
        }
        avant = apres;
    }
    assert!(vus.iter().all(|&x| x == 2), "{vus:?}");
}

#[test]
fn la_perte_du_chef_pese_plus_que_celle_d_un_ami() {
    /// Chef du groupe, puis son second dans l'ordre de commandement.
    const CHEF: u32 = 1;
    const SECOND: u32 = 2;
    let mut a = monde(1);
    let precision = |a: &mut App, n| sante(a, n).unwrap().precision;
    assert!(precision(&mut a, SECOND) > 1.0, "le chef à portée améliore le tir de son groupe");
    assert_eq!((precision(&mut a, CHEF), precision(&mut a, ISOLE)), (1.0, 1.0), "pas le sien, ni d'un isolé");
    a.world_mut().write_message(Deces { unite: CHEF });
    app::avancer_de(&mut a, 3 * PERIODE);
    let v = santes(&mut a);
    let de = |n: u32| v.iter().find(|x| x.0 == n).unwrap().1;
    for n in SECOND..ISOLE {
        // 0,15 de moral perdu et 0,08 d'usure (base), à peine repris par trois secondes de repos.
        let s = de(n);
        assert!((0.84..0.86).contains(&s.moral) && (0.07..0.09).contains(&s.usure), "{n} : {s:?}");
    }
    let voisin = de(INFIRMIER);
    assert!((0.94..0.96).contains(&voisin.moral), "d'un autre groupe : un ami tué près de lui, {voisin:?}");
    assert_eq!(de(ISOLE).moral, 1.0, "trop loin");
    // Le second commande : il n'a plus de chef, les autres en ont un.
    assert!(de(SECOND).precision == 1.0 && de(3).precision > 1.0);
}

/// Un officier fait, sur tous ceux qui sont à sa portée, ce que le chef d'un groupe fait sur les siens ; sa perte aussi.
#[test]
fn un_officier_est_suivi_par_d_autres_que_les_siens() {
    let groupe = |x: f32, membres: &str| {
        format!("[[scenario.groupes]]\nzone = \"LAMB93\"\nx = {x:.1}\ny = 6837600.0\nmembres = [{membres}]\n")
    };
    // Un voisin (0), l'officier et un homme de son groupe (1, 2), un soldat trop loin (3).
    let scenario = [
        "[scenario]\ngraine = 2030\ndensite_zombies = 0.0\ntype_zombie = \"ordinaire\"\nzones_peuplees = []\n\
         tiles_actives = [{ zone = \"LAMB93\", x = [146, 146], y = [6837, 6837] }]\n",
        &groupe(146_400.0, "\"fusilier\""),
        &groupe(146_440.0, "\"chef-de-section\", \"fusilier\""),
        &groupe(146_700.0, "\"fusilier\""),
    ]
    .concat();
    let m = Monde::new(commun::avec_scenario("officier", &scenario), Some(commun::ouvrir(&[&[T]])), "officiel");
    let mut a = app::app(m.unwrap(), 1, false);
    app::avancer_de(&mut a, 40);
    let precisions = |a: &mut App| santes(a).iter().map(|(_, s)| s.precision > 1.0).collect::<Vec<_>>();
    assert_eq!(precisions(&mut a), [true, false, true, false]);
    a.world_mut().write_message(Deces { unite: 1 });
    app::avancer_de(&mut a, 3 * PERIODE);
    let v = santes(&mut a);
    assert_eq!(v.iter().map(|x| x.0).collect::<Vec<_>>(), [0, 2, 3]);
    for (n, s) in &v[..2] {
        assert!((0.84..0.86).contains(&s.moral), "{n} l'a vu tomber, une seule fois : {s:?}");
    }
    assert_eq!(v[2].1.moral, 1.0, "trop loin");
    assert_eq!(precisions(&mut a), [false; 3]);
}

#[test]
fn chacun_lit_une_perte_une_seule_fois() {
    let mut a = monde(1);
    // Une perte d'une autre formation au milieu du groupe : un ami tué près d'eux.
    let pos = Pos { tile: T, local: [-100.0, 100.0] };
    let genre = commun::base().id_unite("fusilier").unwrap();
    a.world_mut().write_message(UnitePerdue { numero: 1000, genre, formation: u32::MAX, rang: 0, pos });
    app::avancer_de(&mut a, 3 * PERIODE);
    assert!(a.world().resource::<beta1_server::sante::FileSante>().pertes.is_empty(), "oubliée une fois lue");
    for (n, s) in santes(&mut a) {
        if n == ISOLE {
            assert_eq!(s.moral, 1.0, "trop loin");
        } else {
            // Une perte de 0,05 (base), à peine reprise par le repos de trois secondes.
            assert!(s.moral < 0.951 && s.moral > 0.94, "{n} : {}", s.moral);
        }
    }
}
