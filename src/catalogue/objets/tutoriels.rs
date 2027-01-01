//! Tutoriels du catalogue : des étapes, chacune un texte et une scène animée que le client joue en boucle. De
//! l'affichage : hors du hash d'état. Leurs textes sont dans leur fichier : ceux des `.ftl` entrent dans ce hash.
//!
//! Le fichier s'écrit en secondes et en pourcentages de la scène ; la compilation nomme ce qu'elle refuse.

use std::fmt::Display;

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::affichage::GenreModele;
use beta1_common::affichage::tutoriels::{
    self as compile, ACTEURS_MAX, Acteur, Appui, BULLE_MAX, Bulle, CLES_MAX, COTES, COULEURS, Cle, DESSINS, DUREES,
    ECART_MIN, ECHELLE_MAX, ETAPES_MAX, ETIQUETTE_MAX, Etape, FONDS, FORMES, GESTES, Geste, Image, PLACES,
    ROTATION_MAX, SIGNES_MAX, SYMBOLES, TAILLE_MAX, TEXTE_MAX, TITRE_MAX, TOUCHES, Trait, rang, texte_valide,
};
use beta1_common::identifiant::identifiant_valide;

/// Tutoriel : une suite de courtes étapes animées. De l'affichage : hors du hash d'état.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Tutoriel {
    /// Scénario auquel il appartient (identifiant d'un objet `scenario`).
    pub scenario: String,
    /// Chapitre du menu.
    pub chapitre: String,
    /// Place dans le menu, unique dans son scénario ; ceux d'un même chapitre se suivent.
    pub ordre: u16,
    /// Titre.
    pub titre: String,
    /// Étapes, dans l'ordre (8 au plus).
    pub etapes: Vec<EtapeTutoriel>,
}

/// Étape d'un tutoriel : un texte, et la scène qui boucle au-dessus.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EtapeTutoriel {
    /// Une ou deux phrases courtes ; `{touche:monter}` y met la touche du joueur.
    pub texte: String,
    /// `herbe`, `ville`, `mer`, `cote`, `nuit`, `carte`, `ciel` ou `ecran`.
    pub fond: String,
    /// Durée de la boucle (s, de 2 à 30).
    pub duree: f64,
    /// Acteurs, du plus loin au plus proche.
    #[serde(default)]
    pub acteurs: Vec<ActeurTutoriel>,
    /// Traits, sous les acteurs.
    #[serde(default)]
    pub traits: Vec<TraitTutoriel>,
    /// Trajet du curseur.
    #[serde(default)]
    pub curseur: Vec<GesteTutoriel>,
    /// Touches montrées en bas de la scène.
    #[serde(default)]
    pub touches: Vec<AppuiTutoriel>,
    /// Bulles.
    #[serde(default)]
    pub bulles: Vec<BulleTutoriel>,
}

/// Acteur d'une scène : une image, et son état au départ.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ActeurTutoriel {
    /// Son nom, pour lui attacher une bulle.
    pub nom: Option<String>,
    /// `dessin/arbre`, `symbole/infanterie`, `forme/cadre`, `unite/griffon` (ou `aeronef`, `navire`, `construction`,
    /// `ressource`, `arme` : le modèle d'un objet du catalogue), `icone/<catégorie>/<identifiant>` ; absente : l'étiquette
    /// seule.
    pub image: Option<String>,
    /// Couleur : `papier` (par défaut), `ami`, `zombie`, `alerte`, `doux`, `vegetal`, `eau`, `feu`, `encre`, `cuivre` ou
    /// `jaune`.
    pub couleur: Option<String>,
    /// Étiquette.
    pub etiquette: Option<String>,
    /// Largeur (% de celle de la scène).
    pub taille: f64,
    /// Hauteur (% de celle de la scène) ; absente : celle que donne son image.
    pub hauteur: Option<f64>,
    /// Retourné, gauche et droite échangées.
    #[serde(default)]
    pub miroir: bool,
    /// Place de son milieu, de gauche à droite (% de la scène).
    pub x: f64,
    /// Place de son milieu, de haut en bas (% de la scène).
    pub y: f64,
    /// Rotation (degrés, sens horaire) ; 0 par défaut.
    pub rotation: Option<f64>,
    /// Échelle ; 1 par défaut.
    pub echelle: Option<f64>,
    /// Opacité, de 0 à 1 ; 1 par défaut.
    pub opacite: Option<f64>,
    /// Remplissage d'une barre, de 0 à 1 ; 0 par défaut.
    pub niveau: Option<f64>,
    /// Le même acteur, sans étiquette, à d'autres places : [à droite, en bas] du premier (% de la scène).
    #[serde(default)]
    pub copies: Vec<[f64; 2]>,
    /// Ce qui change au fil du temps.
    #[serde(default)]
    pub cles: Vec<CleTutoriel>,
}

/// Image clé d'un acteur : ce qu'elle ne dit pas reste comme à la précédente.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CleTutoriel {
    /// Instant (s).
    pub t: f64,
    /// Place de son milieu, de gauche à droite (% de la scène).
    pub x: Option<f64>,
    /// Place de son milieu, de haut en bas (% de la scène).
    pub y: Option<f64>,
    /// Rotation (degrés, sens horaire).
    pub rotation: Option<f64>,
    /// Échelle.
    pub echelle: Option<f64>,
    /// Opacité, de 0 à 1.
    pub opacite: Option<f64>,
    /// Remplissage d'une barre, de 0 à 1.
    pub niveau: Option<f64>,
}

/// Trait droit, qui se trace.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TraitTutoriel {
    /// Départ (% de la scène).
    pub de: [f64; 2],
    /// Arrivée (% de la scène).
    pub a: [f64; 2],
    /// Couleur, comme celle d'un acteur ; `papier` par défaut.
    pub couleur: Option<String>,
    /// Une pointe à l'arrivée.
    #[serde(default)]
    pub fleche: bool,
    /// Il commence à se tracer (s) ; au départ par défaut.
    pub debut: Option<f64>,
    /// Il est entier (s) ; dès qu'il commence par défaut.
    pub trace: Option<f64>,
    /// Il disparaît (s) ; à la fin de la boucle par défaut.
    pub fin: Option<f64>,
}

/// Le curseur arrive quelque part.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GesteTutoriel {
    /// Instant (s).
    pub t: f64,
    /// Place, de gauche à droite (% de la scène).
    pub x: f64,
    /// Place, de haut en bas (% de la scène).
    pub y: f64,
    /// Ce qu'il y fait : `clic`, `clic-droit`, `double-clic`, `glisser`, `glisser-milieu` ou `molette` ; absent : rien.
    /// Un glisser tient le bouton jusqu'au geste suivant.
    pub geste: Option<String>,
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

/// Bulle attachée à un acteur.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BulleTutoriel {
    /// Nom de l'acteur.
    pub sur: String,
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

    /// Un point, en millièmes de la scène.
    fn place(&mut self, champ: &str, p: [f64; 2]) -> [i16; 2] {
        p.map(|v| self.nombre(champ, v, 10.0, PLACES.map(|x| f64::from(x) / 10.0)))
    }

    /// Rang d'un nom dans sa liste.
    fn rang(&mut self, champ: &str, liste: &[&str], nom: &str) -> u8 {
        rang(liste, nom).unwrap_or_else(|| {
            self.refuser(format_args!("{champ} « {nom} » inconnu ; attendu : {}", liste.join(", ")));
            0
        })
    }

    fn couleur(&mut self, nom: Option<&String>) -> u8 {
        nom.map_or(0, |c| self.rang("couleur", &COULEURS, c))
    }

    fn texte(&mut self, champ: &str, t: &str, max: usize) -> String {
        if !texte_valide(t, max) {
            self.refuser(format_args!("{champ} « {t} » : de 1 à {max} caractères, sans touche inconnue"));
        }
        t.to_owned()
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

    /// Une image nommée comme dans le fichier.
    fn image(&mut self, nom: Option<&String>) -> Image {
        let Some(nom) = nom else { return Image::Rien };
        let modele = |genre, id: &str| Image::Modele { genre, id: id.to_owned() };
        match nom.split_once('/') {
            Some(("dessin", x)) => Image::Dessin(self.rang("image, dessin", &DESSINS, x)),
            Some(("symbole", x)) => Image::Symbole(self.rang("image, symbole", &SYMBOLES, x)),
            Some(("forme", x)) => Image::Forme(self.rang("image, forme", &FORMES, x)),
            Some(("unite", x)) => modele(GenreModele::Unite, x),
            Some(("aeronef", x)) => modele(GenreModele::Aeronef, x),
            Some(("navire", x)) => modele(GenreModele::Navire, x),
            Some(("construction", x)) => modele(GenreModele::Construction, x),
            Some(("ressource", x)) => modele(GenreModele::Ressource, x),
            Some(("arme", x)) => modele(GenreModele::Arme, x),
            Some(("icone", x))
                if x.split_once('/').is_some_and(|(c, i)| [c, i].into_iter().all(identifiant_valide)) =>
            {
                let (categorie, id) = x.split_once('/').unwrap_or_default();
                Image::Icone { categorie: categorie.to_owned(), id: id.to_owned() }
            }
            _ => {
                self.refuser(format_args!("image « {nom} » : de quelle sorte ? (`dessin/arbre`, `unite/griffon`…)"));
                Image::Rien
            }
        }
    }
}

impl CleTutoriel {
    /// L'état à cette clé, `avant` donnant ce qu'elle ne dit pas.
    fn compiler(&self, avant: &Cle, duree: f64, a: &mut Atelier) -> Cle {
        let place = |a: &mut Atelier, champ, v: Option<f64>, sinon| {
            v.map_or(sinon, |v| a.nombre(champ, v, 10.0, PLACES.map(|x| f64::from(x) / 10.0)))
        };
        let part =
            |a: &mut Atelier, champ, v: Option<f64>, sinon| v.map_or(sinon, |v| a.nombre(champ, v, 100.0, [0.0, 1.0]));
        let tour = f64::from(ROTATION_MAX);
        Cle {
            t: a.instant("t", self.t, duree),
            place: [place(a, "x", self.x, avant.place[0]), place(a, "y", self.y, avant.place[1])],
            rotation: self.rotation.map_or(avant.rotation, |v| a.nombre("rotation", v, 1.0, [-tour, tour])),
            echelle: self
                .echelle
                .map_or(avant.echelle, |v| a.nombre("echelle", v, 100.0, [0.0, f64::from(ECHELLE_MAX) / 100.0])),
            opacite: part(a, "opacite", self.opacite, avant.opacite),
            niveau: part(a, "niveau", self.niveau, avant.niveau),
        }
    }
}

impl ActeurTutoriel {
    /// Ses clés, de son état au départ à la dernière.
    fn cles(&self, duree: f64, a: &mut Atelier) -> Vec<Cle> {
        let neutre = Cle { t: 0, place: [0; 2], rotation: 0, echelle: 100, opacite: 100, niveau: 0 };
        let depart = CleTutoriel {
            t: 0.0,
            x: Some(self.x),
            y: Some(self.y),
            rotation: self.rotation,
            echelle: self.echelle,
            opacite: self.opacite,
            niveau: self.niveau,
        };
        let mut v = vec![depart.compiler(&neutre, duree, a)];
        for (k, c) in self.cles.iter().enumerate() {
            let avant = v[v.len() - 1];
            v.push(c.compiler(&avant, duree, &mut a.dans(format_args!("cles[{}].", k + 1))));
        }
        // Une clé à l'instant 0 remplace l'état au départ.
        if v.len() > 1 && v[1].t == 0 {
            v.remove(0);
        }
        a.au_plus("cles", v.len(), CLES_MAX);
        a.espaces("cles", v.iter().map(|c| c.t));
        v
    }

    /// L'acteur et ses copies.
    fn compiler(&self, duree: f64, a: &mut Atelier) -> Vec<Acteur> {
        let taille = [0.1, f64::from(TAILLE_MAX) / 10.0];
        let premier = Acteur {
            image: a.image(self.image.as_ref()),
            couleur: a.couleur(self.couleur.as_ref()),
            etiquette: self.etiquette.as_ref().map_or_else(String::new, |t| a.texte("etiquette", t, ETIQUETTE_MAX)),
            taille: a.nombre("taille", self.taille, 10.0, taille),
            hauteur: self.hauteur.map_or(0, |h| a.nombre("hauteur", h, 10.0, taille)),
            miroir: self.miroir,
            cles: self.cles(duree, a),
        };
        let mut v = vec![premier];
        for (k, ecart) in self.copies.iter().enumerate() {
            let ecart = a.dans(format_args!("copies[{}] : ", k + 1)).place("écart", *ecart);
            let mut copie = Acteur { etiquette: String::new(), ..v[0].clone() };
            for c in &mut copie.cles {
                c.place = std::array::from_fn(|i| c.place[i].saturating_add(ecart[i]).clamp(PLACES[0], PLACES[1]));
            }
            v.push(copie);
        }
        v
    }
}

impl TraitTutoriel {
    fn compiler(&self, duree: f64, a: &mut Atelier) -> Trait {
        let [debut, fin] = a.intervalle(self.debut, self.fin, duree);
        let trace = self.trace.map_or(debut, |t| a.instant("trace", t, duree));
        if !(debut..=fin).contains(&trace) {
            a.refuser("trace : entre debut et fin");
        }
        if self.de == self.a {
            a.refuser("de et a : le même point");
        }
        let couleur = a.couleur(self.couleur.as_ref());
        Trait { de: a.place("de", self.de), a: a.place("a", self.a), couleur, fleche: self.fleche, debut, trace, fin }
    }
}

impl EtapeTutoriel {
    /// L'étape compilée ; chaque refus va dans l'atelier.
    fn compiler(&self, a: &mut Atelier) -> Etape {
        let duree = self.duree;
        let mut etape = Etape {
            texte: a.texte("texte", &self.texte, TEXTE_MAX),
            fond: a.rang("fond", &FONDS, &self.fond),
            duree: a.nombre("duree", duree, 100.0, DUREES.map(|d| f64::from(d) / 100.0)),
            acteurs: Vec::new(),
            traits: Vec::new(),
            curseur: Vec::new(),
            touches: Vec::new(),
            bulles: Vec::new(),
        };
        // Rang de chaque acteur nommé, copies comprises.
        let mut noms: Vec<(&str, usize)> = Vec::new();
        for (k, x) in self.acteurs.iter().enumerate() {
            let mut a = a.dans(format_args!("acteurs[{}].", k + 1));
            if let Some(nom) = &x.nom {
                if noms.iter().any(|(n, _)| n == nom) {
                    a.refuser(format_args!("nom « {nom} » déjà pris"));
                }
                noms.push((nom, etape.acteurs.len()));
            }
            etape.acteurs.extend(x.compiler(duree, &mut a));
        }
        a.au_plus("acteurs, copies comprises", etape.acteurs.len(), ACTEURS_MAX);
        for (k, x) in self.traits.iter().enumerate() {
            etape.traits.push(x.compiler(duree, &mut a.dans(format_args!("traits[{}].", k + 1))));
        }
        for (k, x) in self.curseur.iter().enumerate() {
            let mut a = a.dans(format_args!("curseur[{}].", k + 1));
            let geste = x.geste.as_ref().map_or(0, |g| a.rang("geste", &GESTES, g));
            etape.curseur.push(Geste { t: a.instant("t", x.t, duree), place: a.place("x, y", [x.x, x.y]), geste });
        }
        a.au_plus("curseur", etape.curseur.len(), CLES_MAX);
        a.espaces("curseur", etape.curseur.iter().map(|g| g.t));
        for (k, x) in self.touches.iter().enumerate() {
            let mut a = a.dans(format_args!("touches[{}].", k + 1));
            let [debut, fin] = a.intervalle(Some(x.debut), Some(x.fin), duree);
            etape.touches.push(Appui { touche: a.rang("touche", &TOUCHES, &x.touche), debut, fin });
        }
        for (k, x) in self.bulles.iter().enumerate() {
            let mut a = a.dans(format_args!("bulles[{}].", k + 1));
            let acteur = noms.iter().find(|(n, _)| *n == x.sur).map(|(_, k)| *k);
            if acteur.is_none() {
                a.refuser(format_args!("sur « {} » : aucun acteur de ce nom", x.sur));
            }
            let [debut, fin] = a.intervalle(x.debut, x.fin, duree);
            etape.bulles.push(Bulle {
                acteur: acteur.and_then(|k| u8::try_from(k).ok()).unwrap_or(0),
                cote: x.cote.as_ref().map_or(0, |c| a.rang("cote", &COTES, c)),
                debut,
                fin,
                texte: a.texte("texte", &x.texte, BULLE_MAX),
            });
        }
        for (champ, n) in
            [("traits", self.traits.len()), ("touches", self.touches.len()), ("bulles", self.bulles.len())]
        {
            a.au_plus(champ, n, SIGNES_MAX);
        }
        etape
    }
}

impl Tutoriel {
    /// Bornes, noms des listes, espacement des clés.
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
            scenario: self.scenario.clone(),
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
scenario = "officiel"
chapitre = "Premiers pas"
ordre = 1
titre = "Monter"

[[etapes]]
texte = "Appuyez sur {touche:monter}."
fond = "herbe"
duree = 6
curseur = [{ t = 0, x = 10, y = 90 }, { t = 1, x = 40, y = 50, geste = "clic" }]
touches = [{ touche = "monter", debut = 2, fin = 2.5 }]
traits = [{ de = [40, 50], a = [80, 50], couleur = "ami", fleche = true, debut = 1, trace = 2 }]
bulles = [{ sur = "vbci", texte = "Ils montent.", cote = "bas", debut = 3 }]
acteurs = [
  { image = "dessin/soldat", taille = 5, x = 40, y = 50, copies = [[5, 0], [-50, -20]], cles = [
    { t = 3, x = 80 },
    { t = 3.5, opacite = 0 },
  ] },
  { nom = "vbci", image = "unite/vbci", couleur = "ami", etiquette = "VBCI", taille = 12.5, x = 80, y = 50, rotation = -10 },
]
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
        assert_eq!((t.id.as_str(), e.duree, e.acteurs.len()), ("monter", 600, 4), "deux copies");
        let soldat = &e.acteurs[0];
        assert_eq!(soldat.cles.iter().map(|c| c.t).collect::<Vec<_>>(), [0, 300, 350]);
        assert_eq!(soldat.cles[2].place, [800, 500], "sa place reste celle d'avant");
        assert_eq!((soldat.cles[1].opacite, soldat.cles[2].opacite), (100, 0));
        assert_eq!(e.acteurs[2].cles[0].place, [-100, 300], "copie décalée");
        assert_eq!(e.acteurs[3].image, Image::Modele { genre: GenreModele::Unite, id: "vbci".into() });
        assert_eq!((e.acteurs[3].taille, e.acteurs[3].cles[0].rotation), (125, -10));
        assert_eq!((e.bulles[0].acteur, e.bulles[0].cote, e.bulles[0].fin), (3, 1, 600), "copies comptées");
        assert_eq!((e.traits[0].trace, e.traits[0].fin, e.curseur[1].geste), (200, 600, 1));
    }

    #[test]
    fn refus_nommes() {
        for (de, a, attendu) in [
            ("\"herbe\"", "\"herb\"", "etapes[1].fond « herb » inconnu ; attendu : herbe, ville"),
            ("duree = 6", "duree = 1", "etapes[1].duree = 1 hors des bornes [2, 30]"),
            ("{touche:monter}", "{touche:grimper}", "etapes[1].texte « Appuyez sur {touche:grimper}. »"),
            ("dessin/soldat", "dessin/soldta", "etapes[1].acteurs[1].image, dessin « soldta » inconnu"),
            ("dessin/soldat", "soldat", "etapes[1].acteurs[1].image « soldat » : de quelle sorte ?"),
            ("t = 3.5", "t = 3.1", "etapes[1].acteurs[1].cles : instants croissants, à 0.2 s au moins"),
            ("t = 3.5", "t = 7", "etapes[1].acteurs[1].cles[2].t = 7 hors des bornes [0, 6]"),
            ("[-50, -20]", "[-50, -200]", "etapes[1].acteurs[1].copies[2] : écart = -200 hors des bornes"),
            ("taille = 5", "taille = 0", "etapes[1].acteurs[1].taille = 0 hors des bornes"),
            ("geste = \"clic\"", "geste = \"clac\"", "etapes[1].curseur[2].geste « clac » inconnu"),
            ("touche = \"monter\"", "touche = \"i\"", "etapes[1].touches[1].touche « i » inconnu"),
            ("fin = 2.5", "fin = 2.1", "etapes[1].touches[1].debut, fin : instants croissants"),
            ("sur = \"vbci\"", "sur = \"vab\"", "etapes[1].bulles[1].sur « vab » : aucun acteur de ce nom"),
            ("trace = 2", "trace = 0.5", "etapes[1].traits[1].trace : entre debut et fin"),
            ("a = [80, 50]", "a = [40, 50]", "etapes[1].traits[1].de et a : le même point"),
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
