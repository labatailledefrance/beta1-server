//! Assets des mods (F-03) : lus et vérifiés au démarrage, comme le reste de leurs données. Le serveur ne les sert
//! pas, il s'assure que chaque modèle, personnage, icône, son ou film que les données citent existe : une faute de frappe se
//! voit au démarrage, pas à l'écran d'un joueur.

use beta1_common::asset::{Place, variante};
use beta1_mods::assets::{self, Repertoire};
use beta1_mods::manifeste::Mod;

use super::objets::{Objet, Siege};
use super::{Erreurs, Objets, apparence};

/// Lit les assets des mods, dans leur ordre, puis cherche parmi eux tous ceux que les objets citent.
pub(super) fn verifier(ordre: &[Mod], objets: &Objets, erreurs: &mut Erreurs) {
    let mut repertoire = Repertoire::default();
    let mut fautes = Vec::new();
    for m in ordre {
        let id = &m.manifeste.id;
        let lus = assets::lire(&m.dossier, id, &mut fautes);
        erreurs.tous(&m.dossier.join(assets::FICHIER), repertoire.ajouter(id, &m.manifeste.dependances, &lus));
    }
    for (chemin, message) in fautes {
        erreurs.ajouter(&chemin, message);
    }
    for lu in objets.values() {
        let sons = apparence::sons(&lu.objet).into_iter().map(|(_, s)| (Place::Son, s.clone()));
        for (place, nom) in cites(&lu.objet).into_iter().chain(sons) {
            // Une ressource cite la famille de son tas et de sa palette, ou une construction.
            let famille = matches!(lu.objet, Objet::Ressource(_));
            let connu = repertoire.connait(place, &nom)
                || famille && ["tas-", "palette-"].iter().any(|p| repertoire.connait(place, &variante(p, &nom, "")));
            if !connu {
                erreurs.ajouter(
                    &lu.chemin,
                    format!("« {nom} » : aucun asset de ce nom ({}) dans les mods", nature(place)),
                );
            }
        }
    }
}

fn nature(place: Place) -> &'static str {
    match place {
        Place::Vehicule => "véhicule, aéronef, navire, arme ou monument",
        Place::Construction => "construction, tas, mobilier ou épave",
        Place::Personnage => "personnage",
        Place::Icone => "icône",
        Place::Son => "son",
        Place::Film => "film",
    }
}

/// Les assets que cite un objet.
fn cites(objet: &Objet) -> Vec<(Place, String)> {
    let un = |place: Place, m: &Option<String>| m.iter().map(|m| (place, m.clone())).collect::<Vec<_>>();
    let sieges = |s: &[Siege]| s.iter().map(|s| (Place::Personnage, s.personnage.clone())).collect::<Vec<_>>();
    match objet {
        Objet::Unite(u) if u.vehicule.is_some() => [un(Place::Vehicule, &u.modele), sieges(&u.sieges)].concat(),
        Objet::Unite(u) => un(Place::Personnage, &u.modele),
        Objet::Aeronef(a) => un(Place::Vehicule, &a.modele),
        Objet::Arme(a) => un(Place::Vehicule, &a.modele),
        Objet::Navire(n) => [un(Place::Vehicule, &n.modele), sieges(&n.sieges)].concat(),
        Objet::Train(t) => t.voitures.iter().map(|v| (Place::Vehicule, v.modele.clone())).collect(),
        Objet::Construction(c) => un(Place::Construction, &c.modele),
        Objet::Ressource(r) => un(Place::Construction, &r.modele),
        Objet::Mobilier(m) => vec![(Place::Construction, m.modele.clone())],
        Objet::Monument(m) => vec![(Place::Vehicule, m.modele.clone())],
        Objet::Epaves(e) => e.modeles.iter().map(|m| (Place::Construction, m.modele.clone())).collect(),
        Objet::Civils(c) => [&c.modele_femme, &c.modele_homme].map(|m| (Place::Personnage, m.clone())).to_vec(),
        Objet::CategorieLieux(c) => vec![(Place::Icone, format!("lieux/{}", c.icone))],
        Objet::Tutoriel(t) => t.etapes.iter().map(|e| (Place::Film, e.film.clone())).collect(),
        _ => Vec::new(),
    }
}
