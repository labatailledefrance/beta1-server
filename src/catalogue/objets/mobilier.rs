//! Mobilier et signalisation des rues (G-06, C-09) : un modèle et sa règle par objet, en mètres.
//! Le client les pose d'après les routes des tiles ; ces nombres sont de l'affichage, hors du hash
//! d'état.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::affichage::mobilier::{
    self as aff, ECART_MIN, Element, HAUTEUR_MAX, LONGUEUR_MAX, Lumiere, Place, RECUL_MAX, SIGNAUX,
};

use super::styles::teinte;
use super::{borne, verifier_modele};

/// Un élément au bord des rues : semé le long d'elles (`rue`), ou au bout d'une route (`signal`).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Mobilier {
    /// Nom du modèle dans `modeles/objets-projet.p24v` (beta1-assets).
    pub modele: String,
    /// Côté du modèle tourné vers la rue, ou vers le conducteur (degrés, 0 : son +X, sens direct).
    #[serde(default)]
    pub face: u16,
    /// Du bord de la chaussée au milieu de l'élément (m).
    pub recul: f64,
    /// Part des places prises (%), les autres restant vides.
    #[serde(default = "toutes")]
    pub part: u8,
    /// Semé le long des rues, en agglomération.
    pub rue: Option<RueMobilier>,
    /// Au bout d'une route qui arrive à un carrefour.
    pub signal: Option<SignalMobilier>,
    /// Sa lumière, la nuit, dans une commune qui a le courant (G-04).
    pub lumiere: Option<LumiereMobilier>,
}

/// Semis le long des rues.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RueMobilier {
    /// Écart visé entre deux éléments d'un même côté (m).
    pub ecart: f64,
    /// Pas dans une rue dont la chaussée est plus étroite (m).
    pub largeur_min: f64,
    /// Des deux côtés à partir de cette largeur de chaussée (m) ; d'un seul en deçà.
    pub deux_cotes: f64,
    /// Pas dans une rue de moindre importance (de 1, la plus grande, à 6 : BD TOPO).
    pub importance: u8,
}

/// Signal au bout d'une route.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SignalMobilier {
    /// `feux`, `stop`, `cedez`, `sens_interdit`, `priorite` ou `direction`.
    pub sorte: String,
    /// Distance en amont de la marque qu'il annonce (m).
    #[serde(default)]
    pub avance: f64,
}

/// Lumière d'un élément.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LumiereMobilier {
    /// Hauteur de la lampe au-dessus du sol (m).
    pub hauteur: f64,
    /// De l'élément à la lampe, du côté qu'il tourne vers la rue (m).
    #[serde(default)]
    pub avance: f64,
    /// Rayon du sol qu'elle éclaire (m).
    pub rayon: f64,
    /// Teinte `#rrggbb`.
    pub teinte: String,
}

fn toutes() -> u8 {
    100
}

/// Mètres en millimètres.
fn mm(v: f64) -> u32 {
    (v * 1000.0).round() as u32
}

impl Mobilier {
    /// Bornes, et une règle, une seule.
    pub fn verifier(&self, erreurs: &mut Vec<String>) {
        let m = |v: u32| f64::from(v) / 1000.0;
        verifier_modele(&Some(self.modele.clone()), erreurs);
        borne("face", f64::from(self.face), 0.0, 359.0, erreurs);
        borne("recul", self.recul, 0.0, m(RECUL_MAX), erreurs);
        borne("part", f64::from(self.part), 1.0, 100.0, erreurs);
        if let Some(r) = &self.rue {
            borne("rue.ecart", r.ecart, m(ECART_MIN), m(LONGUEUR_MAX), erreurs);
            borne("rue.largeur_min", r.largeur_min, 0.0, m(LONGUEUR_MAX), erreurs);
            borne("rue.deux_cotes", r.deux_cotes, 0.0, m(LONGUEUR_MAX), erreurs);
            borne("rue.importance", f64::from(r.importance), 1.0, 6.0, erreurs);
        }
        if let Some(s) = &self.signal {
            if aff::signal(&s.sorte).is_none() {
                erreurs.push(format!("signal.sorte = « {} » : une de {}", s.sorte, SIGNAUX.join(", ")));
            }
            borne("signal.avance", s.avance, 0.0, m(LONGUEUR_MAX), erreurs);
        }
        if let Some(l) = &self.lumiere {
            borne("lumiere.hauteur", l.hauteur, 0.0, m(HAUTEUR_MAX), erreurs);
            borne("lumiere.avance", l.avance, 0.0, m(RECUL_MAX), erreurs);
            borne("lumiere.rayon", l.rayon, m(ECART_MIN), m(LONGUEUR_MAX), erreurs);
            if teinte(&l.teinte).is_none() {
                erreurs.push(format!("lumiere.teinte : « {} » n'est pas une couleur #rrggbb", l.teinte));
            }
        }
        if self.rue.is_some() == self.signal.is_some() {
            erreurs.push("une règle, `rue` ou `signal`, et une seule".to_owned());
        }
    }

    /// Élément de l'affichage, en millimètres ; `None` si [`Mobilier::verifier`] le refuse.
    pub fn compiler(&self, id: &str) -> Option<Element> {
        let place = match (&self.rue, &self.signal) {
            (Some(r), None) => Place::Rue {
                ecart: mm(r.ecart),
                largeur_min: mm(r.largeur_min),
                deux_cotes: mm(r.deux_cotes),
                importance: r.importance,
            },
            (None, Some(s)) => Place::Signal { signal: aff::signal(&s.sorte)?, avance: mm(s.avance) },
            _ => return None,
        };
        let lumiere = match &self.lumiere {
            Some(l) => Some(Lumiere {
                hauteur: mm(l.hauteur),
                avance: mm(l.avance),
                rayon: mm(l.rayon),
                couleur: teinte(&l.teinte)?,
            }),
            None => None,
        };
        let (id, modele) = (id.to_owned(), self.modele.clone());
        let e = Element { id, modele, face: self.face, recul: mm(self.recul), part: self.part, place, lumiere };
        e.valide().then_some(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lire(s: &str) -> (Mobilier, Vec<String>) {
        let m: Mobilier = toml::from_str(s).unwrap();
        let mut erreurs = Vec::new();
        m.verifier(&mut erreurs);
        (m, erreurs)
    }

    #[test]
    fn une_regle_et_une_seule() {
        let rue = "[rue]\necart = 28.0\nlargeur_min = 4.0\ndeux_cotes = 9.0\nimportance = 5\n";
        let (m, erreurs) = lire(&format!("modele = \"lampadaire\"\nrecul = 0.6\n{rue}"));
        assert!(erreurs.is_empty(), "{erreurs:?}");
        let e = m.compiler("lampadaire").unwrap();
        assert_eq!((e.recul, e.part, e.face), (600, 100, 0));
        assert_eq!(e.place, Place::Rue { ecart: 28_000, largeur_min: 4_000, deux_cotes: 9_000, importance: 5 });

        let stop = "[signal]\nsorte = \"stop\"\navance = 0.5\n";
        let (m, erreurs) = lire(&format!("modele = \"panneau-stop\"\nrecul = 0.7\n{stop}"));
        assert!(erreurs.is_empty(), "{erreurs:?}");
        assert_eq!(m.compiler("stop").unwrap().place, Place::Signal { signal: aff::STOP, avance: 500 });

        for faux in ["", &format!("{rue}{stop}"), "[signal]\nsorte = \"danger\"\n"] {
            let (m, erreurs) = lire(&format!("modele = \"x\"\nrecul = 0.6\n{faux}"));
            assert_eq!((erreurs.len(), m.compiler("x")), (1, None), "{faux}");
        }
        let lampe = "[lumiere]\nhauteur = 8.0\navance = 1.6\nrayon = 14.0\nteinte = \"#ffd9a0\"\n";
        let (m, erreurs) = lire(&format!("modele = \"lampadaire\"\nrecul = 0.6\n{rue}{lampe}"));
        assert!(erreurs.is_empty(), "{erreurs:?}");
        let attendue = Lumiere { hauteur: 8_000, avance: 1_600, rayon: 14_000, couleur: [255, 217, 160] };
        assert_eq!(m.compiler("lampadaire").unwrap().lumiere, Some(attendue));
        let (m, erreurs) = lire(&format!("modele = \"x\"\nrecul = 0.6\n{rue}{}", lampe.replace('#', "")));
        assert_eq!((erreurs.len(), m.compiler("x")), (1, None));
        // Un modèle mal nommé se dit : sinon l'élément disparaîtrait sans un mot.
        let (m, erreurs) = lire(&format!("modele = \"Panneau STOP\"\nrecul = 0.7\n{stop}"));
        assert_eq!((erreurs.len(), m.compiler("stop")), (1, None));
    }
}
