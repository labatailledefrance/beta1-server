//! Hash d'état (A-12) : même valeur quel que soit le nombre de threads, ce
//! que la CI vérifie à 1 et 16 threads.
//!
//! C'est une **chaîne** : chaque calcul repart du précédent, comme un checksum de réplication
//! vérifié à chaque transaction, si bien qu'une divergence passagère se voit encore à la fin.
//! Le test de déterminisme et les tests le calculent à chaque tick ([`PeriodeHash`] par
//! défaut) ; en partie, il ne l'est qu'à la période des instantanés, seuls à le lire : à
//! chaque tick, il coûtait plus que tout le reste de la phase Sortie.
//!
//! Il part du hash du catalogue et de l'identifiant de la publication de
//! tiles : deux serveurs aux mods ou aux données différents n'ont jamais le
//! même hash d'état. Chaque plugin y versera son état, dans un ordre
//! fixe (entités triées par identifiant, jamais par ordre d'itération).

use bevy::prelude::*;
use bevy::tasks::{ComputeTaskPool, ParallelSlice};

use beta1_common::geo::Pos;
use beta1_common::rng::hash3;

use crate::aeronefs::avion::Avion;
use crate::aeronefs::navette::NavetteLargage;
use crate::aeronefs::pont::SurPont;
use crate::aeronefs::{Aeronef, Emport, MissionFret, OrdreVol, Reservoir, Soute, Vol};
use crate::app::{Phase, Tick};
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::corps::Corps;
use crate::frappes::BombesEnVol;
use crate::incendies::Incendies;
use crate::logistique::{Cargaison, Depot};
use crate::meteo::Meteo;
use crate::navires::{Cale, Embarquee, Nage, Navire, OrdreNavire};
use crate::tiles::{Donnees, TilesActives};
use crate::unites::{ABord, Colonne, Feu, Mobile, Mordue, Ordre, Trajet, Unite};
use crate::vehicules::{Carburant, Passagers};
use crate::zombies::{Stocks, Zombies};

/// Ce que le hash lit d'une unité.
type EtatUnite = (
    &'static Unite,
    &'static Mobile,
    &'static Ordre,
    &'static Trajet,
    Option<&'static Mordue>,
    Option<&'static Feu>,
    Option<&'static Colonne>,
    Option<&'static Cargaison>,
    Option<&'static crate::unites::Dedans>,
);

/// Ce que le hash lit de la santé et des bâtiments occupés.
type Sanitaire<'w, 's> = (
    Query<'w, 's, (&'static Unite, &'static crate::sante::Sante)>,
    Res<'w, crate::sante::FileSante>,
    Res<'w, crate::sante::CarteSanitaire>,
    Res<'w, crate::zombies::batiments::ZombiesDedans>,
);

/// Ce que le hash lit d'un aéronef.
/// Feux, explosions nucléaires, dégâts des bâtiments, dissuasion.
type Feux<'w> = (
    Res<'w, Incendies>,
    Res<'w, crate::nucleaire::Nucleaires>,
    Res<'w, crate::nucleaire::Degats>,
    Res<'w, crate::feu_batiments::FeuxBatiments>,
    Res<'w, crate::dissuasion::Dissuasion>,
);

type EtatNavire = (
    &'static Navire,
    Option<&'static Nage>,
    Option<&'static Embarquee>,
    &'static OrdreNavire,
    &'static Cale,
    &'static crate::navigation::RouteMer,
);

type EtatAeronef = (
    &'static Aeronef,
    &'static Vol,
    &'static Reservoir,
    &'static Soute,
    &'static OrdreVol,
    &'static Emport,
    Option<&'static Avion>,
    &'static MissionFret,
    Option<&'static Cargaison>,
    (&'static SurPont, &'static NavetteLargage, Option<&'static Feu>),
);

/// Personnes ou unités hachées par paquet, en parallèle : une taille fixe, pour que le hash ne
/// dépende pas du nombre de threads.
const PAQUET: usize = 1024;

/// Ensemble du calcul du hash d'état (en phase Sortie).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hachage;

/// Hash de l'état, mis à jour à la fin de chaque tick où il est calculé ([`PeriodeHash`]).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateHash(pub u64);

/// Ticks entre deux calculs du hash d'état : 1, chaque tick, par défaut ; en partie, la
/// période des instantanés, qui le lisent (le calcul tombe sur leurs ticks).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeriodeHash(pub u64);

impl Default for PeriodeHash {
    fn default() -> Self {
        PeriodeHash(1)
    }
}

fn au_tick_de_hash(tick: Res<Tick>, periode: Res<PeriodeHash>) -> bool {
    tick.0.is_multiple_of(periode.0.max(1))
}

/// Plugin du hash d'état ; demande les ressources [`Catalogue`] et [`Donnees`].
pub struct DeterminismePlugin;

impl Plugin for DeterminismePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<StateHash>()
            .init_resource::<PeriodeHash>()
            .add_systems(FixedUpdate, hacher.in_set(Phase::Sortie).in_set(Hachage).run_if(au_tick_de_hash));
    }

    fn finish(&self, app: &mut App) {
        let catalogue = app.world().resource::<Catalogue>().hash_court();
        let publication = match &app.world().resource::<Donnees>().0 {
            Some(p) => u64::from_le_bytes(blake3::hash(p.id.as_bytes()).as_bytes()[..8].try_into().unwrap_or([0; 8])),
            None => 0,
        };
        app.insert_resource(StateHash(hash3(catalogue, publication, 0)));
    }
}

#[allow(clippy::too_many_arguments)]
fn hacher(
    tick: Res<Tick>,
    actives: Res<TilesActives>,
    (stocks, rangees): (Res<Stocks>, Res<crate::zombies::rangees::Rangees>),
    zombies: Query<&Zombies>,
    unites: Query<EtatUnite>,
    a_bord: Query<(&Unite, &ABord)>,
    aeronefs: Query<EtatAeronef>,
    vehicules: Query<(&Unite, &Carburant, &Passagers)>,
    depots: Query<&Depot>,
    meteo: Res<Meteo>,
    (bombes, plateformes, navires, coups): (
        Res<BombesEnVol>,
        Res<crate::largages::PlateformesEnVol>,
        Query<EtatNavire>,
        Res<crate::unites::CoupsEnVol>,
    ),
    (incendies, nucleaires, degats, feux_bati, dissuasion): Feux,
    constructions: Query<&Construction>,
    (corps, organigramme): (Res<Corps>, Res<crate::commandement::Organigramme>),
    (santes, file, carte, dedans): Sanitaire,
    mut hash: ResMut<StateHash>,
) {
    let mut h = hash3(hash.0, tick.0, actives.0.len() as u64);
    // Prévision en vigueur : une entrée, comme un ordre.
    h = hash3(h, meteo.run() as u64, 0);
    // Tiles inertes : empreinte d'ensemble des compteurs, tenue à jour à chaque écriture.
    h = hash3(h, stocks.total(), stocks.empreinte());
    // Tiles désactivées : empreinte d'ensemble des rangées, tenue à jour de même.
    h = hash3(h, rangees.len() as u64, rangees.empreinte());
    let h_zombies = || {
        let _m = crate::mesure!("hacher:zombies");
        let mut h = 1u64;
        for (t, &e) in &actives.0 {
            h = hash3(h, t.ix as u32 as u64, t.iy as u32 as u64);
            let Ok(z) = zombies.get(e) else { continue };
            h = hash3(h, z.liste.len() as u64, z.sans_place as u64);
            if let Some(p) = &z.peuplement {
                h = hash3(h ^ p.graine, u64::from(p.lus) << 32 | u64::from(p.place), u64::from(p.a_placer));
                h = hash3(h, p.ranges.len() as u64, p.degages.len() as u64);
            }
            for zombie in &z.liste {
                let position = (zombie.local[0].to_bits() as u64) << 32 | zombie.local[1].to_bits() as u64;
                h = hash3(h ^ position, zombie.id as u64, zombie.cap.to_bits() as u64);
                if zombie.etat != crate::zombies::Etat::Errance {
                    h = hash3(h, zombie.etat as u64, 0);
                    h = hash3(h ^ pos_bits(zombie.but), zombie.alerte, zombie.fin);
                }
                if zombie.brule != 0 {
                    h = hash3(h, zombie.brule, 1);
                }
            }
        }
        h
    };
    let h_unites = || {
        let _m = crate::mesure!("hacher:unites");
        let mut h = 2u64;
        // Unités, par numéro (jamais dans l'ordre d'itération).
        let mut u: Vec<_> = unites.iter().collect();
        u.sort_unstable_by_key(|(u, ..)| u.numero);
        h = hash3(h, u.len() as u64, 0);
        let parts = u.par_chunk_map(ComputeTaskPool::get(), PAQUET, |k, c| {
            let mut h = hash3(k as u64, 0x554e_4954, 0);
            for &(u, m, o, t, mordue, feu, colonne, cargaison, dedans) in c {
                if let Some(d) = dedans {
                    h = hash3(h ^ d.batiment, d.tile.ix as u32 as u64, d.tile.iy as u32 as u64);
                }
                if let Some(c) = cargaison {
                    for (r, q) in c.tout() {
                        h = hash3(h, u64::from(r.0) | 1 << 32, q.to_bits() as u64);
                    }
                    h = hash3(h, c.transfert.0, c.transfert.1.to_bits() as u64);
                }
                if let Some(c) = colonne {
                    h = hash3(h, u64::from(c.numero), u64::from(c.rang));
                }
                if let Some(f) = feu {
                    h = hash3(h, f.tourelle.to_bits() as u64, f.armes.len() as u64);
                    for a in &f.armes {
                        h = hash3(h ^ a.attente.to_bits() as u64, u64::from(a.rafale), a.total);
                        for &n in &a.munitions {
                            h = hash3(h, u64::from(n), 0);
                        }
                        h = hash3(
                            h,
                            a.cible.map_or(u64::MAX, |(_, id)| u64::from(id)),
                            a.dernier | u64::from(a.tires) << 48,
                        );
                    }
                }
                if let Some(x) = mordue {
                    h = hash3(h, x.depuis, x.au);
                }
                h = hash3(h, t.pas.len() as u64, u64::from(t.echec) | u64::from(t.pour.is_some()) << 1);
                h = hash3(h, t.reste.to_bits() as u64, t.detour_apres);
                if let Some(p) = t.pas.front() {
                    h = hash3(h, pos_bits(p.pos), p.vitesse.to_bits() as u64);
                }
                h = hash3(h ^ pos_bits(m.pos), u64::from(u.numero), m.cap.to_bits() as u64);
                h = hash3(h, u64::from(u.formation), u64::from(u.rang) | u64::from(u.genre.0) << 16);
                h = match *o {
                    Ordre::Tenir => hash3(h, 0, 0),
                    Ordre::Rejoindre { but } => hash3(h, 1, pos_bits(but)),
                    Ordre::Embarquer { vehicule, but } => hash3(h, 2 | u64::from(vehicule) << 8, pos_bits(but)),
                    Ordre::Batir { zone, rayon, chantier, but } => {
                        let h = hash3(h, 3 | chantier.map_or(u64::MAX << 8, |n| u64::from(n) << 8), pos_bits(zone));
                        hash3(h, but.map_or(u64::MAX, pos_bits), u64::from(rayon.to_bits()))
                    }
                    Ordre::Approvisionner { zone, depot, etape, but, depuis } => {
                        let h = hash3(
                            h ^ pos_bits(zone),
                            10 | depot.map_or(u64::MAX << 8, |n| u64::from(n) << 8),
                            etape as u64,
                        );
                        hash3(h, but.map_or(u64::MAX, pos_bits), depuis)
                    }
                    Ordre::Decontaminer { zone, but } => hash3(h ^ pos_bits(zone), 6, but.map_or(u64::MAX, pos_bits)),
                    Ordre::Incinerer { site, etape, but, depuis } => {
                        let h = hash3(h, 9 | u64::from(site) << 8, etape as u64);
                        hash3(h, but.map_or(u64::MAX, pos_bits), depuis)
                    }
                    Ordre::Entrer { batiment, but, .. } => hash3(h ^ batiment, 7, pos_bits(but)),
                    Ordre::MissionDeFeu { centre, rayon, coups, depuis } => hash3(
                        h ^ pos_bits(centre),
                        8 | u64::from(coups) << 8 | u64::from(rayon.to_bits()) << 24,
                        depuis,
                    ),
                    Ordre::Ravitailler { groupe, depot, etape, but, depuis } => {
                        let h = hash3(h, 5 | u64::from(depot) << 8, u64::from(groupe) | (etape as u64) << 32);
                        hash3(h, but.map_or(u64::MAX, pos_bits), depuis)
                    }
                    Ordre::Charger { depot, ressource, quantite, vers, etape, but, depuis, navette } => {
                        let (genre, cible) = match vers {
                            beta1_common::protocol::Destination::Depot(n) => (0, u64::from(n)),
                            beta1_common::protocol::Destination::Point(p) => (1, pos_bits(p)),
                            beta1_common::protocol::Destination::Unite(n) => (2, u64::from(n)),
                        };
                        let h = hash3(
                            h,
                            4 | u64::from(depot) << 8,
                            u64::from(ressource.0) | (etape as u64) << 16 | genre << 24,
                        );
                        let h = hash3(h, cible, quantite.to_bits() as u64);
                        hash3(h, but.map_or(u64::MAX, pos_bits), depuis ^ u64::from(navette) << 63)
                    }
                };
            }
            h
        });
        for x in parts {
            h = hash3(h, x, 0);
        }
        h
    };
    let h_sante = || {
        let _m = crate::mesure!("hacher:sante");
        let mut h = 3u64;
        // Zombies entrés dans les bâtiments occupés, par bâtiment.
        for ((t, b), z) in &dedans.0 {
            h = hash3(h ^ b, t.ix as u32 as u64 | (t.iy as u32 as u64) << 32, z.len() as u64);
            for g in z {
                h = hash3(h, u64::from(g.0), 0x5a44);
            }
        }
        // Santé des personnes, au sol ou à bord, par numéro ; événements en attente, carte sanitaire.
        let mut v: Vec<_> = santes.iter().collect();
        v.sort_unstable_by_key(|(u, _)| u.numero);
        h = hash3(h, v.len() as u64, 0x5341_4e54);
        let parts = v.par_chunk_map(ComputeTaskPool::get(), PAQUET, |k, c| {
            c.iter().fold(hash3(k as u64, 0x5341_4e54, 0), |h, (u, s)| {
                crate::sante::hacher(hash3(h, u64::from(u.numero), 0), s)
            })
        });
        for x in parts {
            h = hash3(h, x, 0);
        }
        for &(c, p) in &file.pertes {
            h = hash3(h ^ pos_bits(p.pos) ^ c, u64::from(p.numero), u64::from(p.formation) | u64::from(p.rang) << 32);
        }
        for (&n, &k) in &file.abattus {
            h = hash3(h, u64::from(n), u64::from(k));
        }
        for &(n, g) in &file.blesses {
            h = hash3(h, u64::from(n), u64::from(g));
        }
        for e in &file.eclats {
            h = hash3(h ^ pos_bits(e.pos) ^ e.tick, e.rayon.to_bits() as u64, e.tirage);
        }
        for (t, cases) in &carte.tiles {
            h = hash3(h, t.ix as u32 as u64, t.iy as u32 as u64);
            for x in cases {
                h = hash3(h, x.to_bits() as u64, 0);
            }
        }
        h
    };
    let h_a_bord = || {
        let _m = crate::mesure!("hacher:a_bord");
        let mut h = 4u64;
        // Unités à bord, par numéro.
        let mut b: Vec<_> = a_bord.iter().map(|(u, x)| (u.numero, x.vehicule)).collect();
        b.sort_unstable();
        h = hash3(h, b.len() as u64, 0);
        for (u, v) in b {
            h = hash3(h, u64::from(u), u64::from(v));
        }
        h
    };
    let h_aeronefs = || {
        let _m = crate::mesure!("hacher:aeronefs");
        let mut h = 5u64;
        // Aéronefs, par numéro.
        let mut a: Vec<_> = aeronefs.iter().collect();
        a.sort_unstable_by_key(|(a, ..)| a.numero);
        h = hash3(h, a.len() as u64, 0);
        for (a, v, r, s, o, e, avion, mission, cargaison, (pont, navette, feu)) in a {
            let armement = u64::from(e.nombre) | u64::from(e.chargement) << 16 | u64::from(e.voulu) << 24;
            h = hash3(h, armement, pont.0.map_or(0, |p| u64::from(p.navire) << 8 | u64::from(p.spot) | 1 << 40));
            for x in feu.iter().flat_map(|f| &f.armes) {
                h = x.munitions.iter().fold(hash3(h, x.dernier, x.total), |h, &m| hash3(h, u64::from(m), 0));
            }
            if let Some(n) = &navette.0 {
                let drapeaux = n.etape as u64 | u64::from(n.parti) << 8 | u64::from(n.demande) << 9;
                h = hash3(h ^ pos_bits(n.de), pos_bits(n.a), u64::from(n.depot) | drapeaux << 32);
                h = hash3(h, n.depuis, u64::from(n.suivante) | (n.ressources.len() as u64) << 16);
                h = n.ressources.iter().fold(h, |h, r| hash3(h, u64::from(r.0), 1));
            }
            // Fret d'un avion de transport : mission et cargaison.
            if let Some(m) = mission.0 {
                h = hash3(h ^ pos_bits(m.but), u64::from(m.depot) | u64::from(m.ressource.0) << 32, m.etape as u64);
                h = hash3(h, m.quantite.to_bits() as u64 | u64::from(m.parti) << 32, m.depuis);
                h = match m.vers {
                    beta1_common::protocol::Destination::Depot(n) => hash3(h, 1, u64::from(n)),
                    beta1_common::protocol::Destination::Point(p) => hash3(h, 2, pos_bits(p)),
                    beta1_common::protocol::Destination::Unite(n) => hash3(h, 3, u64::from(n)),
                };
            }
            if let Some(c) = cargaison {
                for (r, q) in c.tout() {
                    h = hash3(h, u64::from(r.0) | 1 << 32, q.to_bits() as u64);
                }
                h = hash3(h, c.transfert.0, c.transfert.1.to_bits() as u64);
            }
            if let Some(x) = avion {
                h = hash3(h ^ pos_bits(x.base), x.vitesse.to_bits() as u64, x.roulage.map_or(0, |r| r as u64 + 1));
                let piste = |r: Option<beta1_common::piste::RefPiste>| {
                    r.map_or(0, |r| {
                        pos_bits(beta1_common::geo::Pos { tile: r.tile, local: [0.0; 2] }) ^ u64::from(r.rang) << 48
                    })
                };
                h = hash3(h ^ piste(x.base_piste), piste(x.piste), x.emplacement.map_or(0, |e| u64::from(e) + 1));
                if let Some(d) = x.demande {
                    h = hash3(h ^ piste(Some(d.piste)), d.depuis, u64::from(d.atterrissage));
                }
                if let Some(t) = x.taxi {
                    let fin = t.cap.map_or(0, |c| u64::from(c.to_bits()) + 1);
                    h = hash3(h ^ pos_bits(t.etapes[0]), pos_bits(t.etapes[1]), u64::from(t.suivante) | fin << 8);
                }
                if let Some((b, r)) = x.destination {
                    h = hash3(h ^ pos_bits(b), piste(Some(r)), 0);
                }
                h = hash3(h, u64::from(x.bloque), 0);
                if let Some(ap) = x.approche {
                    h = hash3(h ^ pos_bits(ap.seuil), pos_bits(ap.but), u64::from(ap.finale));
                    h = hash3(h ^ piste(Some(ap.piste)), ap.arrivee.map_or(0, |a| a + 1), 0);
                }
                if let Some(f) = x.frappe {
                    h = hash3(h ^ pos_bits(f.de), pos_bits(f.a), u64::from(f.larguees) | u64::from(f.sur_axe) << 16);
                }
                if let Some(c) = x.attente {
                    h = hash3(h, pos_bits(c), 0);
                }
            }
            h = hash3(h ^ pos_bits(v.pos), u64::from(a.numero) | u64::from(a.genre.0) << 32, v.phase as u64);
            h = hash3(h ^ (v.hauteur.to_bits() as u64) << 32 | v.cap.to_bits() as u64, r.0.to_bits() as u64, 0);
            h = hash3(h, (v.vitesse[0].to_bits() as u64) << 32 | v.vitesse[1].to_bits() as u64, v.vz.to_bits() as u64);
            if let Some((c, but)) = v.poser {
                h = hash3(h, pos_bits(c), pos_bits(but));
            }
            h = match *o {
                OrdreVol::Tenir => hash3(h, 0, 0),
                OrdreVol::Poser { but } => hash3(h, 1, pos_bits(but)),
                OrdreVol::Debarquer => hash3(h, 2, 0),
                OrdreVol::Patrouiller { circuit, depart } => {
                    let forme = matches!(circuit.forme, beta1_common::protocol::Forme::Huit) as u64;
                    let r = u64::from(circuit.rayon) | u64::from(circuit.axe) << 16 | forme << 24;
                    hash3(hash3(h, 3, pos_bits(circuit.centre)), r, u64::from(depart.to_bits()))
                }
                OrdreVol::Frapper { de, a } => hash3(h, 4 ^ pos_bits(de), pos_bits(a)),
                OrdreVol::Larguer { de, a } => hash3(h, 5 ^ pos_bits(de), pos_bits(a)),
                OrdreVol::Apponter { navire } => hash3(h, 6, u64::from(navire)),
            };
            h = hash3(h, u64::from(v.avance.to_bits()), 0);
            h = hash3(h, s.0.len() as u64, 0);
            for &p in &s.0 {
                h = hash3(h, u64::from(p), 0);
            }
        }
        h
    };
    let h_navires = || {
        let _m = crate::mesure!("hacher:navires");
        let mut h = 6u64;
        // Navires, par numéro : à flot (position, marche, circuit) ou à bord d'un autre.
        let mut n: Vec<_> = navires.iter().collect();
        n.sort_unstable_by_key(|(x, ..)| x.numero);
        h = hash3(h, n.len() as u64, 0);
        for (x, nage, embarquee, o, cale, trajet) in n {
            h = hash3(h, trajet.pas.len() as u64, trajet.pas.front().map_or(0, |p| pos_bits(p.pos)));
            for &(r, q) in &cale.stocks {
                h = hash3(h, u64::from(r.0), u64::from(q.to_bits()));
            }
            h = hash3(h, u64::from(x.numero) | u64::from(x.genre.0) << 32, embarquee.map_or(0, |e| u64::from(e.0) + 1));
            if let Some(v) = nage {
                h = hash3(h ^ pos_bits(v.pos), u64::from(v.cap.to_bits()) << 32 | u64::from(v.vitesse.to_bits()), 0);
                h = hash3(h, u64::from(v.echoue), u64::from(v.avance.to_bits()));
            }
            h = match *o {
                OrdreNavire::Tenir => hash3(h, 0, 0),
                OrdreNavire::Rejoindre { but } => hash3(h, 1, pos_bits(but)),
                OrdreNavire::Debarquer => hash3(h, 2, 0),
                OrdreNavire::Navette(v) => {
                    hash3(hash3(h, 4, pos_bits(v.plage)), u64::from(v.navire) | (v.etape as u64) << 32, v.depuis)
                }
                OrdreNavire::Patrouiller { circuit, depart } => {
                    let forme = matches!(circuit.forme, beta1_common::protocol::Forme::Huit) as u64;
                    let r = u64::from(circuit.rayon) | u64::from(circuit.axe) << 16 | forme << 24;
                    hash3(hash3(h, 3, pos_bits(circuit.centre)), r, u64::from(depart.to_bits()))
                }
            };
        }
        h
    };
    let h_vehicules = || {
        let _m = crate::mesure!("hacher:vehicules");
        let mut h = 7u64;
        // Véhicules terrestres, par numéro : carburant et passagers.
        let mut v: Vec<_> = vehicules.iter().collect();
        v.sort_unstable_by_key(|(u, ..)| u.numero);
        h = hash3(h, v.len() as u64, 0);
        for (u, c, p) in v {
            let drapeaux = u64::from(p.debarquer) | u64::from(c.au_plein) << 1;
            h = hash3(h, u64::from(u.numero) | drapeaux << 32, c.litres.to_bits() as u64);
            h = hash3(h, p.liste.len() as u64, p.sortants.len() as u64);
            for &x in p.liste.iter().chain(&p.sortants) {
                h = hash3(h, u64::from(x), 0);
            }
        }
        h
    };
    let h_depots = || {
        let _m = crate::mesure!("hacher:depots");
        let mut h = 8u64;
        // Dépôts, par rang.
        let mut d: Vec<&Depot> = depots.iter().collect();
        d.sort_unstable_by_key(|d| d.numero);
        for d in d {
            h = hash3(h, u64::from(d.numero), u64::from(d.mairie) | u64::from(d.libre) << 1);
            if let Some(n) = d.navire {
                h = hash3(h, u64::from(n), pos_bits(d.pos));
            }
            if let Some(f) = d.four {
                h = hash3(h, u64::from(f.site), f.progres.to_bits() as u64);
            }
            for (r, q) in &d.stocks {
                h = hash3(h, u64::from(d.numero) | u64::from(r.0) << 32, q.to_bits() as u64);
            }
        }
        h
    };
    let h_feux = || {
        let _m = crate::mesure!("hacher:bombes_feux");
        let mut h = 9u64;
        // Bombes en vol, dans leur ordre.
        h = hash3(h, bombes.0.len() as u64, 0);
        for b in &bombes.0 {
            h = hash3(h ^ pos_bits(b.pos), b.impact, b.id);
            h = hash3(h ^ pos_bits(b.de), u64::from(b.numero) | u64::from(b.tireur) << 32, b.largage);
            h = hash3(h, b.hauteur.to_bits() as u64, u64::from(b.balistique));
        }
        // Coups de tir direct en vol, dans l'ordre de leur départ.
        h = hash3(h, coups.0.len() as u64, 2);
        for c in &coups.0 {
            h = hash3(h ^ pos_bits(c.impact), c.arrivee, c.depart);
            h = hash3(h, u64::from(c.tireur) | u64::from(c.tirages) << 32, c.rang);
            let drapeaux = u64::from(c.touche) | u64::from(c.incendiaire) << 1;
            h = hash3(h ^ pos_bits(Pos { tile: c.cible.0, local: [0.0; 2] }), u64::from(c.cible.1), drapeaux);
            h = hash3(h, c.rayon.to_bits() as u64, 3);
        }
        // Plateformes sous voile, dans leur ordre.
        h = hash3(h, plateformes.0.len() as u64, 1);
        for p in &plateformes.0 {
            h = hash3(h ^ pos_bits(p.pos), p.arrivee, u64::from(p.numero) | u64::from(p.ressource.0) << 32);
            h = hash3(h, p.quantite.to_bits() as u64, u64::from(p.cap) | u64::from(p.plateforme.0) << 8);
        }
        // Feux, par tile : cases en feu, cases brûlées.
        h = hash3(h, incendies.nb_tiles() as u64, incendies.allumees);
        h = hash3(h, incendies.programmes() as u64, 2);
        for (t, f) in incendies.iter() {
            h = hash3(h, t.ix as u32 as u64, t.iy as u32 as u64);
            h = hash3(h, u64::from(f.nb_en_feu), u64::from(f.nb_brulees));
            for (i, m) in f.en_feu.mots().chain(f.brulees.mots()) {
                h = hash3(h, i as u64, m);
            }
        }
        // Explosions nucléaires, dégâts et feu des bâtiments (G-05), dissuasion.
        for x in &nucleaires.0 {
            h = hash3(h ^ pos_bits(x.pos), x.tick, x.graine);
            h = hash3(h, u64::from(x.kt.to_bits()) | u64::from(x.hauteur.to_bits()) << 32, u64::from(x.z.to_bits()));
        }
        h = hash3(h, degats.tiles.len() as u64, degats.version);
        for (t, d) in &degats.tiles {
            h = hash3(h, t.ix as u32 as u64 | (t.iy as u32 as u64) << 32, d.version);
            h = d.etats.iter().chain(&d.feux).fold(h, |h, &e| hash3(h, u64::from(e), 4));
        }
        h = hash3(h, feux_bati.en_feu, feux_bati.brules);
        h = hash3(h, dissuasion.missiles.iter().fold(0, |a, &m| a * 131 + u64::from(m)), dissuasion.tirs.len() as u64);
        for t in &dissuasion.tirs {
            h = hash3(h, t.depart, t.arrivee ^ u64::from(t.snle) << 56);
        }
        h
    };
    let h_corps = || {
        let _m = crate::mesure!("hacher:corps");
        let mut h = 10u64;
        // Corps, par tile et par case.
        h = hash3(h, corps.tiles.len() as u64, corps.tombes);
        for (t, c) in &corps.tiles {
            h = hash3(h, t.ix as u32 as u64, t.iy as u32 as u64);
            h = hash3(h, c.cases.len() as u64, c.version);
            for (&k, &n) in &c.cases {
                h = hash3(h, u64::from(k), u64::from(n));
            }
        }
        h
    };
    let h_reste = || {
        let _m = crate::mesure!("hacher:constructions");
        let mut h = 11u64;
        // Organigramme (D-01) : formations, consignes, unités à l'ordre propre.
        h = hash3(h, organigramme.empreinte(), 3);
        // Constructions, par numéro : chantiers et constructions bâties (leurs cases fermées en découlent).
        let mut c: Vec<&Construction> = constructions.iter().collect();
        c.sort_unstable_by_key(|c| c.numero);
        h = hash3(h, c.len() as u64, 0);
        for c in c {
            let etat =
                u64::from(c.genre.0) | u64::from(c.cap) << 16 | u64::from(c.niveau) << 24 | u64::from(c.drapeaux) << 32;
            h = hash3(h ^ pos_bits(c.pos), u64::from(c.numero), etat);
            h = hash3(h, u64::from(c.travail), u64::from(c.presents));
            if let Some(r) = c.piste {
                h = hash3(h, r.tile.ix as u32 as u64 | (r.tile.iy as u32 as u64) << 32, u64::from(r.rang));
            }
            for (r, q) in &c.manque {
                h = hash3(h, u64::from(r.0), q.to_bits() as u64);
            }
        }
        h
    };
    // Sections indépendantes, calculées en parallèle, combinées dans un ordre fixe.
    let sections: [&(dyn Fn() -> u64 + Sync); 11] = [
        &h_zombies,
        &h_unites,
        &h_sante,
        &h_a_bord,
        &h_aeronefs,
        &h_navires,
        &h_vehicules,
        &h_depots,
        &h_feux,
        &h_corps,
        &h_reste,
    ];
    let empreintes: Vec<u64> = ComputeTaskPool::get().scope(|s| {
        for f in sections {
            s.spawn(async move { f() });
        }
    });
    for (k, e) in empreintes.into_iter().enumerate() {
        h = hash3(h, e, k as u64);
    }
    hash.0 = h;
}

/// Une position en 64 bits : tile et position locale.
pub fn pos_bits(p: beta1_common::geo::Pos) -> u64 {
    let tile = hash3(p.tile.ix as u32 as u64, p.tile.iy as u32 as u64, 0);
    tile ^ ((p.local[0].to_bits() as u64) << 32 | p.local[1].to_bits() as u64)
}
