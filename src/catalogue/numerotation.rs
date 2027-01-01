//! Numérotation d'un catalogue (H-01) : l'objet que désigne chaque numéro, et la **structure** que l'état d'une partie
//! suppose à cet objet. Un instantané l'emporte avec lui : une mise à jour le reprend si tous ses numéros désignent encore
//! le même objet, de même structure.
//!
//! La structure d'un objet : ce que l'état range par rang dans l'une de ses listes (les coups d'un soldat, par munition de
//! son arme ; ce qu'une usine a reçu, par intrant de sa recette), et ce qui décide des composants qu'il a (un véhicule a un
//! réservoir). Le reste (portée, vitesse, rendement…) se règle d'une version à l'autre sans rien casser.
//!
//! Analogie : la compatibilité ascendante d'un schéma. On y ajoute à la fin, on n'y change pas un type.

use std::collections::BTreeMap;
use std::fmt::Debug;

use beta1_common::catalogue::{Catalogue, IdRessource};
use beta1_common::codec::{Reader, Result, Writer};

/// Objets d'un catalogue, par genre, dans l'ordre de leurs numéros : identifiant, empreinte de la structure.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Numerotation(BTreeMap<String, Vec<(String, u64)>>);

/// Empreinte d'une structure, telle que Rust l'affiche : un champ renommé la change, et la reprise est refusée au lieu
/// d'être fausse.
fn empreinte(structure: &impl Debug) -> u64 {
    let h = blake3::hash(format!("{structure:?}").as_bytes());
    let mut debut = [0; 8];
    debut.copy_from_slice(&h.as_bytes()[..8]);
    u64::from_le_bytes(debut)
}

fn ressources(lots: &[(IdRessource, f32)]) -> Vec<IdRessource> {
    lots.iter().map(|x| x.0).collect()
}

impl Numerotation {
    /// Celle du catalogue `c`.
    pub fn de(c: &Catalogue) -> Numerotation {
        let mut n = Numerotation::default();
        let c = c.contenu();
        n.genre(
            "aeronef",
            &c.aeronefs,
            |x| &x.id,
            |x| {
                let armes: Vec<_> = x.armes.iter().map(|a| a.dotation.arme).collect();
                let chargements: Vec<_> = x.chargements.iter().map(|c| (&c.id, c.bombe)).collect();
                let genre = (x.voilure_fixe.is_some(), x.fret.is_some(), x.soute.is_some(), x.catapulte);
                empreinte(&(armes, chargements, x.carburant, x.secours, genre))
            },
        );
        n.genre(
            "arme",
            &c.armes,
            |x| &x.id,
            |x| {
                let munitions: Vec<_> = x.munitions.iter().map(|m| m.ressource).collect();
                empreinte(&(munitions, x.servie.is_some(), x.indirect.is_some(), x.tourelle))
            },
        );
        n.genre("bombe", &c.bombes, |x| &x.id, |x| empreinte(&x.nucleaire.as_ref().map(|n| n.balistique.is_some())));
        n.genre("categorie_lieux", &c.categories_lieux, |x| x, |_| 0);
        n.genre("combustible", &c.combustibles, |x| &x.id, |x| empreinte(&x.vegetation));
        n.genre("commandement", &c.commandements, |x| &x.id, |_| 0);
        n.genre(
            "construction",
            &c.constructions,
            |x| &x.id,
            |x| {
                let genre = (x.role(), x.categorie, x.depot.is_some(), x.electrique.is_some(), x.franchissable);
                empreinte(&(ressources(&x.cout), genre))
            },
        );
        n.genre(
            "formation",
            &c.formations,
            |x| &x.id,
            |x| {
                let elements: Vec<_> = x.elements.iter().map(|e| (e.modele, e.nombre)).collect();
                empreinte(&(x.echelon, &x.membres, elements))
            },
        );
        n.genre("itineraire", &c.itineraires, |x| &x.id, |x| empreinte(&x.chenille));
        n.genre("lieu", &c.lieux, |x| &x.id, |x| empreinte(&(x.categorie, &x.recettes, x.emploi.is_some())));
        n.genre("metier", &c.metiers, |x| &x.id, |_| 0);
        n.genre(
            "navire",
            &c.navires,
            |x| &x.id,
            |x| {
                let armes: Vec<_> = x.armes.iter().map(|a| a.dotation.arme).collect();
                let genre = (x.pont.is_some(), x.propulsion.is_some(), x.embarcation, x.ravitailleur.is_some());
                empreinte(&(armes, x.canon.as_ref().map(|c| c.arme), genre))
            },
        );
        n.genre("plan", &c.plans, |x| &x.id, |_| 0);
        n.genre(
            "recette",
            &c.recettes,
            |x| &x.id,
            |x| empreinte(&(ressources(&x.intrants), ressources(&x.produits), x.engin.as_ref().map(|e| e.quoi))),
        );
        n.genre("regiment", &c.regiments, |x| &x.id, |_| 0);
        n.genre("ressource", &c.ressources, |x| &x.id, |x| empreinte(&x.unite));
        // Ses poches, ses lieux et ses navires sont dans l'état par leur rang, ses dégâts dans le terrain.
        n.genre("scenario", &c.scenarios, |x| &x.id, empreinte);
        n.genre("train", &c.trains, |x| &x.id, |x| empreinte(&x.voitures.len()));
        n.genre(
            "unite",
            &c.unites,
            |x| &x.id,
            |x| {
                let armes: Vec<_> = x.armes.iter().map(|d| (d.arme, d.a_passer)).collect();
                let genre = (x.vehicule.is_some(), x.inventaire.is_some(), x.civil);
                empreinte(&(armes, genre))
            },
        );
        n.genre("zombie", &c.zombies, |x| &x.id, |_| 0);
        n
    }

    fn genre<T>(&mut self, nom: &str, liste: &[T], id: impl Fn(&T) -> &String, structure: impl Fn(&T) -> u64) {
        self.0.insert(nom.to_owned(), liste.iter().map(|x| (id(x).clone(), structure(x))).collect());
    }

    /// Un état écrit avec cette numérotation se lit-il dans le même sens avec `nouvelle` ? Sinon, pourquoi. Un objet de plus,
    /// après les autres, ne gêne pas.
    pub fn reprise_dans(&self, nouvelle: &Numerotation) -> std::result::Result<(), String> {
        for (genre, avant) in &self.0 {
            let apres = nouvelle.0.get(genre).map_or(&[][..], Vec::as_slice);
            for (k, (id, structure)) in avant.iter().enumerate() {
                match apres.get(k) {
                    Some((x, s)) if x == id && s == structure => {}
                    Some((x, _)) if x == id => {
                        return Err(format!(
                            "{genre} « {id} » : sa structure a changé, l'état de la partie n'y va plus"
                        ));
                    }
                    Some((x, _)) => return Err(format!("{genre} n° {k} : « {id} » est devenu « {x} »")),
                    None => return Err(format!("{genre} n° {k} : « {id} » n'existe plus")),
                }
            }
        }
        Ok(())
    }

    /// Empreinte de toute la numérotation.
    pub fn empreinte(&self) -> u64 {
        empreinte(&self.0)
    }

    /// Aucun objet : un instantané d'un format qui ne l'emportait pas.
    pub fn est_vide(&self) -> bool {
        self.0.is_empty()
    }

    /// Écrit la numérotation.
    pub fn ecrire(&self, w: &mut Writer) {
        w.varint(self.0.len() as u64);
        for (genre, objets) in &self.0 {
            w.string(genre);
            w.varint(objets.len() as u64);
            for (id, structure) in objets {
                w.string(id);
                w.u64(*structure);
            }
        }
    }

    /// Lit ce qu'écrit [`Numerotation::ecrire`].
    pub fn lire(r: &mut Reader) -> Result<Numerotation> {
        let mut n = Numerotation::default();
        for _ in 0..r.count()? {
            let genre = r.string()?;
            let objets = (0..r.count()?).map(|_| Ok((r.string()?, r.u64()?))).collect::<Result<_>>()?;
            n.0.insert(genre, objets);
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numerotation(objets: &[(&str, u64)]) -> Numerotation {
        let liste = objets.iter().map(|(id, s)| (id.to_string(), *s)).collect();
        Numerotation(BTreeMap::from([("ressource".to_owned(), liste)]))
    }

    #[test]
    fn un_ajout_a_la_fin_se_reprend_le_reste_non() {
        let avant = numerotation(&[("acier", 1), ("bois", 2)]);
        let vers = |objets: &[(&str, u64)]| avant.reprise_dans(&numerotation(objets));
        assert_eq!(vers(&[("acier", 1), ("bois", 2)]), Ok(()));
        assert_eq!(vers(&[("acier", 1), ("bois", 2), ("argile", 3)]), Ok(()));
        assert!(vers(&[("acier", 1), ("argile", 3), ("bois", 2)]).unwrap_err().contains("devenu « argile »"));
        assert!(vers(&[("acier", 1), ("bois", 9)]).unwrap_err().contains("structure"));
        assert!(vers(&[("acier", 1)]).unwrap_err().contains("n'existe plus"));
        assert!(avant.reprise_dans(&Numerotation::default()).is_err(), "un genre disparu");
    }

    #[test]
    fn aller_retour() {
        let n = numerotation(&[("acier", 1), ("bois", u64::MAX)]);
        let mut w = Writer::default();
        n.ecrire(&mut w);
        assert_eq!(Numerotation::lire(&mut Reader::new(&w.buf)), Ok(n));
    }
}
