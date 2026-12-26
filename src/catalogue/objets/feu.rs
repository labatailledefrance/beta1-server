//! Combattre le feu (A-06) : ce que mouille un jet ou un largage, l'écopage d'un avion, et les règles
//! communes du feu, l'objet `feu` du catalogue. Valeurs publiques approchées ou hypothèses, à régler
//! en tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{
    Ecopage as EcopageCompile, Extinction as ExtinctionCompilee, LargageEau as LargageEauCompile, ReglesFeu,
};

use super::{borne, parametres};

parametres! {
    /// Règles communes du feu : l'eau d'un bâtiment, la tempête de feu (vents qui convergent vers un
    /// incendie dense et étendu), la pente, la fumée, les objets qui prennent feu.
    pub struct Feu {
        /// Eau qui éteint un bâtiment en feu (L par m² d'emprise).
        eau_batiment: [0.1, 1000.0],
        /// Part du sol en feu à partir de laquelle un carré de 250 m compte pour une tempête de feu.
        densite: [0.01, 1.0],
        /// Surface d'un seul tenant, à cette densité, à partir de laquelle la tempête se lève (km²).
        surface: [0.01, 1000.0],
        /// Air aspiré par une surface en feu (1/s) : au bord d'un incendie de rayon R, un vent de sa moitié × R.
        aspiration: [0.0, 1.0],
        /// Vent au plus que crée une tempête de feu (m/s).
        vent_max: [0.0, 100.0],
        /// Effet de la pente : en montée, vitesse × exp(facteur × pente) ; moins vite en descente.
        pente: [0.0, 10.0],
        /// Fumée au sol : surface d'extinction (m²) que donne chaque seconde un mètre carré en feu.
        fumee: [0.0, 10.0],
        /// Chance qu'une construction ou un dépôt qui brûle prenne feu, chaque seconde où des flammes le touchent.
        prise: [0.0, 1.0],
        /// Temps que des flammes mettent à détruire un véhicule intact (min) ; 0 : elles ne lui font rien.
        vehicule: [0.0, 1000.0],
    }
}

/// Eau d'une lance (munition d'une arme) : un coup est un litre, il vise les flammes et mouille son
/// point d'impact.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Extinction {
    /// Rayon mouillé (m) : les flammes s'y éteignent.
    #[schemars(range(min = 0.1, max = 50.0))]
    pub rayon: f64,
    /// Durée pendant laquelle ce qui est mouillé ne prend plus feu (min).
    #[schemars(range(min = 0.0, max = 1440.0))]
    pub duree: f64,
}

/// Largage d'eau ou de retardant (`[bombe.eau]`) : il vole comme une bombe et mouille son point
/// d'impact au lieu d'exploser.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LargageEau {
    /// Rayon mouillé (m) : les flammes s'y éteignent.
    #[schemars(range(min = 0.1, max = 50.0))]
    pub rayon: f64,
    /// Durée pendant laquelle ce qui est mouillé ne prend plus feu (min).
    #[schemars(range(min = 0.0, max = 1440.0))]
    pub duree: f64,
    /// Retardant : il laisse une trace rouge, et ne s'écope pas ; non par défaut.
    #[serde(default)]
    pub retardant: bool,
    /// Eau ou retardant pris au dépôt et versés par un largage (L) ; un avion en porte plusieurs.
    #[schemars(range(min = 1.0, max = 50000.0))]
    pub litres: f64,
    /// Hauteur à laquelle l'avion descend pour larguer (m).
    #[schemars(range(min = 10.0, max = 500.0))]
    pub hauteur: f64,
}

/// Écopage (`[aeronef.ecopage]`) : l'avion refait son plein d'eau en rasant un plan d'eau.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Ecopage {
    /// Longueur d'eau libre, en ligne droite, qu'il lui faut (m).
    #[schemars(range(min = 100.0, max = 4000.0))]
    pub longueur: f64,
    /// Distance au plus entre l'axe arrosé et le plan d'eau (km).
    #[schemars(range(min = 1.0, max = 100.0))]
    pub rayon: f64,
}

/// Ce qui est mouillé : le rayon (m) et la durée (min) du TOML.
fn extinction(rayon: f64, duree: f64, retardant: bool) -> ExtinctionCompilee {
    ExtinctionCompilee { rayon: rayon as f32, duree: (duree * 60.0) as f32, retardant }
}

fn verifier_extinction(champ: &str, rayon: f64, duree: f64, erreurs: &mut Vec<String>) {
    borne(&format!("{champ}.rayon"), rayon, 0.1, 50.0, erreurs);
    borne(&format!("{champ}.duree"), duree, 0.0, 1440.0, erreurs);
}

impl Feu {
    /// Règles compilées.
    pub fn compiler(&self) -> ReglesFeu {
        ReglesFeu {
            eau_batiment: self.eau_batiment as f32,
            densite: self.densite as f32,
            surface: (self.surface * 1.0e6) as f32,
            aspiration: self.aspiration as f32,
            vent_max: self.vent_max as f32,
            pente: self.pente as f32,
            fumee: self.fumee as f32,
            prise: self.prise as f32,
            vehicule: self.vehicule as f32,
        }
    }
}

impl Extinction {
    /// Compilée.
    pub fn compiler(&self) -> ExtinctionCompilee {
        extinction(self.rayon, self.duree, false)
    }

    pub(super) fn verifier(&self, champ: &str, erreurs: &mut Vec<String>) {
        verifier_extinction(champ, self.rayon, self.duree, erreurs);
    }
}

impl LargageEau {
    /// Compilé.
    pub fn compiler(&self) -> LargageEauCompile {
        LargageEauCompile {
            extinction: extinction(self.rayon, self.duree, self.retardant),
            litres: self.litres as f32,
            hauteur: self.hauteur as f32,
        }
    }

    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        verifier_extinction("eau", self.rayon, self.duree, erreurs);
        borne("eau.litres", self.litres, 1.0, 50000.0, erreurs);
        borne("eau.hauteur", self.hauteur, 10.0, 500.0, erreurs);
    }
}

impl Ecopage {
    /// Compilé.
    pub fn compiler(&self) -> EcopageCompile {
        EcopageCompile { longueur: self.longueur as f32, rayon: (self.rayon * 1000.0) as f32 }
    }

    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("ecopage.longueur", self.longueur, 100.0, 4000.0, erreurs);
        borne("ecopage.rayon", self.rayon, 1.0, 100.0, erreurs);
    }
}
