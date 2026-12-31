//! Transport aérien (D-05) : un A400M prend un véhicule et son équipage de passagers par la rampe, et les rend de même ;
//! ni fret avec, ni véhicule de trop ; ses passagers sautent le long d'un axe, en plusieurs passages s'il est court ; un
//! bombardier d'eau ne transporte que soute vide ; un ravitailleur fait en vol le plein d'un Rafale ; à sec, le pilote
//! s'éjecte et se retrouve au sol, à récupérer. Même hash à 1 et 16 threads.

use bevy::prelude::*;

use crate::commun;
use beta1_common::geo::{Pos, TileId};
use beta1_common::protocol::{Consigne, Destination, Forme, GenreAlerte, Largage, MeteoLocale, Patrouille, PhaseVol};
use beta1_server::aeronefs::avion::Avion;
use beta1_server::aeronefs::ravitaillement::EnRavitaillement;
use beta1_server::aeronefs::{Aeronef, Emport, MissionFret, OrdreVol, Reservoir, Soute, Vol};
use beta1_server::app::{self, Monde};
use beta1_server::catalogue::Catalogue;
use beta1_server::largages::{self, PlateformesEnVol, Voile};
use beta1_server::logistique::Depot;
use beta1_server::unites::{ABord, Mobile, OrdreJoueur, Unite};

/// La tile de la piste : 940 m d'est en ouest, à 60 m au nord du centre.
const T: TileId = TileId { ix: 146, iy: 6837 };
const PISTE: ([f32; 2], [f32; 2]) = ([-470.0, 60.0], [470.0, 60.0]);

/// Mod `base` et un mod d'essai : un A400M sur un emplacement au nord de la piste, un groupe de huit fantassins, un VBL
/// et deux Griffon à côté, un dépôt de carburant et de rations ; `plus` au scénario.
fn catalogue(plus: &str) -> Catalogue {
    let s = r#"[scenario]
graine = 2030
densite_zombies = 0.0
type_zombie = "ordinaire"
zones_peuplees = []
tiles_actives = [{ zone = "LAMB93", x = [145, 147], y = [6836, 6838] }]

[[scenario.groupes]]
zone = "LAMB93"
x = 146500.0
y = 6837700.0
membres = ["chef-de-groupe", "fusilier", "fusilier", "mitrailleur", "fusilier", "fusilier", "fusilier", "mitrailleur"]

[[scenario.groupes]]
zone = "LAMB93"
x = 146560.0
y = 6837700.0
membres = ["vbl", "griffon-vtt", "griffon-vtt"]

[[scenario.depots]]
zone = "LAMB93"
x = 146500.0
y = 6837650.0
rayon = 80.0
stocks = { "rations-de-combat" = 500.0, "f-34" = 100000.0 }

[[scenario.constructions]]
zone = "LAMB93"
x = 146500.0
y = 6837640.0
type = "emplacement-avion-gros-porteur"
cap = 180.0

[[scenario.aeronefs]]
zone = "LAMB93"
x = 146500.0
y = 6837642.0
type = "a400m"
"#;
    commun::avec_scenario("essai-transport", &format!("{s}\n{plus}"))
}

/// Un second emplacement gros porteur, un Dash 8 dessus, plein de retardant, et un dépôt qui le sert.
const DASH8: &str = r#"
[[scenario.constructions]]
zone = "LAMB93"
x = 146600.0
y = 6837640.0
type = "emplacement-avion-gros-porteur"
cap = 180.0
[[scenario.aeronefs]]
zone = "LAMB93"
x = 146600.0
y = 6837642.0
type = "dash8-q400mr"
[[scenario.depots]]
zone = "LAMB93"
x = 146610.0
y = 6837680.0
rayon = 60.0
stocks = { "retardant" = 100.0, "eau-non-potable" = 50000.0 }
"#;

/// Un second emplacement et un Rafale dessus.
const RAFALE: &str = "[[scenario.constructions]]\nzone = \"LAMB93\"\nx = 146600.0\ny = 6837610.0\n\
                      type = \"emplacement-avion\"\ncap = 180.0\n\
                      [[scenario.aeronefs]]\nzone = \"LAMB93\"\nx = 146600.0\ny = 6837612.0\ntype = \"rafale-c\"\n";

fn monde_de(c: Catalogue, threads: usize) -> App {
    let d = commun::dossier();
    let toutes: Vec<TileId> = (144..=149).flat_map(|ix| (6836..=6838).map(move |iy| TileId { ix, iy })).collect();
    commun::publication_de(&d, &[&toutes], |t| {
        if t == T { commun::tile_pistes(t, &[PISTE]) } else { commun::tile_essai(t) }
    });
    let p = std::sync::Arc::new(beta1_server::tiles::Publication::ouvrir(&d, 4).unwrap());
    let mut a = app::app(Monde::new(c, Some(p), "officiel").unwrap(), threads, false);
    app::avancer_de(&mut a, 40);
    a
}

fn jusqu_a(a: &mut App, max: u64, quoi: &str, mut f: impl FnMut(&mut App) -> bool) -> u64 {
    for k in 0..max {
        if f(a) {
            return k;
        }
        app::avancer_de(a, 1);
    }
    panic!("{quoi} : jamais en {max} ticks");
}

fn ordonner(a: &mut App, unites: Vec<u32>, consigne: Consigne) {
    a.world_mut().write_message(OrdreJoueur { origine: 0, unites, consigne });
}

/// Un aéronef de ce type : numéro, vol, réservoir, soute, ordre.
fn aeronef(a: &mut App, genre: &str) -> (u32, Vol, f32, Soute, OrdreVol) {
    let id = a.world().resource::<Catalogue>().id_aeronef(genre).unwrap();
    let mut q = a.world_mut().query::<(&Aeronef, &Vol, &Reservoir, &Soute, &OrdreVol)>();
    let (x, v, r, s, o) = q.iter(a.world()).find(|x| x.0.genre == id).unwrap();
    (x.numero, *v, r.0, s.clone(), *o)
}

/// Numéros des unités de ce type, à pied ou non, triés.
fn unites(a: &mut App, genre: Option<&str>) -> Vec<u32> {
    let c = a.world().resource::<Catalogue>().clone();
    let mut q = a.world_mut().query::<&Unite>();
    let mut v: Vec<u32> = q
        .iter(a.world())
        .filter(|u| match genre {
            Some(g) => c.id_unite(g) == Some(u.genre),
            None => !c.est_vehicule(u.genre),
        })
        .map(|u| u.numero)
        .collect();
    v.sort_unstable();
    v
}

/// À bord de quoi est cette unité.
fn porteur(a: &mut App, n: u32) -> Option<u32> {
    let mut q = a.world_mut().query::<(&Unite, &ABord)>();
    q.iter(a.world()).find(|(u, _)| u.numero == n).map(|(_, b)| b.vehicule)
}

fn position(a: &mut App, n: u32) -> Option<Pos> {
    let mut q = a.world_mut().query::<(&Unite, &Mobile)>();
    q.iter(a.world()).find(|(u, _)| u.numero == n).map(|(_, m)| m.pos)
}

#[test]
fn un_vehicule_monte_par_la_rampe_avec_ceux_qu_il_porte() {
    let mut a = monde_de(catalogue(""), 1);
    let (avion, vol, ..) = aeronef(&mut a, "a400m");
    let griffons = unites(&mut a, Some("griffon-vtt"));
    let vbl = unites(&mut a, Some("vbl"))[0];
    let fantassins = unites(&mut a, None);
    // Un fantassin monte dans le premier Griffon, puis les deux Griffon et le VBL vont à l'avion.
    ordonner(&mut a, vec![fantassins[0]], Consigne::Embarquer { vehicule: griffons[0] });
    jusqu_a(&mut a, 4000, "à bord du Griffon", |a| porteur(a, fantassins[0]) == Some(griffons[0]));
    ordonner(&mut a, [vec![vbl], griffons.clone()].concat(), Consigne::Embarquer { vehicule: avion });
    jusqu_a(&mut a, 8000, "un Griffon et le VBL en soute", |a| aeronef(a, "a400m").3.vehicules.len() == 2);
    app::avancer_de(&mut a, 1000);
    let soute = aeronef(&mut a, "a400m").3;
    assert_eq!(soute.vehicules.len(), 2, "deux Griffon pèsent trop : {soute:?}");
    let dedans = soute.vehicules.iter().map(|v| v.0).find(|&n| n != vbl).unwrap();
    assert_eq!([porteur(&mut a, dedans), porteur(&mut a, vbl)], [Some(avion); 2]);
    assert_eq!(porteur(&mut a, fantassins[0]), Some(griffons[0]), "il reste dans son Griffon");
    // Ils prennent 11,6 m des 17,7 du plancher : il reste des places à pied.
    ordonner(&mut a, fantassins[1..].to_vec(), Consigne::Embarquer { vehicule: avion });
    jusqu_a(&mut a, 4000, "les sept autres à bord", |a| aeronef(a, "a400m").3.a_pied.len() == 7);
    // Pas de fret avec un véhicule.
    let mut q = a.world_mut().query::<&Depot>();
    let depot = q.iter(a.world()).next().unwrap().numero;
    let rations = a.world().resource::<Catalogue>().id_ressource("rations-de-combat").unwrap().0;
    let charger =
        Consigne::Charger { depot, ressource: rations, quantite: 200.0, vers: Destination::ABord, navette: false };
    ordonner(&mut a, vec![avion], charger);
    app::avancer_de(&mut a, 40);
    let mut q = a.world_mut().query::<&MissionFret>();
    assert!(q.iter(a.world()).all(|m| m.0.is_none()), "refusé");
    // Tout le monde descend : le Griffon derrière la queue, les autres au flanc.
    ordonner(&mut a, vec![avion], Consigne::Debarquer);
    jusqu_a(&mut a, 20, "la soute vide", |a| aeronef(a, "a400m").3.nombre() == 0);
    app::avancer_de(&mut a, 1);
    let p = position(&mut a, dedans).expect("le Griffon est au sol");
    let derriere = vol.pos.vector_to(p);
    let recul = -(derriere[0] * vol.cap.cos() + derriere[1] * vol.cap.sin());
    assert!((20.0..80.0).contains(&recul), "à {recul} m derrière l'avion");
    assert!(fantassins[1..].iter().all(|&n| position(&mut a, n).is_some()));
}

/// L'axe du saut : d'ouest en est, à l'est de la piste, sur 500 m.
fn axe() -> (Pos, Pos) {
    (
        Pos { tile: TileId { ix: 148, iy: 6837 }, local: [-300.0, 250.0] },
        Pos { tile: TileId { ix: 148, iy: 6837 }, local: [200.0, 250.0] },
    )
}

/// Le groupe à bord, l'avion part larguer ; rend l'avion et le groupe.
fn part_larguer(a: &mut App) -> (u32, Vec<u32>) {
    let (avion, ..) = aeronef(a, "a400m");
    let groupe = unites(a, None);
    ordonner(a, groupe.clone(), Consigne::Embarquer { vehicule: avion });
    jusqu_a(a, 4000, "le groupe à bord", |a| aeronef(a, "a400m").3.a_pied.len() == 8);
    let (de, fin) = axe();
    ordonner(a, vec![avion], Consigne::Larguer { de, a: fin, quoi: Largage::Passagers });
    (avion, groupe)
}

#[test]
fn les_passagers_sautent_le_long_de_l_axe_et_reprennent_pied() {
    let mut a = monde_de(catalogue(""), 1);
    let (_, groupe) = part_larguer(&mut a);
    let mut sauts: Vec<(u32, u32, Pos)> = Vec::new();
    jusqu_a(&mut a, 40_000, "huit sauts", |a| {
        for p in &a.world().resource::<PlateformesEnVol>().0 {
            if let Voile::Parachutiste(unite) = p.charge
                && !sauts.iter().any(|s| s.0 == unite)
            {
                sauts.push((unite, p.numero, p.de));
            }
        }
        sauts.len() == groupe.len()
    });
    // Un tous les 25 m, là d'où le vent, même faible, le porte sur l'axe ; à bord de son parachute, plus de l'avion.
    let (de, fin) = axe();
    let derive = largages::derive(MeteoLocale::CALME.vent_ms(), 300.0, 6.0);
    for (k, &(unite, parachute, p)) in sauts.iter().enumerate() {
        let v = de.vector_to(p.offset(derive));
        assert!((v[0] - 25.0 * k as f32).abs() < 15.0 && v[1].abs() < 150.0, "saut {k} en {v:?}");
        assert!(porteur(&mut a, unite).is_none_or(|x| x == parachute));
    }
    assert!(de.distance(fin) > 200.0);
    assert_eq!(aeronef(&mut a, "a400m").3.nombre(), 0);
    // 300 m à 6 m/s : au sol en cinquante secondes, tous.
    jusqu_a(&mut a, 1200, "tous au sol", |a| groupe.iter().all(|&n| position(a, n).is_some()));
    for &(unite, _, p) in &sauts {
        let d = position(&mut a, unite).unwrap().distance(p);
        assert!(d < 150.0, "à {d} m du saut");
    }
    // L'avion rentre se poser.
    jusqu_a(&mut a, 40_000, "l'avion posé", |a| aeronef(a, "a400m").1.phase == PhaseVol::Pose);
}

#[test]
fn par_grand_vent_ils_touchent_terre_sur_l_axe() {
    let mut a = monde_de(catalogue(""), 1);
    // 12 m/s vers le nord-est : 850 m de dérive en cinquante secondes.
    commun::meteo(&mut a, MeteoLocale { vent: [24, 24], ..MeteoLocale::CALME });
    let (_, groupe) = part_larguer(&mut a);
    jusqu_a(&mut a, 40_000, "l'avion vide", |a| aeronef(a, "a400m").3.nombre() == 0);
    jusqu_a(&mut a, 1200, "tous au sol", |a| groupe.iter().all(|&n| position(a, n).is_some()));
    let (de, fin) = axe();
    for &n in &groupe {
        let v = de.vector_to(position(&mut a, n).unwrap());
        let sur_l_axe = (-100.0..de.distance(fin) + 100.0).contains(&v[0]) && v[1].abs() < 200.0;
        assert!(sur_l_axe, "{n} au sol à {v:?} du début de l'axe");
    }
}

#[test]
fn personne_ne_saute_sous_des_nuages_trop_bas() {
    let mut a = monde_de(catalogue(""), 1);
    // À 200 m du sol.
    let nuages = MeteoLocale { plafond: 10, ..MeteoLocale::CALME };
    commun::meteo(&mut a, nuages);
    let (avion, _) = part_larguer(&mut a);
    app::avancer_de(&mut a, 60);
    let (_, v, _, _, o) = aeronef(&mut a, "a400m");
    assert!(v.phase == PhaseVol::Pose && matches!(o, OrdreVol::Larguer { .. }), "{v:?} {o:?}");
    assert!(commun::alertes(&a).contains(&(avion, GenreAlerte::PlafondBas)));
    // Ils se lèvent, il décolle ; ils reviennent, il attend en vol avec ses passagers.
    commun::meteo(&mut a, MeteoLocale::CALME);
    jusqu_a(&mut a, 4000, "le décollage", |a| aeronef(a, "a400m").1.phase == PhaseVol::Montee);
    commun::meteo(&mut a, nuages);
    app::avancer_de(&mut a, 6000);
    let (_, v, _, soute, o) = aeronef(&mut a, "a400m");
    assert!(v.en_l_air() && matches!(o, OrdreVol::Larguer { .. }) && soute.nombre() == 8, "{v:?} {o:?}");
    assert!(v.pos.distance(axe().0) < 20_000.0, "il attend près de l'axe : {v:?}");
}

#[test]
fn un_ravitailleur_fait_le_plein_d_un_rafale_en_vol() {
    let mut a = monde_de(catalogue(RAFALE), 1);
    let (avion, ..) = aeronef(&mut a, "a400m");
    let (rafale, ..) = aeronef(&mut a, "rafale-c");
    let circuit = |rayon| {
        let centre = Pos { tile: TileId { ix: 148, iy: 6850 }, local: [0.0, 0.0] };
        Consigne::Patrouiller(Patrouille { centre, rayon, axe: 0, forme: Forme::Cercle })
    };
    ordonner(&mut a, vec![avion], circuit(8000));
    jusqu_a(&mut a, 30_000, "l'A400M en croisière", |a| aeronef(a, "a400m").1.phase == PhaseVol::Croisiere);
    ordonner(&mut a, vec![rafale], circuit(12_000));
    jusqu_a(&mut a, 30_000, "le Rafale en croisière", |a| aeronef(a, "rafale-c").1.phase == PhaseVol::Croisiere);
    // Il lui reste un tiers du réservoir : au-dessus de sa réserve, sous le seuil où il se ravitaille.
    let plein = a.world().resource::<Catalogue>().aeronefs().iter().find(|t| t.id == "rafale-c").unwrap().reservoir;
    let mut q = a.world_mut().query::<(&Aeronef, &mut Reservoir)>();
    q.iter_mut(a.world_mut()).filter(|x| x.0.numero == rafale).for_each(|(_, mut r)| r.0 = plein * 0.35);
    let avant = aeronef(&mut a, "a400m").2;
    jusqu_a(&mut a, 20_000, "au contact", |a| {
        a.world().resource::<EnRavitaillement>().0.get(&rafale).is_some_and(|x| x.contact)
    });
    jusqu_a(&mut a, 12_000, "le plein fait", |a| a.world().resource::<EnRavitaillement>().0.is_empty());
    let r = aeronef(&mut a, "rafale-c").2;
    assert!(r >= plein * 0.97, "il s'arrête à {r} L sur {plein}");
    let donne = avant - aeronef(&mut a, "a400m").2;
    assert!(donne > plein * 0.6, "l'A400M a donné {donne} L");
    // Il reprend sa patrouille : son ordre n'a pas bougé.
    assert!(matches!(aeronef(&mut a, "rafale-c").4, OrdreVol::Patrouiller { .. }));
    let mut q = a.world_mut().query::<(&Aeronef, &Avion)>();
    assert!(q.iter(a.world()).all(|(_, av)| av.vitesse > 50.0));
}

/// Un Rafale en vol, mis à sec à 500 m au-dessus de `p` : son numéro, trois secondes après.
fn a_sec(a: &mut App, p: Pos) -> u32 {
    let (rafale, ..) = aeronef(a, "rafale-c");
    let centre = Pos { tile: TileId { ix: 148, iy: 6850 }, local: [0.0, 0.0] };
    let circuit = Patrouille { centre, rayon: 12_000, axe: 0, forme: Forme::Cercle };
    ordonner(a, vec![rafale], Consigne::Patrouiller(circuit));
    jusqu_a(a, 30_000, "le Rafale en l'air", |a| aeronef(a, "rafale-c").1.hauteur > 200.0);
    let mut q = a.world_mut().query::<(&Aeronef, &mut Vol, &mut Reservoir)>();
    let (_, mut v, mut r) = q.iter_mut(a.world_mut()).find(|x| x.0.numero == rafale).unwrap();
    (v.pos, v.hauteur, v.cap, r.0) = (p, 500.0, 0.0, 0.0);
    app::avancer_de(a, 60);
    rafale
}

#[test]
fn a_sec_le_pilote_s_ejecte_et_attend_au_sol() {
    let mut a = monde_de(catalogue(RAFALE), 1);
    let (p, _) = axe();
    let rafale = a_sec(&mut a, p);
    let voiles = |a: &App| a.world().resource::<PlateformesEnVol>().0.iter().map(|p| p.charge).collect::<Vec<_>>();
    let pilote = a.world().resource::<Catalogue>().id_unite("pilote").unwrap();
    assert_eq!(voiles(&a), [Voile::Ejecte { aeronef: rafale, genre: pilote, rang: 0 }], "une seule fois");
    assert!(commun::alertes(&a).contains(&(rafale, GenreAlerte::EquipageEjecte)));
    assert!(unites(&mut a, Some("pilote")).is_empty(), "pas encore une unité");
    // L'avion s'écrase avant lui ; il touche terre près de là où il l'a quitté, dans un groupe à lui.
    jusqu_a(&mut a, 2000, "le pilote au sol", |a| !unites(a, Some("pilote")).is_empty());
    let mut q = a.world_mut().query::<&Aeronef>();
    assert!(q.iter(a.world()).all(|x| x.numero != rafale));
    let seul = unites(&mut a, Some("pilote"))[0];
    let d = position(&mut a, seul).unwrap().distance(p);
    assert!(d < 150.0, "à {d} m de l'éjection");
    let mut q = a.world_mut().query::<&Unite>();
    let formation = q.iter(a.world()).find(|u| u.numero == seul).unwrap().formation;
    assert_eq!(q.iter(a.world()).filter(|u| u.formation == formation).count(), 1);
    app::avancer_de(&mut a, 40);
    assert!(!commun::alertes(&a).iter().any(|x| x.1 == GenreAlerte::EquipageEjecte), "au sol, l'alerte tombe");
    // Il obéit comme une autre unité.
    ordonner(&mut a, vec![seul], Consigne::Rejoindre { but: p.offset([0.0, 60.0]) });
    app::avancer_de(&mut a, 200);
    assert!(position(&mut a, seul).unwrap().distance(p) != d);
}

/// Au-dessus de la mer (ici, une tile sans données), le pilote est perdu.
#[test]
fn ejecte_en_mer_le_pilote_est_perdu() {
    let mut a = monde_de(catalogue(RAFALE), 1);
    a_sec(&mut a, Pos { tile: TileId { ix: 148, iy: 6845 }, local: [0.0, 0.0] });
    jusqu_a(&mut a, 2000, "sa voile à la mer", |a| a.world().resource::<PlateformesEnVol>().0.is_empty());
    app::avancer_de(&mut a, 40);
    assert!(unites(&mut a, Some("pilote")).is_empty());
}

#[test]
fn deterministe_a_1_et_16_threads() {
    let hash = |threads| {
        let mut a = monde_de(catalogue(""), threads);
        commun::hacher_a_chaque_tick(&mut a);
        part_larguer(&mut a);
        app::avancer_de(&mut a, 12_000);
        commun::hash(&a)
    };
    assert_eq!(hash(1), hash(16));
}

/// Numéro d'un chargement de cet aéronef.
fn chargement(a: &App, genre: &str, id: &str) -> u8 {
    let c = a.world().resource::<Catalogue>();
    let t = c.aeronef(c.id_aeronef(genre).unwrap()).unwrap();
    t.chargements.iter().position(|x| x.id == id).unwrap() as u8
}

/// Ce que le Dash 8 a en soute.
fn emport(a: &mut App) -> Emport {
    let n = aeronef(a, "dash8-q400mr").0;
    let mut q = a.world_mut().query::<(&Aeronef, &Emport)>();
    q.iter(a.world()).find(|(x, _)| x.numero == n).map(|(_, e)| *e).unwrap()
}

/// Ce que les dépôts ont de cette ressource.
fn stock(a: &mut App, id: &str) -> f32 {
    let r = a.world().resource::<Catalogue>().id_ressource(id).unwrap();
    let mut q = a.world_mut().query::<&Depot>();
    q.iter(a.world()).map(|d| d.quantite(r)).sum()
}

#[test]
fn un_bombardier_d_eau_transporte_soute_vide() {
    let mut a = monde_de(catalogue(DASH8), 1);
    let (avion, ..) = aeronef(&mut a, "dash8-q400mr");
    let [eau, transport] = ["eau-20", "transport"].map(|id| chargement(&a, "dash8-q400mr", id));
    let groupe = unites(&mut a, None);
    let missions = |a: &mut App| {
        let mut q = a.world_mut().query::<&MissionFret>();
        q.iter(a.world()).filter(|m| m.0.is_some()).count()
    };
    let mut q = a.world_mut().query::<&Depot>();
    let depot = q.iter(a.world()).map(|d| d.numero).min().unwrap();
    let rations = a.world().resource::<Catalogue>().id_ressource("rations-de-combat").unwrap().0;
    let charger =
        Consigne::Charger { depot, ressource: rations, quantite: 200.0, vers: Destination::ABord, navette: false };
    // Plein de retardant : ni passagers, ni fret.
    assert!(emport(&mut a).nombre > 0);
    ordonner(&mut a, groupe.clone(), Consigne::Embarquer { vehicule: avion });
    ordonner(&mut a, vec![avion], charger);
    app::avancer_de(&mut a, 2400);
    assert_eq!((aeronef(&mut a, "dash8-q400mr").3.nombre(), missions(&mut a)), (0, 0));
    // Le retardant rendu au dépôt, ils montent.
    let avant = stock(&mut a, "retardant");
    ordonner(&mut a, vec![avion], Consigne::Armer { chargement: transport });
    jusqu_a(&mut a, 4000, "la soute démontée", |a| emport(a).chargement == transport);
    assert!(stock(&mut a, "retardant") > avant);
    ordonner(&mut a, groupe.clone(), Consigne::Embarquer { vehicule: avion });
    jusqu_a(&mut a, 4000, "le groupe à bord", |a| aeronef(a, "dash8-q400mr").3.a_pied.len() == 8);
    // Avec eux, pas d'eau.
    ordonner(&mut a, vec![avion], Consigne::Armer { chargement: eau });
    app::avancer_de(&mut a, 100);
    assert_eq!((emport(&mut a).voulu, emport(&mut a).nombre), (transport, 0));
    // Descendus, si ; et l'eau se vide sur place : aucun dépôt ne la reprend.
    ordonner(&mut a, vec![avion], Consigne::Debarquer);
    jusqu_a(&mut a, 40, "la cabine vide", |a| aeronef(a, "dash8-q400mr").3.nombre() == 0);
    ordonner(&mut a, vec![avion], Consigne::Armer { chargement: eau });
    jusqu_a(&mut a, 4000, "de l'eau en soute", |a| emport(a).nombre > 0);
    ordonner(&mut a, vec![avion], Consigne::Armer { chargement: transport });
    app::avancer_de(&mut a, 2);
    let avant = stock(&mut a, "eau-non-potable");
    jusqu_a(&mut a, 60, "l'eau vidée", |a| emport(a).chargement == transport);
    assert!(stock(&mut a, "eau-non-potable") <= avant);
}
