//! Aéronefs du catalogue compilés : leurs chargements, leurs armes de bord, leur carburant et leur plateforme de largage
//! désignent des bombes, des armes, des ressources et des constructions par indice.

use std::collections::BTreeMap;
use std::path::Path;

use beta1_common::catalogue::{
    AeronefInitial, Chargement, Ejection, Entretien, IdAeronef, IdBombe, IdConstruction, IdUnite, LargageFret,
    NavireInitial, Reparation, TypeAeronef, TypeArme, TypeBombe, TypeConstruction, TypeNavire, TypeRessource,
    TypeUnite, cap_scenario,
};

use super::objets::{self, Objet};
use super::{Erreurs, Lu, armes as compiler_armes, flotte, porteur, position, scenario, vehicules};

/// Aéronefs, par identifiant ; `ressources`, `bombes` et `armes` : tous les types, triés par identifiant. Leur largage
/// et leur équipage viennent après ([`rattacher`]).
pub(super) fn compiler(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (ressources, bombes, armes): (&[TypeRessource], &[TypeBombe], &[TypeArme]),
    erreurs: &mut Erreurs,
) -> Vec<TypeAeronef> {
    let mut aeronefs: Vec<TypeAeronef> = Vec::new();
    for ((_, id), lu) in objets {
        let Objet::Aeronef(a) = &lu.objet else { continue };
        let Some(chargements) = compiler_chargements(bombes, &a.chargements, &lu.chemin, erreurs) else {
            continue;
        };
        let noms = (&a.carburant, a.secours.as_ref());
        let Some((carburant, secours)) = vehicules::carburants(ressources, noms, "carburant", &lu.chemin, erreurs)
        else {
            continue;
        };
        aeronefs.push(TypeAeronef {
            id: id.clone(),
            vitesse: (a.vitesse / 3.6) as f32,
            vitesse_verticale: a.vitesse_verticale as f32,
            hauteur_croisiere: a.hauteur_croisiere as f32,
            longueur: a.longueur as f32,
            envergure: a.envergure as f32,
            places: a.places,
            carburant,
            secours,
            reservoir: a.reservoir as f32,
            consommation: (a.consommation / 3600.0) as f32,
            debit_plein: (a.debit_plein / 60.0) as f32,
            portee_bruit: a.portee_bruit as f32,
            voilure_fixe: a.voilure_fixe.as_ref().map(|f| f.compiler(a.portee_bruit)),
            chargements,
            fret: a.fret.as_ref().map(objets::Fret::compiler),
            // Plateforme : une construction, rattachée une fois toutes lues.
            largage: None,
            ecopage: a.ecopage.as_ref().map(objets::Ecopage::compiler),
            soute: a.soute.as_ref().map(objets::SouteVehicules::compiler),
            saut: a.saut.as_ref().map(objets::Saut::compiler),
            // Équipage : des unités, rattachées une fois toutes lues.
            ejection: None,
            entretien: a.entretien.as_ref().map(|e| entretien(e, ressources, &lu.chemin, erreurs)),
            treuil: a.treuil.as_ref().map(objets::Treuil::compiler),
            elingue: a.elingue.as_ref().map(objets::Elingue::compiler),
            heliportage: a.heliportage.as_ref().map(objets::Heliportage::compiler),
            ravitailleur: a.ravitailleur.as_ref().map(objets::RavitailleurEnVol::compiler),
            perche: a.perche,
            catapulte: a.catapulte,
            guidage: a.guidage as f32,
            plafond: a.plafond as f32,
            reconnaissance: a.reconnaissance as f32,
            armes: compiler_armes::de_bord(armes, &a.armes, &lu.chemin, erreurs),
            vue_de_nuit: a.vue_de_nuit.map(|v| v.compiler()),
            souffle: a.cellule.seuils.map(|x| x as f32),
            reparation: travail(
                (&a.cellule.reparation.cout, "cellule.reparation.cout"),
                a.cellule.reparation.duree,
                (ressources, &lu.chemin),
                erreurs,
            ),
        });
    }
    aeronefs
}

/// Ce que les aéronefs désignent et qui se compile après eux : la plateforme de leur largage (D-03), une construction, et
/// l'équipage qui s'en éjecte, des unités.
pub(super) fn rattacher(
    objets: &BTreeMap<(&'static str, String), Lu>,
    (constructions, unites): (&[TypeConstruction], &[TypeUnite]),
    aeronefs: &mut [TypeAeronef],
    erreurs: &mut Erreurs,
) {
    for ((_, id), lu) in objets {
        let Objet::Aeronef(a) = &lu.objet else { continue };
        let Ok(i) = aeronefs.binary_search_by(|x| x.id.as_str().cmp(id)) else { continue };
        aeronefs[i].ejection = a.ejection.as_ref().map(|e| ejection(e, unites, &lu.chemin, erreurs));
        let Some(l) = &a.largage else { continue };
        match constructions.binary_search_by(|c: &TypeConstruction| c.id.as_str().cmp(&l.plateforme)) {
            Ok(c) => {
                aeronefs[i].largage = Some(LargageFret {
                    plateforme: IdConstruction(c as u16),
                    charge: l.charge as f32,
                    hauteur: l.hauteur as f32,
                    descente: l.descente as f32,
                    intervalle: l.intervalle as f32,
                })
            }
            Err(_) => erreurs.ajouter(
                &lu.chemin,
                format!("largage.plateforme « {} » : aucune construction de ce nom", l.plateforme),
            ),
        }
    }
}

/// Un travail de `minutes` sur un aéronef, son entretien ou sa réparation : le `cout` décrit au champ de ce nom.
fn travail(
    (cout, champ): (&BTreeMap<String, f64>, &str),
    minutes: f64,
    ou: (&[TypeRessource], &Path),
    erreurs: &mut Erreurs,
) -> Reparation {
    Reparation { cout: scenario::quantites(ou, cout, champ, erreurs), duree: (minutes * 60.0) as f32 }
}

/// Entretien d'un aéronef : secondes.
fn entretien(e: &objets::Entretien, ressources: &[TypeRessource], chemin: &Path, erreurs: &mut Erreurs) -> Entretien {
    let travail = travail((&e.cout, "entretien.cout"), e.duree, (ressources, chemin), erreurs);
    Entretien { intervalle: (e.intervalle * 3600.0) as f32, travail }
}

/// Éjection d'un avion : ses équipiers sont des unités à pied.
fn ejection(e: &objets::Ejection, unites: &[TypeUnite], chemin: &Path, erreurs: &mut Erreurs) -> Ejection {
    let mut equipage = Vec::with_capacity(e.equipage.len());
    for nom in &e.equipage {
        match unites.binary_search_by(|u| u.id.as_str().cmp(nom)) {
            Ok(k) if unites[k].a_pied() => equipage.push(IdUnite(k as u16)),
            _ => erreurs.ajouter(chemin, format!("ejection.equipage « {nom} » : aucune unité à pied de ce nom")),
        }
    }
    Ejection { equipage, hauteur: e.hauteur as f32, descente: e.descente as f32 }
}

/// Aéronefs d'un scénario : `flotte` et `noms`, ses navires et leurs noms, pour ceux posés sur un pont.
pub(super) fn poser(
    s: &objets::Scenario,
    (aeronefs, navires, ressources): (&[TypeAeronef], &[TypeNavire], &[TypeRessource]),
    (flotte, noms): (&[NavireInitial], &[&str]),
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Vec<AeronefInitial> {
    let mut poses = Vec::with_capacity(s.aeronefs.len());
    // Les patrouilles, après les groupes navals.
    let premiere = flotte.iter().filter_map(|n| n.groupe).max().map_or(0, |g| g + 1);
    let mut patrouilles: Vec<&str> = Vec::new();
    for (k, a) in s.aeronefs.iter().enumerate() {
        let Ok(i) = aeronefs.binary_search_by(|t| t.id.as_str().cmp(&a.genre)) else {
            erreurs.ajouter(chemin, format!("aeronefs[{k}] : aucun aéronef « {} »", a.genre));
            continue;
        };
        let t = &aeronefs[i];
        let champ = format!("aeronefs[{k}].cargaison");
        let cargaison = scenario::quantites((ressources, chemin), &a.cargaison, &champ, erreurs);
        let chargement = match &a.chargement {
            None => Some(0),
            Some(c) => t.chargements.iter().position(|x| x.id == *c).map(|k| k as u8),
        };
        let Some(chargement) = chargement else {
            let m = format!("aeronefs[{k}] : « {} » n'a pas de chargement « {:?} »", a.genre, a.chargement);
            erreurs.ajouter(chemin, m);
            continue;
        };
        if !cargaison.is_empty() && !t.transporte(chargement) {
            erreurs.ajouter(chemin, format!("{champ} : « {} » ne porte du fret que soute vide", a.genre));
            continue;
        }
        // Sur un pont : un navire nommé, qui en a un, et qui accueille les avions s'il en est un (embarqué).
        let pont = a.pont.as_ref().map(|nom| (nom, porteur(nom, noms)));
        let accueille = |p: u16| {
            navires[usize::from(flotte[usize::from(p)].genre.0)].pont.as_ref().is_some_and(|x| match &t.voilure_fixe {
                None => true,
                Some(f) => f.embarque && x.avions,
            })
        };
        if let Some((nom, p)) = pont
            && !p.is_some_and(accueille)
        {
            erreurs.ajouter(chemin, format!("aeronefs[{k}] : pas de pont d'envol pour « {} » sur « {nom} »", a.genre));
            continue;
        }
        let pont = pont.and_then(|(_, p)| p);
        poses.push(AeronefInitial {
            genre: IdAeronef(i as u16),
            position: pont.map_or_else(|| position(a.zone, a.x, a.y), |p| flotte[usize::from(p)].position),
            cap: cap_scenario(a.cap),
            carburant: a.carburant as f32,
            cargaison,
            chargement,
            pont,
            groupe: a.patrouille.as_deref().map(|p| premiere + flotte::rang(&mut patrouilles, p)),
        });
    }
    poses
}

/// Chargements d'un aéronef, dans l'ordre ; `None` si l'un d'eux est refusé.
fn compiler_chargements(
    bombes: &[TypeBombe],
    chargements: &[objets::Chargement],
    chemin: &Path,
    erreurs: &mut Erreurs,
) -> Option<Vec<Chargement>> {
    let mut compiles = Vec::with_capacity(chargements.len());
    for (k, c) in chargements.iter().enumerate() {
        let Some(bombe) = &c.bombe else {
            compiles.push(Chargement { id: c.id.clone(), bombe: None, nombre: 0 });
            continue;
        };
        match bombes.binary_search_by(|b| b.id.as_str().cmp(bombe)) {
            Ok(i) if bombes[i].nucleaire.as_ref().is_some_and(|n| n.balistique.is_some()) => erreurs.ajouter(
                chemin,
                format!("chargements[{k}].bombe « {bombe} » : un missile balistique ne part pas d'un avion"),
            ),
            Ok(i) => {
                compiles.push(Chargement { id: c.id.clone(), bombe: Some(IdBombe(i as u16)), nombre: c.nombre });
            }
            Err(_) => {
                erreurs.ajouter(chemin, format!("chargements[{k}].bombe « {bombe} » : aucune bombe de ce nom"));
            }
        }
    }
    (compiles.len() == chargements.len()).then_some(compiles)
}
