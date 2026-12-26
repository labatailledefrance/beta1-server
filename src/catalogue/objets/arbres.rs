//! Arbres du catalogue (B-04, G-05) : les essences et ce qui les abat, ce qui pousse sur chaque classe de
//! végétation.

use beta1_common::affichage::saisons::Saison;
use beta1_common::catalogue::{Chute, Essence as Modele, SousEtage as JeunesArbres, TypeEssence};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{borne, teinte};

/// Hauteur d'un arbre au plus (m).
const HAUTEUR_MAX: f64 = 100.0;

/// Essence d'arbre : ses modèles, le souffle qui l'abat, et ses saisons.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Essence {
    /// Modèles d'arbres qui la dessinent ; une seule essence par modèle.
    pub modele: ModeleArbre,
    /// Ce qui l'abat : `[essence.chute]` ; absent : elle plie sans tomber.
    pub chute: Option<ChuteArbre>,
    /// Saisons de ceux de ses arbres dont les feuilles tombent (`[[essence.saisons]]`) ; les autres gardent les leurs.
    /// De l'affichage, hors du hash d'état : un arbre nu cache et brûle comme avant.
    #[serde(default)]
    pub saisons: Vec<SaisonArbre>,
}

/// L'année du feuillage d'un arbre (A-11). Dates en jour/mois (`"10/10"`), celles d'un arbre moyen : chaque arbre a son
/// avance ou son retard. Le 1er août, tous sont en feuilles.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SaisonArbre {
    /// Nom du modèle de l'arbre (`blender/arbres.py` de beta1-assets).
    pub arbre: String,
    /// Ses premières feuilles prennent leur couleur d'automne.
    pub couleur: String,
    /// Elles commencent à tomber.
    pub chute: String,
    /// Il est nu.
    pub nu: String,
    /// Ses bourgeons s'ouvrent.
    pub bourgeons: String,
    /// Il est en feuilles.
    pub feuilles: String,
    /// Couleur d'automne d'une feuille moyenne, `#rrggbb` (sRGB).
    pub teinte: String,
}

/// Modèles d'arbres du jeu ; feuillus et conifères sont des arbres tropicaux en outre-mer.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ModeleArbre {
    /// Chêne, hêtre, frêne, châtaignier, bouleau.
    Feuillu,
    /// Sapin, épicéa, pin.
    Conifere,
    /// Peuplier.
    Peuplier,
    /// Pommier, poirier, olivier.
    Fruitier,
    /// Arbuste de lande ou de haie.
    Buisson,
}

/// Ce qui abat une essence (G-05), et ce qu'elle barre une fois couchée (B-05).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChuteArbre {
    /// Surpressions de crête (psi) d'un souffle qui dure, où tombent 30 % et 90 % des arbres.
    pub seuils: [f64; 2],
    /// Temps de réponse de l'arbre (s) : un souffle qui ne dure pas plus doit être deux fois plus fort.
    #[schemars(range(min = 0.0, max = 10.0))]
    pub reponse: f64,
    /// Part de sa hauteur qui barre le passage, depuis le pied.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub encombrement: f64,
}

/// Peuplement : ce qui pousse sur une classe de végétation de l'occupation du sol, et à quelle densité.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Peuplement {
    /// Classe de végétation (libellé exact de l'occupation, `beta1_common::tile::codes::VEGETATION`).
    pub vegetation: String,
    /// Pas de la grille des grands arbres, en cases de 2 m.
    #[schemars(range(min = 1, max = 50))]
    pub pas: u8,
    /// Probabilité d'un grand arbre à chaque nœud de la grille.
    #[schemars(range(min = 0.001, max = 1.0))]
    pub densite: f64,
    /// Plantés en rangs (verger, peupleraie) ; sinon, par défaut, dispersés.
    #[serde(default)]
    pub rangs: bool,
    /// Jeunes arbres entre les grands : `[peuplement.sous_etage]` ; aucun par défaut.
    pub sous_etage: Option<SousEtage>,
    /// Essences, dont les parts font 1 : `[[peuplement.essences]]`.
    pub essences: Vec<EssencePeuplement>,
}

/// Jeunes arbres d'un peuplement.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SousEtage {
    /// Probabilité d'un jeune arbre par case de 2 m hors de la grille des grands.
    #[schemars(range(min = 0.001, max = 1.0))]
    pub densite: f64,
    /// Hauteur au moins (m).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub hauteur_min: f64,
    /// Hauteur au plus (m).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub hauteur_max: f64,
}

/// Une essence d'un peuplement.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EssencePeuplement {
    /// Identifiant de l'essence.
    pub essence: String,
    /// Part des arbres du peuplement.
    #[schemars(range(min = 0.001, max = 1.0))]
    pub part: f64,
    /// Hauteur au moins des grands arbres (m).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub hauteur_min: f64,
    /// Hauteur au plus (m).
    #[schemars(range(min = 0.1, max = 100.0))]
    pub hauteur_max: f64,
}

/// Des hauteurs (m) dans les bornes, la première au plus la seconde.
fn verifier_hauteurs(champ: &str, [min, max]: [f64; 2], erreurs: &mut Vec<String>) {
    borne(&format!("{champ}hauteur_min"), min, 0.1, HAUTEUR_MAX, erreurs);
    borne(&format!("{champ}hauteur_max"), max, 0.1, HAUTEUR_MAX, erreurs);
    if min > max {
        erreurs.push(format!("{champ}hauteur_min = {min} au-dessus de {champ}hauteur_max = {max}"));
    }
}

impl ChuteArbre {
    fn compiler(&self) -> Chute {
        Chute {
            seuils: self.seuils.map(|x| x as f32),
            reponse: self.reponse as f32,
            encombrement: self.encombrement as f32,
        }
    }
}

/// Rang dans l'année (0 : 1er janvier) d'une date « jour/mois », dans une année ordinaire.
fn jour(date: &str) -> Option<u16> {
    const DUREES: [u16; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let (j, m) = date.split_once('/')?;
    let (j, m) = (j.parse::<u16>().ok()?, m.parse::<usize>().ok()?.checked_sub(1)?);
    let avant: u16 = DUREES.iter().take(m).sum();
    (1..=*DUREES.get(m)?).contains(&j).then(|| avant + j - 1)
}

impl SaisonArbre {
    /// Saison de l'affichage ; `None` : une date ou une teinte illisible, déjà refusée par la vérification.
    pub fn compiler(&self) -> Option<Saison> {
        Some(Saison {
            arbre: self.arbre.clone(),
            couleur: jour(&self.couleur)?,
            chute: jour(&self.chute)?,
            nu: jour(&self.nu)?,
            bourgeons: jour(&self.bourgeons)?,
            feuilles: jour(&self.feuilles)?,
            teinte: teinte(&self.teinte)?,
        })
    }

    fn verifier(&self, erreurs: &mut Vec<String>) {
        match self.compiler() {
            None => erreurs.push(format!(
                "saisons, « {} » : dates en jour/mois (\"10/10\") et teinte en #rrggbb attendues",
                self.arbre
            )),
            Some(s) if !s.valide() => erreurs.push(format!(
                "saisons, « {} » : bourgeons, feuilles, 1er août, couleur, chute puis nu, dans cet ordre",
                self.arbre
            )),
            Some(_) => {}
        }
    }
}

impl Essence {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        for s in &self.saisons {
            s.verifier(erreurs);
        }
        let Some(c) = &self.chute else { return };
        borne("chute.seuils[0]", c.seuils[0], 0.1, 100.0, erreurs);
        borne("chute.seuils[1]", c.seuils[1], 0.1, 100.0, erreurs);
        borne("chute.reponse", c.reponse, 0.0, 10.0, erreurs);
        borne("chute.encombrement", c.encombrement, 0.0, 1.0, erreurs);
        if c.seuils[0] >= c.seuils[1] {
            erreurs.push("chute.seuils : le premier (30 % d'abattus) sous le second (90 %)".to_owned());
        } else if c.compiler().debut() <= 0.0 {
            erreurs.push("chute.seuils : trop écartés, des arbres tomberaient sans souffle".to_owned());
        }
    }

    /// Essence compilée.
    pub fn compiler(&self, id: &str) -> TypeEssence {
        let essence = match self.modele {
            ModeleArbre::Feuillu => Modele::Feuillu,
            ModeleArbre::Conifere => Modele::Conifere,
            ModeleArbre::Peuplier => Modele::Peuplier,
            ModeleArbre::Fruitier => Modele::Fruitier,
            ModeleArbre::Buisson => Modele::Buisson,
        };
        TypeEssence { id: id.to_owned(), essence, chute: self.chute.as_ref().map(ChuteArbre::compiler) }
    }
}

impl SousEtage {
    /// Jeunes arbres compilés.
    pub fn compiler(&self) -> JeunesArbres {
        JeunesArbres { densite: self.densite as f32, hauteurs: [self.hauteur_min, self.hauteur_max].map(|x| x as f32) }
    }
}

impl Peuplement {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("pas", f64::from(self.pas), 1.0, 50.0, erreurs);
        borne("densite", self.densite, 0.001, 1.0, erreurs);
        if let Some(s) = &self.sous_etage {
            borne("sous_etage.densite", s.densite, 0.001, 1.0, erreurs);
            verifier_hauteurs("sous_etage.", [s.hauteur_min, s.hauteur_max], erreurs);
        }
        for (k, e) in self.essences.iter().enumerate() {
            borne(&format!("essences[{k}].part"), e.part, 0.001, 1.0, erreurs);
            verifier_hauteurs(&format!("essences[{k}]."), [e.hauteur_min, e.hauteur_max], erreurs);
            if self.essences[..k].iter().any(|x| x.essence == e.essence) {
                erreurs.push(format!("essences[{k}] : « {} » en double", e.essence));
            }
        }
        let total: f64 = self.essences.iter().map(|e| e.part).sum();
        if (total - 1.0).abs() > 1e-4 {
            erreurs.push(format!("essences : leurs parts font {total}, pas 1"));
        }
        if self.classe().is_none() {
            erreurs.push(format!("vegetation « {} » : aucune classe de végétation de ce nom", self.vegetation));
        }
    }

    /// Classe de végétation (1 à 10) ; aucune si le libellé n'en est pas une.
    pub fn classe(&self) -> Option<u8> {
        super::combustibles::classe_de_vegetation(&self.vegetation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chene() -> SaisonArbre {
        let d = |s: &str| s.to_owned();
        SaisonArbre {
            arbre: d("chene"),
            couleur: d("10/10"),
            chute: d("05/11"),
            nu: d("10/12"),
            bourgeons: d("15/04"),
            feuilles: d("10/05"),
            teinte: d("#956530"),
        }
    }

    #[test]
    fn jours_de_l_annee() {
        assert_eq!([jour("01/01"), jour("1/3"), jour("01/08"), jour("31/12")], [0, 59, 212, 364].map(Some));
        for faux in ["", "10", "0/1", "29/02", "31/04", "1/0", "1/13", "10-10", "a/b"] {
            assert_eq!(jour(faux), None, "{faux}");
        }
    }

    #[test]
    fn saison_compilee_ou_refusee() {
        let s = chene().compiler().unwrap();
        assert_eq!([s.couleur, s.chute, s.nu, s.bourgeons, s.feuilles], [282, 308, 343, 104, 129]);
        assert_eq!(s.teinte, [0x95, 0x65, 0x30]);
        let refus = |s: SaisonArbre| {
            let mut e = Vec::new();
            s.verifier(&mut e);
            e.len()
        };
        assert_eq!(refus(chene()), 0);
        assert_eq!(refus(SaisonArbre { nu: "31/02".into(), ..chene() }), 1);
        assert_eq!(refus(SaisonArbre { teinte: "brun".into(), ..chene() }), 1);
        assert_eq!(refus(SaisonArbre { chute: "09/10".into(), ..chene() }), 1, "elles tombent avant l'automne");
        assert_eq!(refus(SaisonArbre { arbre: "Chêne".into(), ..chene() }), 1);
    }
}
