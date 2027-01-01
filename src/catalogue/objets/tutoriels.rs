//! Tutoriels du catalogue : des étapes, chacune un texte et un film du jeu que le client joue en boucle. De
//! l'affichage : hors du hash d'état. Leurs textes sont dans leur fichier : ceux des `.ftl` entrent dans ce hash.
//!
//! Le fichier s'écrit en secondes et en pourcentages de l'image ; la compilation nomme ce qu'elle refuse.

use std::fmt::Display;

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::affichage::tutoriels::{
    self as compile, Appui, BULLE_MAX, Bulle, COTES, DUREES, ECART_MIN, ETAPES_MAX, Etape, GESTES, Geste, PLACES,
    SIGNES_MAX, TEXTE_MAX, TITRE_MAX, TOUCHES, rang, texte_valide,
};
use beta1_common::asset::modele_valide;

/// Tutoriel : une suite de courtes étapes filmées dans le jeu. De l'affichage : hors du hash d'état.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Tutoriel {
    /// Chapitre du menu.
    pub chapitre: String,
    /// Place dans le menu, unique ; ceux d'un même chapitre se suivent.
    pub ordre: u16,
    /// Titre.
    pub titre: String,
    /// Étapes, dans l'ordre (8 au plus).
    pub etapes: Vec<EtapeTutoriel>,
}

/// Étape d'un tutoriel : un texte, et le film qui boucle au-dessus.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EtapeTutoriel {
    /// Une ou deux phrases courtes ; `{touche:monter}` y met la touche du joueur.
    pub texte: String,
    /// Film : un asset de genre `film` (`assets.toml`).
    pub film: String,
    /// Durée du film (s, de 2 à 30).
    pub duree: f64,
    /// Ce que fait la souris dans le film.
    #[serde(default)]
    pub gestes: Vec<GesteTutoriel>,
    /// Touches montrées en bas de l'image.
    #[serde(default)]
    pub touches: Vec<AppuiTutoriel>,
    /// Bulles.
    #[serde(default)]
    pub bulles: Vec<BulleTutoriel>,
}

/// Geste de la souris.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GesteTutoriel {
    /// Instant (s).
    pub t: f64,
    /// Place, de gauche à droite (% de l'image).
    pub x: f64,
    /// Place, de haut en bas (% de l'image).
    pub y: f64,
    /// `clic`, `clic-droit`, `double-clic`, `glisser`, `glisser-milieu` ou `molette`.
    pub geste: String,
}

/// Touche qu'on appuie.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AppuiTutoriel {
    /// Action dont le joueur choisit la touche (`monter`), ou `echap`, `entree`, `maj`, `alt`, `ctrl`.
    pub touche: String,
    /// Elle s'enfonce (s).
    pub debut: f64,
    /// Elle se relève (s).
    pub fin: f64,
}

/// Bulle, dont la pointe montre un endroit de l'image.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BulleTutoriel {
    /// Ce qu'elle montre, de gauche à droite (% de l'image).
    pub x: f64,
    /// Ce qu'elle montre, de haut en bas (% de l'image).
    pub y: f64,
    /// Côté : `haut` (par défaut), `bas`, `gauche` ou `droite`.
    pub cote: Option<String>,
    /// Ce qu'elle dit ; `{touche:monter}` y met la touche du joueur.
    pub texte: String,
    /// Elle apparaît (s) ; au départ par défaut.
    pub debut: Option<f64>,
    /// Elle disparaît (s) ; à la fin de la boucle par défaut.
    pub fin: Option<f64>,
}

/// Ce qu'on compile, et où : chaque refus nomme sa place dans le fichier.
struct Atelier<'a> {
    ou: String,
    erreurs: &'a mut Vec<String>,
}

impl Atelier<'_> {
    /// Le même atelier, un cran plus loin dans le fichier.
    fn dans(&mut self, ou: impl Display) -> Atelier<'_> {
        Atelier { ou: format!("{}{ou}", self.ou), erreurs: self.erreurs }
    }

    fn refuser(&mut self, m: impl Display) {
        self.erreurs.push(format!("{}{m}", self.ou));
    }

    /// `v` fois `facteur`, en entier ; refusé hors de [`min`, `max`].
    fn nombre<T: TryFrom<i64> + Default>(&mut self, champ: &str, v: f64, facteur: f64, bornes: [f64; 2]) -> T {
        let [min, max] = bornes;
        if !(min..=max).contains(&v) {
            self.refuser(format_args!("{champ} = {v} hors des bornes [{min}, {max}]"));
            return T::default();
        }
        T::try_from((v * facteur).round() as i64).unwrap_or_default()
    }

    /// Un instant, en centièmes de seconde.
    fn instant(&mut self, champ: &str, t: f64, duree: f64) -> u16 {
        self.nombre(champ, t, 100.0, [0.0, duree.clamp(0.0, 600.0)])
    }

    /// Un point, en millièmes de l'image.
    fn place(&mut self, p: [f64; 2]) -> [i16; 2] {
        p.map(|v| self.nombre("x, y", v, 10.0, PLACES.map(|x| f64::from(x) / 10.0)))
    }

    /// Rang d'un nom dans sa liste.
    fn rang(&mut self, champ: &str, liste: &[&str], nom: &str) -> u8 {
        rang(liste, nom).unwrap_or_else(|| {
            self.refuser(format_args!("{champ} « {nom} » inconnu ; attendu : {}", liste.join(", ")));
            0
        })
    }

    fn texte(&mut self, champ: &str, t: &str, max: usize) -> String {
        if !texte_valide(t, max) {
            self.refuser(format_args!("{champ} « {t} » : de 1 à {max} caractères, sans touche inconnue"));
        }
        t.to_owned()
    }

    /// Un film : le serveur cherche ensuite parmi les assets des mods.
    fn film(&mut self, f: &str) -> String {
        if !modele_valide(f) {
            self.refuser(format_args!("film « {f} » : identifiant invalide"));
        }
        f.to_owned()
    }

    fn au_plus(&mut self, champ: &str, n: usize, max: usize) {
        if n > max {
            self.refuser(format_args!("{champ} : {n}, {max} au plus"));
        }
    }

    /// Des instants croissants, assez espacés pour que rien ne clignote.
    fn espaces(&mut self, champ: &str, instants: impl Iterator<Item = u16>) {
        let v: Vec<u16> = instants.collect();
        if v.windows(2).any(|w| w[1] < w[0].saturating_add(ECART_MIN)) {
            self.refuser(format_args!("{champ} : instants croissants, à {} s au moins", f64::from(ECART_MIN) / 100.0));
        }
    }

    /// Un intervalle de la boucle ; refusé s'il est trop court pour se voir.
    fn intervalle(&mut self, debut: Option<f64>, fin: Option<f64>, duree: f64) -> [u16; 2] {
        let v = [self.instant("debut", debut.unwrap_or(0.0), duree), self.instant("fin", fin.unwrap_or(duree), duree)];
        self.espaces("debut, fin", v.into_iter());
        v
    }
}

impl EtapeTutoriel {
    /// L'étape compilée ; chaque refus va dans l'atelier.
    fn compiler(&self, a: &mut Atelier) -> Etape {
        let duree = self.duree;
        let mut etape = Etape {
            texte: a.texte("texte", &self.texte, TEXTE_MAX),
            film: a.film(&self.film),
            duree: a.nombre("duree", duree, 100.0, DUREES.map(|d| f64::from(d) / 100.0)),
            gestes: Vec::new(),
            touches: Vec::new(),
            bulles: Vec::new(),
        };
        for (k, x) in self.gestes.iter().enumerate() {
            let mut a = a.dans(format_args!("gestes[{}].", k + 1));
            let geste = a.rang("geste", &GESTES, &x.geste);
            etape.gestes.push(Geste { t: a.instant("t", x.t, duree), place: a.place([x.x, x.y]), geste });
        }
        a.espaces("gestes", etape.gestes.iter().map(|g| g.t));
        for (k, x) in self.touches.iter().enumerate() {
            let mut a = a.dans(format_args!("touches[{}].", k + 1));
            let [debut, fin] = a.intervalle(Some(x.debut), Some(x.fin), duree);
            etape.touches.push(Appui { touche: a.rang("touche", &TOUCHES, &x.touche), debut, fin });
        }
        for (k, x) in self.bulles.iter().enumerate() {
            let mut a = a.dans(format_args!("bulles[{}].", k + 1));
            let [debut, fin] = a.intervalle(x.debut, x.fin, duree);
            etape.bulles.push(Bulle {
                place: a.place([x.x, x.y]),
                cote: x.cote.as_ref().map_or(0, |c| a.rang("cote", &COTES, c)),
                debut,
                fin,
                texte: a.texte("texte", &x.texte, BULLE_MAX),
            });
        }
        for (champ, n) in
            [("gestes", self.gestes.len()), ("touches", self.touches.len()), ("bulles", self.bulles.len())]
        {
            a.au_plus(champ, n, SIGNES_MAX);
        }
        etape
    }
}

impl Tutoriel {
    /// Bornes, noms des listes, espacement des gestes.
    pub fn verifier(&self, erreurs: &mut Vec<String>) {
        self.atelier("tutoriel", erreurs);
    }

    /// Tutoriel de l'affichage ; ce que [`Tutoriel::verifier`] refuse y est faux.
    pub fn compiler(&self, id: &str) -> compile::Tutoriel {
        self.atelier(id, &mut Vec::new())
    }

    fn atelier(&self, id: &str, erreurs: &mut Vec<String>) -> compile::Tutoriel {
        let mut a = Atelier { ou: String::new(), erreurs };
        a.au_plus("etapes", self.etapes.len(), ETAPES_MAX);
        if self.etapes.is_empty() {
            a.refuser("etapes : au moins une");
        }
        let etapes = self.etapes.iter().enumerate();
        compile::Tutoriel {
            id: id.to_owned(),
            chapitre: a.texte("chapitre", &self.chapitre, TITRE_MAX),
            ordre: self.ordre,
            titre: a.texte("titre", &self.titre, TITRE_MAX),
            etapes: etapes.map(|(k, e)| e.compiler(&mut a.dans(format_args!("etapes[{}].", k + 1)))).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BON: &str = r#"
chapitre = "Premiers pas"
ordre = 1
titre = "Monter"

[[etapes]]
texte = "Appuyez sur {touche:monter}."
film = "monter-1"
duree = 6
gestes = [{ t = 0.5, x = 10, y = 90, geste = "clic" }, { t = 1, x = 40, y = 50, geste = "clic-droit" }]
touches = [{ touche = "monter", debut = 2, fin = 2.5 }]
bulles = [{ x = 80, y = 50, texte = "Ils montent.", cote = "bas", debut = 3 }, { x = 0, y = 100, texte = "Ici" }]
"#;

    fn erreurs(texte: &str) -> Vec<String> {
        let t: Tutoriel = toml::from_str(texte).unwrap();
        let mut e = Vec::new();
        t.verifier(&mut e);
        e
    }

    #[test]
    fn compile() {
        assert_eq!(erreurs(BON), Vec::<String>::new());
        let t = toml::from_str::<Tutoriel>(BON).unwrap().compiler("monter");
        assert!(t.valide(), "ce que le serveur accepte, le client le lit");
        let e = &t.etapes[0];
        assert_eq!((t.id.as_str(), e.film.as_str(), e.duree), ("monter", "monter-1", 600));
        assert_eq!(e.gestes[1], Geste { t: 100, place: [400, 500], geste: 2 });
        assert_eq!(e.touches[0], Appui { touche: 15, debut: 200, fin: 250 });
        let b = &e.bulles[0];
        assert_eq!((b.place, b.cote, b.debut, b.fin), ([800, 500], 1, 300, 600), "jusqu'à la fin");
        let b = &e.bulles[1];
        assert_eq!((b.place, b.cote, b.debut, b.fin), ([0, 1000], 0, 0, 600), "tout le film");
    }

    #[test]
    fn refus_nommes() {
        for (de, a, attendu) in [
            ("\"monter-1\"", "\"../monter\"", "etapes[1].film « ../monter » : identifiant invalide"),
            ("duree = 6", "duree = 1", "etapes[1].duree = 1 hors des bornes [2, 30]"),
            ("{touche:monter}", "{touche:grimper}", "etapes[1].texte « Appuyez sur {touche:grimper}. »"),
            ("t = 1,", "t = 0.6,", "etapes[1].gestes : instants croissants, à 0.2 s au moins"),
            ("t = 1,", "t = 7,", "etapes[1].gestes[2].t = 7 hors des bornes [0, 6]"),
            ("x = 40", "x = 140", "etapes[1].gestes[2].x, y = 140 hors des bornes [0, 100]"),
            ("\"clic\"", "\"clac\"", "etapes[1].gestes[1].geste « clac » inconnu ; attendu : aucun, clic"),
            ("touche = \"monter\"", "touche = \"i\"", "etapes[1].touches[1].touche « i » inconnu"),
            ("fin = 2.5", "fin = 2.1", "etapes[1].touches[1].debut, fin : instants croissants"),
            ("cote = \"bas\"", "cote = \"dessous\"", "etapes[1].bulles[1].cote « dessous » inconnu"),
            ("titre = \"Monter\"", "titre = \"\"", "titre «  » : de 1 à 44 caractères"),
        ] {
            assert_eq!(BON.matches(de).count(), 1, "{de}");
            let e = erreurs(&BON.replace(de, a));
            assert!(e.iter().any(|m| m.starts_with(attendu)), "« {attendu} » attendu dans {e:?}");
        }
        let sans = BON.split("\n[[etapes]]").next().unwrap();
        assert!(toml::from_str::<Tutoriel>(sans).is_err(), "etapes obligatoire");
    }
}
