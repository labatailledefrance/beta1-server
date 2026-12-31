//! Ce qu'un joueur voit de ce qui bouge sous sa caméra (H-05) : reçu en différences par un vrai socket, c'est le monde,
//! à chaque état ; immobile, rien ne part. Et ce qui l'entoure : bâtiments occupés, obus en vol, explosions, feu, dégâts.

use std::sync::Arc;

use bevy::prelude::*;

use crate::commun;
use crate::commun::joueur::{Joueur, en_ligne};
use beta1_common::geo::{Pos, TileId, cap_octet};
use beta1_common::protocol::{
    BATIMENT_INTACT, ClientMessage, Consigne, MeteoLocale, Obus, Parole, PhaseVol, RaisonPerdu, ServerMessage,
};
use beta1_server::aeronefs::{Aeronef, Vol};
use beta1_server::app::{self, Monde, Tick, secondes};
use beta1_server::catalogue::Catalogue;
use beta1_server::explosions::Tir;
use beta1_server::horaire::LOINTAIN;
use beta1_server::incendies::Allumage;
use beta1_server::navires::{Nage, Navire};
use beta1_server::reseau::etat::PERIODE_ETAT;
use beta1_server::tiles::Publication;
use beta1_server::unites::{Mobile, OrdreJoueur, Unite};

const T: TileId = TileId { ix: 146, iy: 6837 };
const EST: TileId = TileId { ix: 147, iy: 6837 };
/// Numéros : le navire, les quatre fusiliers, l'hélicoptère.
const FERRY: u32 = 0;

/// Quatre fusiliers à côté d'un NH90, un ferry au large.
const SCENARIO: &str = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 147], y = [6837, 6837] }]
[[scenario.navires]]
zone = "LAMB93"
x = 146500.0
y = 6835500.0
type = "ferry"
nom = "ferry"
[[scenario.groupes]]
zone = "LAMB93"
x = 146470.0
y = 6837580.0
membres = ["fusilier", "fusilier", "fusilier", "fusilier"]
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6837550.0
type = "nh90-caiman-tth"
"#;

/// Le joueur voit chaque unité au sol, chaque aéronef et chaque navire là où ils sont, au 1/64 m près, et rien d'autre.
fn comme_le_monde(a: &mut App, j: &Joueur) {
    let w = a.world_mut();
    let mut q = w.query::<(&Unite, &Mobile)>();
    let mut unites: Vec<(u32, Pos)> = q.iter(w).map(|(u, m)| (u.numero, m.pos)).collect();
    unites.sort_unstable_by_key(|u| u.0);
    assert_eq!(unites.len(), j.unites.len(), "au tick {:?}", j.tick);
    for ((numero, pos), u) in unites.iter().zip(&j.unites) {
        assert!(*numero == u.numero && pos.distance(u.pos) < 0.02, "{numero} en {pos:?} : {u:?}");
    }
    let mut q = w.query::<(&Aeronef, &Vol)>();
    let vols: Vec<(u32, Vol)> = q.iter(w).map(|(x, v)| (x.numero, *v)).collect();
    assert_eq!(vols.len(), j.aeronefs.len());
    for ((numero, v), x) in vols.iter().zip(&j.aeronefs) {
        assert_eq!((*numero, v.phase, cap_octet(v.cap)), (x.numero, x.phase, x.cap));
        assert!(v.pos.distance(x.pos) < 0.02 && (v.hauteur * 10.0 - f32::from(x.hauteur)).abs() <= 0.5, "{v:?} {x:?}");
    }
    let mut q = w.query::<(&Navire, &Nage)>();
    let nages: Vec<(u32, Nage)> = q.iter(w).map(|(n, nage)| (n.numero, *nage)).collect();
    assert_eq!(nages.len(), j.navires.len());
    for ((numero, nage), n) in nages.iter().zip(&j.navires) {
        assert_eq!((*numero, cap_octet(nage.cap), nage.echoue), (n.numero, n.cap, n.echoue));
        assert!(nage.pos.distance(n.pos) < 0.02, "{nage:?} {n:?}");
    }
}

/// Avance de seconde en seconde jusqu'à `f`, trois minutes au plus ; à chaque fois, le joueur voit le monde.
fn jusqu_a(a: &mut App, j: &mut Joueur, quoi: &str, mut f: impl FnMut(&Joueur) -> bool) {
    for _ in 0..180 {
        if f(j) {
            return;
        }
        // Lu au tick de ce qui se voit de loin, qui ne part que toutes les deux secondes : il est dans un état sur deux,
        // même si ceux d'entre deux se perdent.
        let ecart = j.tick.map_or(0, |t| (t + secondes(1) - LOINTAIN) % secondes(1));
        app::avancer_de(a, (secondes(1) - PERIODE_ETAT).saturating_sub(ecart));
        j.etat(a);
        comme_le_monde(a, j);
    }
    panic!("{quoi} : jamais ; {:?} {:?}", j.aeronefs, j.navires);
}

#[test]
fn un_joueur_voit_le_monde_en_differences() {
    let m = Monde::new(commun::avec_scenario("essai-joueur", SCENARIO), Some(commun::ouvrir(&[&[T, EST]])), "officiel");
    let (mut a, mut j) = en_ligne(m.unwrap(), Pos { tile: T, local: [0.0; 2] });
    comme_le_monde(&mut a, &j);
    assert_eq!((j.unites.len(), j.aeronefs.len(), j.navires.len()), (4, 1, 1));
    let (fusiliers, nh90): (Vec<u32>, u32) = (j.unites.iter().map(|u| u.numero).collect(), j.aeronefs[0].numero);
    assert_eq!(j.navires[0].numero, FERRY);
    // Personne ne bouge : le message n'a que ses listes vides.
    let immobile = (0..20).map(|_| {
        j.etat(&mut a);
        j.taille
    });
    let immobile = immobile.min().unwrap();
    assert!(immobile <= 24, "{immobile} octets pour un monde immobile");

    // Ils montent à bord ; le ferry appareille.
    let ordres = [
        (fusiliers.clone(), Consigne::Embarquer { vehicule: nh90 }),
        (vec![FERRY], Consigne::Rejoindre { but: Pos::new(143, 6835, 0.0, 0.0) }),
    ];
    for (unites, consigne) in ordres {
        a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
    }
    let depart = j.navires[0].pos;
    jusqu_a(&mut a, &mut j, "tous à bord", |j| j.unites.is_empty());
    assert_eq!(j.aeronefs[0].passagers, 4);
    jusqu_a(&mut a, &mut j, "en route", |j| j.navires[0].but.is_some() && j.navires[0].pos.distance(depart) > 20.0);

    // Il les emporte, et les dépose : ils réapparaissent, entiers.
    let but = Pos { tile: EST, local: [0.0, 200.0] };
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![nh90], consigne: Consigne::Rejoindre { but } });
    jusqu_a(&mut a, &mut j, "en vol", |j| j.aeronefs[0].phase == PhaseVol::Croisiere);
    assert!(j.aeronefs[0].but.is_some_and(|b| b.distance(but) < 20.0) && j.aeronefs[0].hauteur > 0);
    jusqu_a(&mut a, &mut j, "posé", |j| j.aeronefs[0].phase == PhaseVol::Pose);
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites: vec![nh90], consigne: Consigne::Debarquer });
    jusqu_a(&mut a, &mut j, "à terre", |j| j.unites.len() == 4);
    assert_eq!(j.unites.iter().map(|u| u.numero).collect::<Vec<_>>(), fusiliers);
    assert!(j.unites.iter().all(|u| u.pos.distance(but) < 60.0 && u.sante.is_some()));
    assert_eq!(j.aeronefs[0].passagers, 0);
}

/// Ce qu'il dit revient à tous, lui compris, dans l'ordre et à sa place (H-03) ; au-delà de la rafale, il l'apprend.
#[test]
fn un_joueur_parle_a_tous() {
    let m = Monde::new(commun::avec_scenario("essai-joueur", SCENARIO), Some(commun::ouvrir(&[&[T, EST]])), "officiel");
    let ici = Pos { tile: T, local: [10.0, 20.0] };
    let (mut a, mut j) = en_ligne(m.unwrap(), ici);
    for k in 0..12 {
        let (auteur, lieu) = ("Marin".to_owned(), (k == 0).then_some(ici));
        j.envoyer(&ClientMessage::Parler { auteur, texte: k.to_string(), lieu });
    }
    let dites = |j: &Joueur| -> Vec<Parole> {
        let paroles = |m: &ServerMessage| match m {
            ServerMessage::Paroles { paroles } => paroles.clone(),
            _ => Vec::new(),
        };
        j.recus.iter().flat_map(paroles).collect()
    };
    jusqu_a(&mut a, &mut j, "la rafale", |j| dites(j).len() >= 6);
    let d = dites(&j);
    assert_eq!(d.iter().take(6).map(|p| p.texte.as_str()).collect::<Vec<_>>(), ["0", "1", "2", "3", "4", "5"]);
    assert!(d[0].auteur == "Marin" && d[0].lieu.is_some_and(|p| p.distance(ici) < 1.0) && d[1].lieu.is_none());
    assert!(j.recus.iter().any(|m| matches!(m, ServerMessage::OrdrePerdu { raison: RaisonPerdu::Debit })));
}

/// Un village et, à l'est, deux tiles de lande ; quatre fusiliers près d'une maison, un mortier.
fn village() -> Monde {
    const LANDE: u8 = 6;
    let maisons = [(3, [[0.0, -300.0], [10.0, -290.0]], 60), (9, [[120.0, -300.0], [130.0, -290.0]], 60)];
    let d = commun::dossier();
    commun::publication_de(&d, &[&[T, EST, TileId { ix: 148, iy: 6837 }]], |t| {
        if t == T { commun::tile_village(t, &maisons, 29_155) } else { commun::tile_foret(t, LANDE) }
    });
    let scenario = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [146, 148], y = [6837, 6837] }]
[[scenario.groupes]]
zone = "LAMB93"
x = 146505.0
y = 6837240.0
membres = ["fusilier", "fusilier", "fusilier", "fusilier"]
[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837600.0
membres = ["griffon-mepac"]
"#;
    let p = Arc::new(Publication::ouvrir(&d, 1).unwrap());
    Monde::new(commun::avec_scenario("essai-village", scenario), Some(p), "officiel").unwrap()
}

/// Ses ordres partent de son client ; il voit ceux qui sont entrés dans un bâtiment, l'obus en vol et son explosion, la
/// lande qui brûle et la maison touchée.
#[test]
fn un_joueur_voit_ce_qui_l_entoure() {
    let (mut a, mut j) = en_ligne(village(), Pos { tile: T, local: [0.0; 2] });
    commun::meteo(&mut a, MeteoLocale { temperature: 30, humidite: 30, ..MeteoLocale::CALME });
    let genre = a.world().resource::<Catalogue>().id_unite("griffon-mepac").unwrap().0;
    let numeros = |mortier: bool| -> Vec<u32> {
        j.unites.iter().filter(|u| (u.genre == genre) == mortier).map(|u| u.numero).collect()
    };
    let (mortier, fusiliers) = (numeros(true), numeros(false));
    assert_eq!((mortier.len(), fusiliers.len()), (1, 4));

    let consigne = Consigne::Entrer { tile: T, batiment: 3 };
    j.envoyer(&ClientMessage::Ordre { unites: fusiliers.clone(), consigne });
    jusqu_a(&mut a, &mut j, "entrés", |j| {
        j.batiments.iter().any(|b| (b.tile, b.batiment) == (T, 3) && b.occupants == fusiliers)
    });

    let centre = Pos { tile: EST, local: [0.0, 100.0] }.offset([1000.0, 0.0]);
    let consigne = Consigne::MissionDeFeu { centre, rayon: 100, coups: 1, obus: Obus::Explosif };
    j.envoyer(&ClientMessage::Ordre { unites: mortier.clone(), consigne });
    // L'état du tick de départ le montre encore au sol, à la bouche du mortier.
    jusqu_a(&mut a, &mut j, "un obus en vol", |j| j.munitions.iter().any(|m| m.hauteur > 0));
    let obus = j.munitions[0];
    assert!(obus.tireur == mortier[0] && obus.but.distance(centre) < 300.0, "{obus:?}");
    // État par état : une explosion n'est que dans celui qui la suit.
    for _ in 0..u64::from(obus.reste) / PERIODE_ETAT + 5 {
        j.etat(&mut a);
    }
    assert!(j.munitions.is_empty());
    assert!(j.explosions.iter().any(|x| x.pos.distance(obus.but) < 1.0 && x.rayon > 0), "{:?}", j.explosions);

    a.world_mut().write_message(Allumage { pos: Pos { tile: EST, local: [0.0, 100.0] } });
    let brule = |m: &ServerMessage| match m {
        ServerMessage::Feux { tiles, .. } => tiles.iter().any(|f| f.tile == EST && !f.en_feu.is_empty()),
        _ => false,
    };
    jusqu_a(&mut a, &mut j, "la lande en feu", |j| j.recus.iter().any(brule));

    let (w, pos) = (a.world_mut(), Pos { tile: T, local: [125.0, -295.0] });
    let (bombe, tick) = (w.resource::<Catalogue>().id_bombe("aasm-hammer").unwrap(), w.resource::<Tick>().0 + 1);
    w.write_message(Tir { pos, bombe, tick, id: 1 });
    // La seconde maison du village.
    let touchee = |m: &ServerMessage| match m {
        ServerMessage::Degats { tiles, .. } => {
            tiles.iter().any(|d| d.tile == T && d.etats.get(1).is_some_and(|&e| e > BATIMENT_INTACT))
        }
        _ => false,
    };
    jusqu_a(&mut a, &mut j, "la maison touchée", |j| j.recus.iter().any(touchee));
    assert!(!j.recus.iter().any(|m| matches!(m, ServerMessage::OrdrePerdu { .. })));
}
