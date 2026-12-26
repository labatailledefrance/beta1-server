//! Colons dans les rues (A-14, A-15) : ceux qu'on voit marcher dehors, dans les tiles sûres près d'un joueur.
//!
//! Un colon vit dans le dossier de son logement ([`crate::colons`]). Ses sorties ([`journee`]) se retrouvent d'après son
//! numéro, le jour et l'heure : il va travailler avec son équipe, chercher ses provisions à la mairie, voir un voisin.
//! Toutes les minutes, les départs des tiles proches d'une vue sont tirés un peu d'avance ; leur chemin, par les rues,
//! se calcule en tâche de fond, et part aux clients avec l'heure du départ : ils animent le reste.
//!
//! Rien de tout cela ne fait partie du monde simulé, et rien n'en dépend : hors de l'état et de son hash, sans attendre
//! un calcul. Un aller-retour ne change rien au dossier (P-05), et où l'on ne regarde pas, il ne coûte rien : comme un
//! cache rempli à la demande. Avec des zombies à côté, personne ne sort.

mod journee;

use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::catalogue::{IdItineraire, Journee, ReglesColons, ReglesSante};
use beta1_common::geo::{Pos, TileId};
use beta1_common::heure::{jour_legal, minuit};
use beta1_common::protocol::{
    MAX_PASSANTS_TILE, MAX_POINTS_TRAJET, Passant, PassantsTile, RAYON_PASSANTS, Sortie, Trajet,
};

use crate::app::{Phase, ScenarioEnCours, Tick, secondes, ticks_de};
use crate::calculs::{Calcul, Ouvriers};
use crate::catalogue::Catalogue;
use crate::colons::{Cle, Colon, Colonies, Mairies, metier};
use crate::lieux::Lieux;
use crate::meteo::Horloge;
use crate::reseau::itineraires::simplifier;
use crate::reseau::{ParTile, SharedRes, etat::Vues};
use crate::routes::itineraire::Pas;
use crate::routes::{Reseau, Routes};
use crate::zombies::presence::Presence;
use journee::Trajets;

/// Période du suivi (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Les départs se tirent jusqu'à ce temps d'avance (ms), et de nouveau quand il n'en reste que [`RESERVE`] : de quoi
/// calculer leur chemin et l'envoyer avant.
const AVANCE: i64 = 90_000;
const RESERVE: i64 = 30_000;
/// Quand un joueur arrive, on cherche qui est déjà dehors parmi ceux partis depuis moins longtemps que cela (ms).
const DEJA_DEHORS: i64 = 3_600_000;
/// Une tile suivie le reste jusqu'à cette distance de plus (m, P-05) : un léger mouvement de caméra n'y change rien.
const HYSTERESIS: f32 = 100.0;
/// Du centre d'une tile à son coin (m).
const COIN: f32 = 710.0;
/// D'une porte à la rue, au plus (m).
const RAYON_RUE: f64 = 300.0;
/// Un lieu plus loin de la rue que cela (m) : on s'arrête à son entrée, sur la rue.
const PERRON: f32 = 60.0;
/// Un chemin plus long que cela (m) ne se fait pas à pied : on reste chez soi.
const TROP_LOIN: f32 = 9_000.0;

/// Colons dehors de chaque tile suivie, avec leur version.
#[derive(Resource, Debug, Clone, Default)]
pub struct Passants(pub Arc<ParTile<PassantsTile>>);

/// Où l'on va, de chez soi.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum But {
    /// Au travail : l'indice du lieu.
    Lieu(u32),
    /// À la mairie de cette commune.
    Mairie(u32),
    /// Chez les habitants de ce bâtiment.
    Voisin(Cle),
}

/// Un départ tiré, qui attend son chemin.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Depart {
    cle: Cle,
    but: But,
    /// Devant sa porte, et devant là où il va.
    de: Pos,
    vers: Pos,
    numero: u32,
    metier: Option<u16>,
    sortie: Sortie,
    retour: bool,
    /// Heure (ms UTC).
    heure: i64,
}

/// Une tile suivie.
#[derive(Debug, Clone, Default)]
struct Rue {
    /// Heure (ms UTC) jusqu'à laquelle ses départs sont tirés.
    tires: i64,
    attendent: Vec<Depart>,
    /// Ceux qui sont dehors, ou vont sortir, et le tick où chacun arrive.
    dehors: Vec<(Passant, u64)>,
}

/// Un chemin à trouver.
struct Demande {
    reseau: Arc<Reseau>,
    classe: IdItineraire,
    de: Pos,
    vers: Pos,
}

/// Le chemin d'un logement à un but.
enum Chemin {
    /// En calcul.
    Cherche(Calcul<Demande, Trajet>),
    /// Trouvé ; `None` : aucun.
    Connu(Option<Trajet>),
}

/// Les tiles suivies, et les chemins qu'on y prend, gardés d'un jour à l'autre.
#[derive(Resource)]
struct Rues {
    tiles: BTreeMap<TileId, Rue>,
    chemins: BTreeMap<(Cle, But), Chemin>,
    ouvriers: Ouvriers<Demande, Trajet>,
}

/// Plugin des passants.
pub struct PassantsPlugin;

impl Plugin for PassantsPlugin {
    fn build(&self, app: &mut App) {
        let ouvriers = Ouvriers::new("passants", 1, chercher);
        app.insert_resource(Rues { tiles: BTreeMap::new(), chemins: BTreeMap::new(), ouvriers })
            .init_resource::<Passants>()
            .add_systems(FixedUpdate, suivre.in_set(Phase::Sortie).before(Vues).run_if(chaque_seconde));
    }
}

fn chaque_seconde(tick: Res<Tick>) -> bool {
    tick.0.is_multiple_of(PERIODE)
}

/// De `d.de` à `d.vers` par les rues.
fn chercher(d: &Demande) -> Option<Trajet> {
    let (rue, _) = d.reseau.itineraire(d.classe, d.de, d.vers, RAYON_RUE)?;
    let entree = rue.last()?.pos;
    let porte = (entree.distance(d.vers) <= PERRON).then_some(d.vers);
    let points = std::iter::once(d.de).chain(rue.iter().map(|p| p.pos)).chain(porte);
    let pas: Vec<Pas> = points.map(|pos| Pas { pos, vitesse: 1.0, revetu: false }).collect();
    let trajet = Trajet::new(simplifier(&pas, MAX_POINTS_TRAJET).into_iter().map(|(_, p)| p.pos))?;
    (trajet.longueur() <= TROP_LOIN).then_some(trajet)
}

/// Ce qu'il faut savoir du monde pour suivre les passants.
#[derive(SystemParam)]
struct Ville<'w, 's> {
    tick: Res<'w, Tick>,
    horloge: Res<'w, Horloge>,
    catalogue: Res<'w, Catalogue>,
    scenario: Res<'w, ScenarioEnCours>,
    colonies: Res<'w, Colonies>,
    lieux: Res<'w, Lieux>,
    mairies: Res<'w, Mairies>,
    routes: Res<'w, Routes>,
    presence: Presence<'w, 's>,
}

/// Les règles dont dépendent les sorties.
type Regles<'a> = (&'a ReglesColons, &'a Journee, &'a ReglesSante);

impl Ville<'_, '_> {
    /// Départs de la tile `tile` entre les heures `de` et `a` (ms UTC).
    fn departs(&self, tile: TileId, (de, a): (i64, i64), regles: Regles<'_>) -> Vec<Depart> {
        let zone = tile.zone();
        // La nuit d'hier finit aujourd'hui ; l'équipe de minuit part la veille.
        let jours = jour_legal(zone, de) - 1..=jour_legal(zone, a) + 1;
        let jours: Vec<(i64, i64)> = jours.map(|j| (j, minuit(zone, j))).collect();
        let voisins: Vec<(Cle, Pos)> = self.colonies.portes(tile).collect();
        let mut departs = Vec::new();
        for &(cle, porte) in &voisins {
            let commune = self.colonies.foyer(cle).map_or(0, |f| f.commune);
            let mairie = self.mairies.0.get(&commune).filter(|m| self.presence.sure(m.tile));
            let mairie = mairie.map(|m| (But::Mairie(commune), *m));
            for c in self.colonies.habitants(cle).iter().filter(|c| c.peut_travailler(regles.2)) {
                for &(jour, minuit) in &jours {
                    let buts = self.buts(c, mairie, &voisins, (cle, jour));
                    self.sorties(c, (cle, porte), (jour, minuit), &buts, regles, |d| {
                        if (de..a).contains(&d.heure) {
                            departs.push(d);
                        }
                    });
                }
            }
        }
        departs
    }

    /// Où le colon `c` peut aller le jour `jour` : à son travail, à la `mairie`, chez l'un de ses `voisins`.
    fn buts(
        &self,
        c: &Colon,
        mairie: Option<(But, Pos)>,
        voisins: &[(Cle, Pos)],
        (cle, jour): (Cle, i64),
    ) -> [Option<(But, Pos)>; 3] {
        let travail = c.poste_tenu(self.tick.0).and_then(|l| Some((But::Lieu(l), self.lieux.position(l)?)));
        let voisin = journee::voisin(self.graine(), (c.numero, jour), voisins.len()).map(|k| voisins[k]);
        let voisin = voisin.filter(|v| v.0 != cle).map(|(v, porte)| (But::Voisin(v), porte));
        [travail, mairie, voisin]
    }

    /// Donne à `prendre` les sorties du colon `c`, qui vit en `chez`, le `jour` qui commence à l'heure `minuit`.
    fn sorties(
        &self,
        c: &Colon,
        (cle, porte): (Cle, Pos),
        (jour, minuit): (i64, i64),
        buts: &[Option<(But, Pos)>; 3],
        (r, j, _): Regles<'_>,
        mut prendre: impl FnMut(Depart),
    ) {
        let duree = |b: &Option<(But, Pos)>| b.map(|(_, p)| porte.distance(p) * r.detour / r.marche);
        let trajets = Trajets { travail: duree(&buts[0]), mairie: duree(&buts[1]), voisin: duree(&buts[2]) };
        let metier = metier(&self.catalogue, self.graine(), c.numero).map(|m| m.0);
        for p in journee::programme(j, (self.graine(), c.numero, jour), &trajets) {
            let Some((but, vers)) = buts[p.sortie as usize] else { continue };
            let heure = minuit + (f64::from(p.depart) * 1000.0) as i64;
            let (numero, sortie, retour) = (c.numero, p.sortie, p.retour);
            prendre(Depart { cle, but, de: porte, vers, numero, metier, sortie, retour, heure });
        }
    }

    fn graine(&self) -> u64 {
        self.scenario.0.as_ref().map_or(0, |s| s.graine)
    }
}

impl Chemin {
    /// Le chemin, s'il est connu ; `Some(None)` : il n'y en a pas.
    fn connu(&mut self) -> Option<Option<&Trajet>> {
        if let Chemin::Cherche(c) = self
            && c.pret()
            && let Chemin::Cherche(c) = std::mem::replace(self, Chemin::Connu(None))
        {
            *self = Chemin::Connu(c.resultat());
        }
        match self {
            Chemin::Connu(t) => Some(t.as_ref()),
            Chemin::Cherche(_) => None,
        }
    }
}

impl Rue {
    /// Fait sortir ceux dont le chemin est connu, et cherche les autres ; `vrai` si quelqu'un sort. `marche` : leur
    /// allure (m/s).
    fn sortir(
        &mut self,
        chemins: &mut BTreeMap<(Cle, But), Chemin>,
        demander: impl Fn(&Depart) -> Chemin,
        (horloge, t, marche): (&Horloge, u64, f32),
    ) -> bool {
        let avant = self.dehors.len();
        self.attendent.retain(|d| {
            let chemin = chemins.entry((d.cle, d.but)).or_insert_with(|| demander(d));
            let Some(connu) = chemin.connu() else { return true };
            let Some((trajet, depart)) = connu.zip(horloge.tick(d.heure)) else { return false };
            let arrivee = depart + ticks_de(trajet.longueur() / marche);
            if arrivee > t && self.dehors.len() < MAX_PASSANTS_TILE {
                let trajet = if d.retour { trajet.retour() } else { trajet.clone() };
                let (numero, sortie, retour, metier) = (d.numero, d.sortie, d.retour, d.metier);
                self.dehors.push((Passant { numero, sortie, retour, metier, depart, trajet }, arrivee));
            }
            false
        });
        self.dehors.len() > avant
    }
}

/// Suit les tiles proches d'une vue : tire leurs départs, cherche leurs chemins, et montre qui est dehors.
fn suivre(ville: Ville, shared: Option<Res<SharedRes>>, mut rues: ResMut<Rues>, mut passants: ResMut<Passants>) {
    let Some(vues) = shared.map(|s| s.vues()) else { return };
    if vues.is_empty() && rues.tiles.is_empty() {
        return;
    }
    let (Some(colons), Some(sante)) = (ville.catalogue.colons(), ville.catalogue.sante()) else { return };
    let (Some(journee), Some(reseau)) = (&colons.journee, &ville.routes.0) else { return };
    let (t, maintenant) = (ville.tick.0, ville.horloge.heure(ville.tick.0));
    let proche = |tile: TileId, marge: f32| {
        let centre = Pos { tile, local: [0.0; 2] };
        vues.iter().any(|v| v.distance(centre) <= RAYON_PASSANTS + COIN + marge)
    };
    let Rues { tiles, chemins, ouvriers } = &mut *rues;
    tiles.retain(|tile, _| proche(*tile, HYSTERESIS) && ville.presence.sure(*tile));
    for (tile, h) in ville.colonies.tiles() {
        if h.habites().next().is_some() && !tiles.contains_key(&tile) && proche(tile, 0.0) && ville.presence.sure(tile)
        {
            tiles.insert(tile, Rue { tires: maintenant - DEJA_DEHORS, ..Rue::default() });
        }
    }
    // Un pont coupé, une route rouverte : les chemins se cherchent de nouveau.
    if ville.routes.is_changed() {
        chemins.clear();
    }
    chemins.retain(|(cle, _), _| tiles.contains_key(&cle.0));

    let demander = |d: &Depart| {
        let (de, vers) = (d.de, d.vers);
        Chemin::Cherche(ouvriers.lancer(Demande { reseau: reseau.clone(), classe: journee.itineraire, de, vers }))
    };
    // Plus personne dehors là où l'on n'est plus en sécurité ; loin des vues, rien à dire.
    let perdues: Vec<TileId> = passants.0.keys().filter(|t| !tiles.contains_key(t)).copied().collect();
    for tile in perdues {
        let montres = Arc::make_mut(&mut passants.0);
        if !proche(tile, HYSTERESIS) {
            montres.remove(&tile);
        } else if montres.get(&tile).is_some_and(|(_, x)| !x.passants.is_empty()) {
            montres.insert(tile, (t, Arc::new(PassantsTile { tile, passants: Vec::new() })));
        }
    }
    for (&tile, rue) in tiles.iter_mut() {
        rue.dehors.retain(|x| x.1 > t);
        if rue.tires < maintenant + RESERVE {
            let jusqu_a = maintenant + AVANCE;
            rue.attendent.extend(ville.departs(tile, (rue.tires, jusqu_a), (colons, journee, sante)));
            rue.tires = jusqu_a;
        }
        // Un trajet fini se retire tout seul chez les clients : seul un départ change la version.
        if rue.sortir(chemins, demander, (&ville.horloge, t, colons.marche)) {
            let dehors = rue.dehors.iter().map(|x| x.0.clone()).collect();
            Arc::make_mut(&mut passants.0).insert(tile, (t, Arc::new(PassantsTile { tile, passants: dehors })));
        }
    }
}
