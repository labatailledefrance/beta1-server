//! Les dépôts : les chercher, voir leurs stocks, en changer une quantité.

use bevy::log::info;
use serde::Deserialize;
use serde_json::{Value, json};

use beta1_common::catalogue::IdRessource;
use beta1_common::protocol::DepotVue;

use super::Administration;
use super::noms::{Ressource, plier};
use crate::logistique::AjustementStock;
use crate::logistique::ajustements::{Geste, QUANTITE_MAX};

/// Dépôts montrés au plus.
const MAX_TROUVES: usize = 50;

/// Chercher des dépôts.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recherche {
    /// Un numéro de dépôt, ou un morceau du nom d'un lieu proche ; vide : tous.
    texte: String,
    /// Seulement ceux qui ont de cette ressource, les mieux fournis d'abord.
    ressource: Option<u16>,
}

/// Changer ce qu'un dépôt a d'une ressource.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ajuster {
    depot: u32,
    ressource: u16,
    geste: Sens,
    quantite: f64,
}

/// Dans quel sens.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sens {
    Ajouter,
    Retirer,
    Fixer,
}

impl Ajuster {
    /// Le geste demandé, sur une ressource `r` ; sinon, ce qui ne va pas.
    fn geste(&self, r: &Ressource) -> Result<Geste, String> {
        if !(0.0..=f64::from(QUANTITE_MAX)).contains(&self.quantite) {
            return Err(format!("La quantité va de 0 à {QUANTITE_MAX}."));
        }
        if r.entiere && self.quantite.fract() != 0.0 {
            return Err(format!("{} se compte en pièces entières.", r.nom));
        }
        let q = self.quantite as f32;
        Ok(match self.geste {
            Sens::Ajouter => Geste::Ajouter(q),
            Sens::Retirer => Geste::Retirer(q),
            Sens::Fixer => Geste::Fixer(q),
        })
    }
}

/// Ce qu'un dépôt a de la ressource `r`, conteneurs pleins à part.
fn quantite(d: &DepotVue, r: u16) -> f32 {
    d.stocks.binary_search_by_key(&r, |s| s.0).map_or(0.0, |k| d.stocks[k].1)
}

impl Administration {
    /// Les ressources du catalogue, chacune à la place de son numéro.
    pub(super) fn ressources(&self) -> Value {
        self.noms.ressources().iter().map(|r| json!({ "nom": r.nom, "unite": r.unite, "entiere": r.entiere })).collect()
    }

    /// Les dépôts cherchés, au dernier relevé : les ouverts d'abord.
    pub(super) fn chercher(&self, x: &Recherche) -> Result<Value, String> {
        let (tous, mot) = (self.shared.depots(), plier(&x.texte));
        let numero = mot.parse::<u32>().ok();
        let a = |d: &DepotVue| x.ressource.map_or(0.0, |r| quantite(d, r));
        let convient = |d: &&DepotVue| match numero {
            Some(n) => d.numero == n,
            None => (x.ressource.is_none() || a(d) > 0.0) && (mot.is_empty() || self.noms.lieu(d.pos, &mot).is_some()),
        };
        let mut trouves: Vec<&DepotVue> = tous.iter().filter(convient).collect();
        trouves.sort_by(|b, c| b.ferme.cmp(&c.ferme).then(a(c).total_cmp(&a(b))).then(b.numero.cmp(&c.numero)));
        let mot = if numero.is_some() { "" } else { &mot };
        let montres: Vec<Value> = trouves.iter().take(MAX_TROUVES).map(|d| self.montrer(d, mot)).collect();
        Ok(json!({ "total": trouves.len(), "depots": montres }))
    }

    /// Un dépôt, et le lieu le plus proche dont le nom contient `mot`.
    fn montrer(&self, d: &DepotVue, mot: &str) -> Value {
        let lieu = self.noms.lieu(d.pos, mot).map(|(nom, m)| json!({ "nom": nom, "distance": m.round() }));
        json!({
            "numero": d.numero,
            "navire": d.navire,
            "lieu": lieu,
            "ferme": d.ferme,
            "stocks": d.stocks,
            "conteneurs": d.conteneurs.iter().map(|c| c.nombre).sum::<u32>(),
        })
    }

    /// Demande un ajustement : il se fait au tick suivant.
    pub(super) fn ajuster(&self, x: &Ajuster) -> Result<Value, String> {
        let ressource = IdRessource(x.ressource);
        let r = self.noms.ressource(ressource).ok_or("Cette ressource n'existe pas.")?;
        let geste = x.geste(r)?;
        if !self.shared.depots().iter().any(|d| d.numero == x.depot) {
            return Err("Ce dépôt n'existe plus.".into());
        }
        let ajustement = AjustementStock { depot: x.depot, ressource, geste };
        self.ajustements.try_send(ajustement).map_err(|_| "Trop de demandes à la fois. Réessayez.")?;
        info!(depot = x.depot, "administrateur : {:?} {} {} de {}", x.geste, geste.quantite(), r.unite, r.nom);
        Ok(json!({ "fait": "Stock modifié." }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_quantite_absurde_est_refusee() {
        let ressource = |entiere| Ressource { nom: "Bois".into(), unite: "kg", entiere };
        let demande = |quantite| Ajuster { depot: 1, ressource: 0, geste: Sens::Ajouter, quantite };
        for q in [f64::NAN, f64::INFINITY, -1.0, 1e300, f64::from(QUANTITE_MAX) * 1.01] {
            assert!(demande(q).geste(&ressource(false)).is_err(), "{q}");
        }
        assert_eq!(demande(2.5).geste(&ressource(false)), Ok(Geste::Ajouter(2.5)));
        assert!(demande(2.5).geste(&ressource(true)).is_err());
        assert_eq!(demande(2.0).geste(&ressource(true)), Ok(Geste::Ajouter(2.0)));
    }
}
