//! Reprise d'un instantané au démarrage.
//!
//! Le monde repart de l'état de l'instantané au lieu du scénario : même tick,
//! même hash d'état. L'heure du tick 0 est recalée par l'appelant
//! ([`crate::meteo::Horloge::reprise`]) : le tick repris est maintenant. Les tiles actives sont lues avant
//! le premier tick (rien ne bouge sur une tile absente), avec leurs zombies et
//! les cases fermées par les constructions bâties ; unités, aéronefs, dépôts,
//! constructions, bombes, feux, corps et compteurs reprennent leurs valeurs.
//!
//! C'est le seul endroit qui écrit les composants de plusieurs plugins, une
//! fois, avant le premier tick : comme une restauration de base de données,
//! qui passe sous l'application. Ensuite chaque plugin reprend la main.

use std::sync::Arc;

use bevy::prelude::*;

use crate::aeronefs::AeronefsEnAttente;
use crate::app::{Tick, TickDeDepart};
use crate::catalogue::Catalogue;
use crate::constructions::{CasesBaties, cases_fermees};
use crate::determinisme::StateHash;
use crate::frappes::{Bilan, BombesEnVol};
use crate::logistique::Depot;
use crate::routes::grille::Grille;
use crate::tiles::{Chargements, Donnees, TileActive, TilesActives, charger, fermer};
use crate::unites::colonne::ProchaineColonne;
use crate::unites::{GroupesEnAttente, Planifications, ProchaineUnite};
use crate::zombies::champs::Champs;
use crate::zombies::chasse::{Abattus, Bruits};
use crate::zombies::feu::Pertes;
use crate::zombies::{ProchainZombie, Zombies};

use super::{Entete, Etat};

/// Instantané à reprendre.
#[derive(Debug)]
pub struct Reprise {
    /// En-tête (tick, hash d'état).
    pub entete: Entete,
    /// État.
    pub etat: Etat,
}

/// Remplace, après tous les autres plugins, ce qu'ils ont posé d'après le scénario.
pub struct ReprisePlugin(pub Arc<Reprise>);

impl Plugin for ReprisePlugin {
    fn build(&self, _app: &mut App) {}

    fn finish(&self, app: &mut App) {
        if let Err(e) = reprendre(app.world_mut(), &self.0) {
            error!("reprise : {e}");
            app.world_mut().write_message(AppExit::error());
        }
    }
}

/// Pose l'état de `r` dans `world`.
pub fn reprendre(world: &mut World, r: &Reprise) -> Result<(), String> {
    let (e, etat) = (&r.entete, &r.etat);
    world.insert_resource(Tick(e.tick));
    world.insert_resource(TickDeDepart(e.tick));
    world.insert_resource(StateHash(e.hash));

    // Tiles actives, lues tout de suite, avec leurs zombies.
    let publication = world.resource::<Donnees>().0.clone();
    for t in &etat.tiles {
        let terrain = charger(publication.as_deref(), t.id)?;
        let entite = world
            .spawn((
                TileActive { id: t.id, terrain: Arc::new(terrain), depuis: t.depuis, requise: t.requise },
                Zombies::repris(t.zombies.clone(), t.sans_place, t.peuplement.clone()),
            ))
            .id();
        world.resource_mut::<TilesActives>().0.insert(t.id, entite);
    }
    world.insert_resource(etat.stocks.clone());
    world.insert_resource(etat.rangees.clone());
    // Champs des zombies sur le terrain repris ; tiles et itinéraires en cours relancés pour leur tick.
    let grille = Grille::new(
        world
            .resource::<TilesActives>()
            .0
            .iter()
            .filter_map(|(id, &x)| world.get::<TileActive>(x).map(|t| (*id, t.terrain.clone())))
            .collect(),
    );
    world.insert_resource(Champs::reprendre(&etat.champs, &grille));
    world.resource::<Planifications>().relancer(&etat.itineraires_en_cours);
    world.resource::<crate::navigation::Routeur>().relancer(&etat.routes_en_cours);
    for &(t, pret_au) in &etat.chargements {
        world.resource_mut::<Chargements>().relancer(publication.clone(), t, pret_au);
    }
    let c = &etat.compteurs;
    world.insert_resource(ProchainZombie(c.prochain_zombie));
    world.insert_resource(ProchaineUnite(c.prochaine_unite));
    world.insert_resource(ProchaineColonne(c.prochaine_colonne));
    world.insert_resource(crate::logistique::ProchainDepot(c.prochain_depot));
    world.insert_resource(Abattus(c.abattus));
    world.insert_resource(Pertes { souffle: c.pertes[0], brules: c.pertes[1], enflammes: c.pertes[2] });
    world.insert_resource(Bilan { larguees: c.bilan[0], explosions: c.bilan[1] });
    world.insert_resource(crate::logistique::Incineres(c.incineres));
    world.insert_resource(Bruits(etat.bruits.clone()));
    world.insert_resource(BombesEnVol(etat.bombes.clone()));
    world.insert_resource(crate::unites::CoupsEnVol(etat.coups.clone()));
    world.insert_resource(crate::largages::PlateformesEnVol(etat.plateformes.clone()));
    world.insert_resource(etat.incendies.clone());
    world.insert_resource(etat.corps.clone());
    world.insert_resource(etat.file_sante.clone());
    world.insert_resource(etat.carte_sanitaire.clone());
    world.insert_resource(crate::zombies::batiments::ZombiesDedans(etat.zombies_dedans.clone()));
    world.insert_resource(GroupesEnAttente(etat.groupes_en_attente.clone()));
    world.insert_resource(etat.organigramme.clone());
    world.insert_resource(etat.nucleaires.clone());
    world.insert_resource(etat.degats.clone());
    world.insert_resource(etat.feux_batiments.clone());
    if let Some(mut d) = world.get_resource_mut::<crate::dissuasion::Dissuasion>() {
        d.missiles = etat.dissuasion.missiles.clone();
        d.tirs = etat.dissuasion.tirs.clone();
    }
    world.insert_resource(AeronefsEnAttente(etat.aeronefs_en_attente.clone()));
    world.insert_resource(crate::navires::NaviresEnAttente(etat.navires_en_attente.clone()));
    world.insert_resource(crate::navires::NumerosNavires(etat.numeros_navires.clone()));
    world.insert_resource(crate::constructions::ConstructionsEnAttente(etat.constructions_en_attente.clone()));

    // Unités : chacune avec les composants qu'elle avait.
    for u in &etat.unites {
        let mut x = world.spawn(u.unite);
        if let Some(v) = u.mobile {
            x.insert(v);
        }
        if let Some(v) = u.ordre {
            x.insert(v);
        }
        if let Some(v) = u.intention {
            x.insert(v);
        }
        if let Some(v) = &u.trajet {
            x.insert(v.clone());
        }
        if let Some(v) = u.mordue {
            x.insert(v);
        }
        if let Some(v) = &u.feu {
            x.insert(v.clone());
        }
        if let Some(v) = u.colonne {
            x.insert(v);
        }
        if let Some(v) = u.a_bord {
            x.insert(v);
        }
        if let Some(v) = u.carburant {
            x.insert(v);
        }
        if let Some(v) = &u.passagers {
            x.insert(v.clone());
        }
        if let Some(v) = &u.cargaison {
            x.insert(v.clone());
        }
        if let Some(v) = u.sante {
            x.insert(v);
        }
        if let Some(v) = u.dedans {
            x.insert(v);
        }
    }
    for a in &etat.aeronefs {
        let vol = (a.aeronef, a.vol, a.reservoir, a.soute.clone(), a.ordre, a.emport, a.mission);
        let mut x = world.spawn((vol, a.pont, a.navette.clone()));
        if let Some(v) = &a.feu {
            x.insert(v.clone());
        }
        if let Some(v) = a.avion {
            x.insert(v);
        }
        if let Some(v) = &a.cargaison {
            x.insert(v.clone());
        }
    }

    for n in &etat.navires {
        let mut x = world.spawn((n.navire, n.ordre, n.cale.clone(), n.trajet.clone()));
        if let Some(v) = n.nage {
            x.insert(v);
        }
        if let Some(v) = n.embarquee {
            x.insert(v);
        }
    }

    // Dépôts : ceux de l'instantané remplacent ceux du scénario.
    let du_scenario: Vec<Entity> = world.query_filtered::<Entity, With<Depot>>().iter(world).collect();
    for x in du_scenario {
        world.despawn(x);
    }
    for d in &etat.depots {
        world.spawn(d.clone());
    }

    // Constructions, et les cases que ferment celles qui sont bâties.
    let mut baties = CasesBaties::default();
    let mut a_fermer: Vec<(bool, Vec<(beta1_common::geo::TileId, usize)>)> = Vec::new();
    {
        let catalogue = world.resource::<Catalogue>();
        for c in etat.constructions.iter().filter(|c| c.batie()) {
            if let Some(f) = catalogue.construction(c.genre).and_then(|t| cases_fermees(c, t)) {
                a_fermer.push(f);
            }
        }
    }
    for c in &etat.constructions {
        world.spawn(c.clone());
    }
    for (vue, cases) in a_fermer {
        for (tile, k) in cases {
            baties.0.insert((tile, k));
            let Some(&x) = world.resource::<TilesActives>().0.get(&tile) else { continue };
            if let Some(mut t) = world.get_mut::<TileActive>(x) {
                fermer(Arc::make_mut(&mut t.terrain), &[k as u32], vue);
            }
        }
    }
    world.insert_resource(baties);
    info!(
        "reprise du tick {} : {} tiles, {} unités, {} aéronefs, {} navires, {} constructions",
        e.tick,
        etat.tiles.len(),
        etat.unites.len(),
        etat.aeronefs.len(),
        etat.navires.len(),
        etat.constructions.len()
    );
    Ok(())
}
