//! Suivi d'une entité au journal (H-08, étape 3) : ce qu'elle décide et ce qui lui arrive, tick par tick, pour
//! répondre à « pourquoi a-t-elle fait ça ? ». Comme on allume les journaux de débogage pour un seul client d'un
//! service, sans noyer les autres.
//!
//! On donne ses numéros au serveur en cours de partie ([`crate::telemetrie::filtre`]) ; ceux des unités, des aéronefs,
//! des navires, des trains et des constructions sont d'une même suite. À chaque tick, un seul système compare les
//! [traits](Fiche) de chacune à ceux du tick d'avant et écrit ceux qui ont changé. Aucun domaine ne connaît le suivi,
//! et rien ici n'écrit le monde ni n'entre dans son hash (A-12).
//!
//! La vie d'un ordre se lit ainsi, de sa réception à l'arrivée : ordre, trajet, marche, tirs, blessures.

use std::collections::BTreeMap;
use std::fmt::Debug;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::C_BLOQUE;

use crate::aeronefs::{Aeronef, Cellule, Emport, OrdreVol, Reservoir, Vol};
use crate::app::Phase;
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::navires::{Nage, Navire, OrdreNavire};
use crate::sante::Sante;
use crate::telemetrie::filtre::suivis;
use crate::trains::{Avarie, OrdreTrain, Roulage, Train};
use crate::unites::combat::Feu;
use crate::unites::postes::Postee;
use crate::unites::trajet::Trajet;
use crate::unites::{ABord, Dedans, Mobile, Mordue, Ordre, Unite};
use crate::vehicules::{Carburant, Passagers};

/// Sous cette vitesse (m/s), une entité est à l'arrêt.
const ARRET: f32 = 0.2;

/// Plugin du suivi.
pub struct SuiviPlugin;

impl Plugin for SuiviPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(FixedUpdate, suivre.in_set(Phase::Sortie));
    }
}

/// Traits d'une entité : nom (chacun une seule fois) et valeur, en texte. Une jauge y est au dixième, une position à la tile : seul un
/// changement qui compte s'écrit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Fiche(Vec<(&'static str, String)>);

impl Fiche {
    fn trait_(&mut self, nom: &'static str, valeur: impl Debug) {
        self.0.push((nom, format!("{valeur:?}")));
    }

    /// Part d'une jauge, au dixième.
    fn jauge(&mut self, nom: &'static str, part: f32) {
        self.0.push((nom, format!("{:.0} %", (part * 10.0).round() * 10.0)));
    }

    fn lieu(&mut self, pos: Pos, vitesse: f32) {
        self.trait_("tile", pos.normalized().tile);
        self.trait_("en marche", vitesse > ARRET);
    }

    /// Traits de `self` qui ne sont plus ceux d'`avant` : nom, ancienne et nouvelle valeur (« aucun » sans elle).
    fn changements<'a>(&'a self, avant: &'a Fiche) -> Vec<(&'static str, &'a str, &'a str)> {
        let de = |f: &'a Fiche, nom| f.0.iter().find(|x| x.0 == nom).map_or("aucun", |x| x.1.as_str());
        let disparus = avant.0.iter().filter(|x| !self.0.iter().any(|y| y.0 == x.0));
        let noms = self.0.iter().chain(disparus).map(|x| x.0);
        noms.map(|nom| (nom, de(avant, nom), de(self, nom))).filter(|x| x.1 != x.2).collect()
    }
}

type DUnite = (
    &'static Unite,
    &'static Ordre,
    Option<&'static Mobile>,
    Option<&'static Trajet>,
    Option<&'static Feu>,
    Option<&'static Sante>,
    Option<&'static ABord>,
    Option<&'static Dedans>,
    Option<&'static Postee>,
    Option<&'static Mordue>,
    Option<&'static Carburant>,
    Option<&'static Passagers>,
);
type DAeronef = (
    &'static Aeronef,
    &'static OrdreVol,
    &'static Vol,
    (&'static Reservoir, &'static Cellule),
    Option<&'static Emport>,
    Option<&'static Passagers>,
);

/// Tout ce qui porte un numéro.
#[derive(SystemParam)]
struct Entites<'w, 's> {
    catalogue: Res<'w, Catalogue>,
    unites: Query<'w, 's, DUnite>,
    aeronefs: Query<'w, 's, DAeronef>,
    navires: Query<'w, 's, (&'static Navire, &'static OrdreNavire, Option<&'static Nage>)>,
    trains: Query<'w, 's, (&'static Train, &'static OrdreTrain, &'static Roulage, Option<&'static Avarie>)>,
    constructions: Query<'w, 's, &'static Construction>,
}

impl Entites<'_, '_> {
    /// Fiche de l'entité `numero` ; aucune si elle n'est plus.
    fn fiche(&self, numero: u32) -> Option<Fiche> {
        let unite = || self.unites.iter().find(|x| x.0.numero == numero).map(|x| self.unite(x));
        let aeronef = || self.aeronefs.iter().find(|x| x.0.numero == numero).map(|x| self.aeronef(x));
        unite().or_else(aeronef).or_else(|| self.navire(numero)).or_else(|| self.train(numero)).or_else(|| {
            let c = self.constructions.iter().find(|c| c.numero == numero)?;
            Some(construction(c))
        })
    }

    fn unite(&self, x: <DUnite as bevy::ecs::query::QueryData>::Item<'_, '_>) -> Fiche {
        let (u, ordre, mobile, trajet, feu, sante, a_bord, dedans, postee, mordue, carburant, passagers) = x;
        let mut f = Fiche::default();
        f.trait_("ordre", ordre);
        f.trait_("formation", u.formation);
        if let Some(m) = mobile {
            f.lieu(m.pos, m.vitesse[0].hypot(m.vitesse[1]));
        }
        if let Some(t) = trajet.filter(|t| t.pour.is_some()) {
            let etat = match (t.echec, t.pas.is_empty()) {
                (true, _) => "aucun chemin",
                (false, true) => "arrivée",
                (false, false) => "en route",
            };
            f.trait_("trajet", (etat, t.pour, t.version));
        }
        if let Some(x) = feu {
            f.trait_("cible de chaque arme", x.armes.iter().map(|a| a.cible).collect::<Vec<_>>());
            f.trait_("munitions de chaque arme", x.armes.iter().map(|a| a.restant() / 10 * 10).collect::<Vec<_>>());
        }
        if let Some(s) = sante {
            f.trait_("blessure", s.blessure);
            f.trait_("malade", s.malade);
            f.trait_("débandade", s.debandade);
            for (nom, part) in [("fatigue", s.fatigue), ("moral", s.moral), ("faim", s.faim), ("soif", s.soif)] {
                f.jauge(nom, part);
            }
        }
        f.trait_("à bord", a_bord.map(|a| a.vehicule));
        f.trait_("dans le bâtiment", dedans.map(|d| d.batiment));
        f.trait_("en haut de la tour", postee.map(|p| p.construction));
        f.trait_("mordue, zombie au tick", mordue.map(|m| m.au));
        let vehicule = self.catalogue.unite(u.genre).and_then(|t| t.vehicule.as_ref());
        if let Some((c, v)) = carburant.zip(vehicule) {
            f.jauge("carburant", c.litres / v.reservoir.max(1.0));
        }
        if let Some(p) = passagers {
            f.trait_("passagers", &p.liste);
        }
        f
    }

    fn aeronef(&self, x: <DAeronef as bevy::ecs::query::QueryData>::Item<'_, '_>) -> Fiche {
        let (a, ordre, vol, (reservoir, cellule), emport, passagers) = x;
        let mut f = Fiche::default();
        f.trait_("ordre", ordre);
        f.trait_("phase", vol.phase);
        f.lieu(vol.pos, vol.elan.vitesse[0].hypot(vol.elan.vitesse[1]));
        f.trait_("où se poser", vol.poser);
        if let Some(t) = self.catalogue.aeronef(a.genre) {
            f.jauge("carburant", reservoir.0 / t.reservoir.max(1.0));
        }
        f.trait_("avarie", cellule.0.perte());
        f.trait_("armement", emport.map(|e| (e.chargement, e.nombre)));
        if let Some(p) = passagers {
            f.trait_("passagers", &p.liste);
        }
        f
    }

    fn navire(&self, numero: u32) -> Option<Fiche> {
        let (_, ordre, nage) = self.navires.iter().find(|x| x.0.numero == numero)?;
        let mut f = Fiche::default();
        f.trait_("ordre", ordre);
        if let Some(n) = nage {
            f.lieu(n.pos, n.vitesse.abs());
            f.trait_("échoué", n.echoue);
        }
        Some(f)
    }

    fn train(&self, numero: u32) -> Option<Fiche> {
        let (_, ordre, r, avarie) = self.trains.iter().find(|x| x.0.numero == numero)?;
        let mut f = Fiche::default();
        f.trait_("ordre", ordre);
        f.trait_("état", r.etat);
        f.trait_("gare", r.gare);
        f.lieu(r.milieu, r.vitesse.abs());
        f.trait_("avarie", avarie.map(|a| a.0));
        Some(f)
    }
}

fn construction(c: &Construction) -> Fiche {
    let mut f = Fiche::default();
    if c.batie() {
        f.trait_("bâtie", true);
        f.jauge("barre de vie", c.vie);
        f.trait_("en réparation", c.reparation.is_some());
        f.trait_("à démonter", c.demontage);
    } else {
        f.jauge("avancement", c.travail as f32 / c.duree.max(1) as f32);
        f.trait_("bâtisseurs", c.presents);
        f.trait_("bloquée", c.drapeaux & C_BLOQUE != 0);
        f.trait_("matériaux qui manquent", c.manque.len());
    }
    f
}

/// Écrit au journal ce qui a changé, à ce tick, de chaque entité suivie.
fn suivre(entites: Entites, mut avant: Local<BTreeMap<u32, Option<Fiche>>>) {
    let Some(suivis) = suivis() else {
        avant.clear();
        return;
    };
    avant.retain(|n, _| suivis.contains(n));
    for &numero in suivis.iter() {
        let fiche = entites.fiche(numero);
        match (avant.get(&numero), &fiche) {
            (None | Some(None), Some(f)) => {
                let traits: Vec<String> = f.0.iter().map(|(nom, valeur)| format!("{nom} : {valeur}")).collect();
                info!(numero, "suivi : {}", traits.join(" ; "));
            }
            (Some(Some(a)), Some(f)) => {
                for (nom, ancien, nouveau) in f.changements(a) {
                    info!(numero, "suivi : {nom} : {ancien} → {nouveau}");
                }
            }
            (Some(Some(_)), None) => info!(numero, "suivi : n'existe plus"),
            (None, None) => info!(numero, "suivi : aucune entité de ce numéro"),
            (Some(None), None) => {}
        }
        avant.insert(numero, fiche);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seuls_les_changements_s_ecrivent() {
        let fiche =
            |traits: &[(&'static str, &str)]| Fiche(traits.iter().map(|(n, v)| (*n, (*v).to_owned())).collect());
        let avant = fiche(&[("ordre", "Tenir"), ("moral", "80 %"), ("à bord", "12")]);
        let apres = fiche(&[("ordre", "Tenir"), ("moral", "70 %"), ("tile", "a")]);
        assert_eq!(
            apres.changements(&avant),
            [("moral", "80 %", "70 %"), ("tile", "aucun", "a"), ("à bord", "12", "aucun")]
        );
        assert!(avant.changements(&avant).is_empty());
        let mut j = Fiche::default();
        j.jauge("moral", 0.84);
        j.jauge("faim", 0.96);
        assert_eq!(j, fiche(&[("moral", "80 %"), ("faim", "100 %")]));
    }
}
