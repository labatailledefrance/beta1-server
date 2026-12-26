//! Ce que le souffle, l'éclair et le feu font aux bâtiments (B-02, A-06) : l'objet `batiments` du catalogue. Ordres de
//! grandeur, à vérifier, ou hypothèses, à régler en tests de jeu (D-06).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{ClasseBatiment as ClasseCompilee, ReglesBatiments};

use super::borne;

/// Une classe de bâtiments face au souffle, à l'éclair et au feu.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClasseBatiment {
    /// Surpressions de crête (psi) qui soufflent les vitres, puis arrachent le toit et éventrent la façade, puis
    /// l'effondrent.
    pub souffle: [f64; 3],
    /// Fluence (cal/cm²) à laquelle un éclair nucléaire allume, par les fenêtres, la moitié de ceux qu'il peut allumer.
    #[schemars(range(min = 0.1, max = 1000.0))]
    pub fluence: f64,
    /// Part qu'un éclair peut allumer.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub eclair: f64,
    /// Durée moyenne de son feu (min) ; 0 : il ne brûle pas.
    #[schemars(range(min = 0.0, max = 1440.0))]
    pub feu: f64,
    /// Il s'effondre en brûlant ; sinon, il en reste une carcasse.
    pub effondre: bool,
}

/// Règles des bâtiments : ce que leur font le souffle, l'éclair et le feu, selon leur classe. Sans cet objet, rien ne les
/// abîme ni ne les brûle.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Resistance {
    /// Écart type (logarithme) des seuils de souffle d'un bâtiment à l'autre d'une même classe.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub ecart: f64,
    /// Part des bâtiments que le souffle allume en les éventrant (chauffage, gaz, court-circuits).
    #[schemars(range(min = 0.0, max = 1.0))]
    pub eventres: f64,
    /// De même, en les effondrant.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub effondres: f64,
    /// Chance, toutes les 30 s, qu'un bâtiment en feu allume un voisin dont les murs touchent les siens.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub contagion: f64,
    /// Écart des murs (m) sur lequel cette chance est divisée par 2,7.
    #[schemars(range(min = 0.1, max = 100.0))]
    pub ecart_contagion: f64,
    /// Distance des centres (m) au-delà de laquelle un bâtiment n'en allume plus un autre.
    #[schemars(range(min = 0.0, max = 50.0))]
    pub portee_contagion: f64,
    /// Chance, toutes les 30 s, que la végétation ou un objet en feu contre ses murs l'allume.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub vegetation: f64,
    /// Chance qu'une arme incendiaire (bombe, lance-flammes, grenade) allume un bâtiment dont elle atteint les murs.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub incendiaire: f64,
    /// Construction légère : serre, tribune, abri.
    pub leger: ClasseBatiment,
    /// Murs de bois.
    pub bois: ClasseBatiment,
    /// Murs de pierre, de brique ou de parpaing.
    pub maconnerie: ClasseBatiment,
    /// Béton armé, et tout ce qui a 15 m de haut ou plus.
    pub beton: ClasseBatiment,
    /// Bâtiment industriel, agricole ou commercial.
    pub hangar: ClasseBatiment,
    /// Église, château, tour, phare.
    pub massif: ClasseBatiment,
    /// Fort, blockhaus, casemate.
    pub ouvrage: ClasseBatiment,
}

impl ClasseBatiment {
    fn verifier(&self, nom: &str, erreurs: &mut Vec<String>) {
        for s in self.souffle {
            borne(&format!("{nom}.souffle"), s, 0.1, 1000.0, erreurs);
        }
        if !self.souffle.is_sorted_by(|a, b| a < b) {
            erreurs.push(format!("{nom}.souffle : seuils croissants (vitres, façade éventrée, effondrement)"));
        }
        borne(&format!("{nom}.fluence"), self.fluence, 0.1, 1000.0, erreurs);
        borne(&format!("{nom}.eclair"), self.eclair, 0.0, 1.0, erreurs);
        borne(&format!("{nom}.feu"), self.feu, 0.0, 1440.0, erreurs);
    }

    fn compiler(&self) -> ClasseCompilee {
        ClasseCompilee {
            souffle: self.souffle.map(|x| x as f32),
            fluence: self.fluence as f32,
            eclair: self.eclair as f32,
            feu: self.feu as f32,
            effondre: self.effondre,
        }
    }
}

impl Resistance {
    /// Ses classes, dans l'ordre de [`beta1_common::catalogue::CLASSES_BATIMENTS`].
    fn classes(&self) -> [&ClasseBatiment; 7] {
        [&self.leger, &self.bois, &self.maconnerie, &self.beton, &self.hangar, &self.massif, &self.ouvrage]
    }

    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        let parts = [
            ("ecart", self.ecart),
            ("eventres", self.eventres),
            ("effondres", self.effondres),
            ("contagion", self.contagion),
            ("vegetation", self.vegetation),
            ("incendiaire", self.incendiaire),
        ];
        for (nom, x) in parts {
            borne(nom, x, 0.0, 1.0, erreurs);
        }
        borne("ecart_contagion", self.ecart_contagion, 0.1, 100.0, erreurs);
        borne("portee_contagion", self.portee_contagion, 0.0, 50.0, erreurs);
        for (nom, c) in beta1_common::catalogue::CLASSES_BATIMENTS.iter().zip(self.classes()) {
            c.verifier(nom, erreurs);
        }
    }

    /// Règles compilées.
    pub fn compiler(&self) -> ReglesBatiments {
        ReglesBatiments {
            classes: self.classes().map(ClasseBatiment::compiler),
            ecart: self.ecart as f32,
            eventres: self.eventres as f32,
            effondres: self.effondres as f32,
            contagion: self.contagion as f32,
            ecart_contagion: self.ecart_contagion as f32,
            portee_contagion: self.portee_contagion as f32,
            vegetation: self.vegetation as f32,
            incendiaire: self.incendiaire as f32,
        }
    }
}
