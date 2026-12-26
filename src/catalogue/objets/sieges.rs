//! Places visibles à bord d'un véhicule ouvert ou d'une embarcation (E-01), en mètres dans le repère du modèle. Le
//! serveur n'en fait rien : de l'affichage, hors du hash d'état ; le client y pose l'équipage et les passagers.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::affichage::sieges::{PLACES_MAX, PORTEE_MAX, POSTURES, Siege as Compile};

use super::{borne, verifier_modele};

/// Une place où l'on voit quelqu'un : `[[unite.sieges]]`, `[[navire.sieges]]`.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Siege {
    /// Celle d'un passager, prise dans l'ordre ; sinon (par défaut) de l'équipage, le conducteur d'abord.
    #[serde(default)]
    pub passager: bool,
    /// `passager` (assis), `volant`, `guidon` (à califourchon) ou `servant` (debout, derrière une arme de bord).
    pub posture: String,
    /// Sur l'assise, aux pieds pour un servant : vers l'avant, vers la gauche, vers le haut du modèle (m).
    pub position: [f64; 3],
    /// Vers où il regarde : degrés depuis l'avant, sens horaire (0 par défaut).
    #[serde(default)]
    #[schemars(range(max = 359))]
    pub cap: u16,
    /// Son personnage (`modeles/<nom>.vat` de beta1-assets), quand on ne sait pas qui l'occupe.
    #[serde(default = "soldat")]
    pub personnage: String,
}

fn soldat() -> String {
    "soldat".to_owned()
}

/// Rang d'une posture dans le protocole.
fn posture(nom: &str) -> Option<u8> {
    POSTURES.iter().position(|p| *p == nom).map(|k| k as u8)
}

/// Vérifie les places d'un type qui prend `passagers` passagers.
pub(super) fn verifier(sieges: &[Siege], passagers: usize, erreurs: &mut Vec<String>) {
    if sieges.len() > PLACES_MAX {
        erreurs.push(format!("{} sieges : {PLACES_MAX} au plus", sieges.len()));
    }
    let assis = sieges.iter().filter(|s| s.passager).count();
    if assis > passagers {
        erreurs.push(format!("sieges : {assis} de passagers, il en prend {passagers}"));
    }
    if !sieges.is_sorted_by_key(|s| s.passager) {
        erreurs.push("sieges : ceux de l'équipage d'abord".to_owned());
    }
    for (k, s) in sieges.iter().enumerate() {
        if posture(&s.posture).is_none() {
            erreurs.push(format!("sieges[{k}].posture = « {} » : une de {}", s.posture, POSTURES.join(", ")));
        }
        let portee = f64::from(PORTEE_MAX) / 100.0;
        for x in s.position {
            borne(&format!("sieges[{k}].position"), x, -portee, portee, erreurs);
        }
        borne(&format!("sieges[{k}].cap"), f64::from(s.cap), 0.0, 359.0, erreurs);
        verifier_modele(&Some(s.personnage.clone()), erreurs);
    }
}

impl Siege {
    /// Place de l'affichage, en centimètres ; `None` : déjà refusée par la vérification.
    pub fn compiler(&self) -> Option<Compile> {
        Some(Compile {
            passager: self.passager,
            posture: posture(&self.posture)?,
            cap: self.cap,
            position: self.position.map(|x| (x * 100.0).round() as i16),
            personnage: self.personnage.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn siege(passager: bool, posture: &str) -> Siege {
        Siege { passager, posture: posture.into(), position: [-0.26, 0.0, 0.81], cap: 90, personnage: soldat() }
    }

    #[test]
    fn en_centimetres() {
        let s = siege(false, "guidon").compiler();
        let voulu =
            Compile { passager: false, posture: 2, cap: 90, position: [-26, 0, 81], personnage: "soldat".into() };
        assert_eq!(s, Some(voulu));
        assert_eq!(siege(false, "couché").compiler(), None);
    }

    #[test]
    fn refus() {
        let erreurs = |s: &[Siege], passagers| {
            let mut e = Vec::new();
            verifier(s, passagers, &mut e);
            e
        };
        assert!(erreurs(&[siege(false, "volant"), siege(true, "passager")], 1).is_empty());
        assert_eq!(erreurs(&[siege(true, "passager")], 0).len(), 1, "un passager de trop");
        assert_eq!(erreurs(&[siege(true, "passager"), siege(false, "volant")], 1).len(), 1, "l'équipage d'abord");
        assert_eq!(erreurs(&[siege(false, "couché")], 0).len(), 1);
        let loin = Siege { position: [0.0, 0.0, 60.0], ..siege(false, "volant") };
        assert_eq!(erreurs(&[loin], 0).len(), 1);
        let faux = Siege { personnage: "../soldat".into(), ..siege(false, "volant") };
        assert_eq!(erreurs(&[faux], 0).len(), 1);
    }
}
