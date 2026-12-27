//! Constructions du catalogue, telles qu'on les écrit (CONSTRUCTIONS.md, B-05) : leur pavé, leurs
//! bâtisseurs et matériaux, ce que certaines ont de plus (emplacement d'avion, hôpital,
//! incinérateur, fosse commune, dépôt, remise en état, fossé ou talus, pont du génie) ; ses installations
//! électriques sont dans [`super::electriques`].

use beta1_common::catalogue::{
    Atelier, Categorie, Electrique, Emplacement, Gabarit, Hopital, IdRegiment, IdRessource, IdUnite, Logement,
    Obstacle, PontDuGenie, Poste, Remise, Solidite, Terrassement, Traitement, TronconDePiste, TypeConstruction,
};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{EauBatie, EclairageBati, GroupeBati, borne, electriques, un, verifier_modele};

/// Catégorie d'une construction (CONSTRUCTIONS.md).
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CategorieConstruction {
    /// Obstacles et défenses.
    Defenses,
    /// Franchissement et circulation.
    Franchissement,
    /// Logistique et soutien.
    Soutien,
}

fn portee_materiaux() -> f64 {
    300.0
}

fn remblai() -> f64 {
    240.0
}

fn demontage() -> f64 {
    0.5
}

fn recuperation() -> f64 {
    0.25
}

fn cout_obstacle() -> u16 {
    40
}

/// Construction (CONSTRUCTIONS.md) : un élément en forme de pavé, posé en chantier, que des
/// bâtisseurs bâtissent avec des matériaux pris au dépôt. Dimensions des éléments réels,
/// à vérifier ; coût et durée : hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Construction {
    /// Catégorie : où le joueur la trouve.
    pub categorie: CategorieConstruction,
    /// Longueur (m), le long de son axe.
    #[schemars(range(min = 0.1, max = 100.0))]
    pub longueur: f64,
    /// Largeur (m), en travers.
    #[schemars(range(min = 0.1, max = 100.0))]
    pub largeur: f64,
    /// Hauteur (m).
    #[schemars(range(min = 0.1, max = 30.0))]
    pub hauteur: f64,
    /// Niveaux au plus : 1, on n'empile rien dessus ; 2, un élément du même type peut s'y poser.
    #[serde(default = "un")]
    #[schemars(range(min = 1, max = 4))]
    pub niveaux: u8,
    /// Matériaux pris au dépôt : quantité par ressource (identifiant d'un objet `ressource`). La terre,
    /// prise sur place, n'en fait pas partie.
    #[serde(default)]
    pub cout: std::collections::BTreeMap<String, f64>,
    /// Types d'unités qui la bâtissent (identifiants d'objets `unite`).
    pub batisseurs: Vec<String>,
    /// Régiments seuls à la bâtir (identifiants d'objets `regiment`) : une voie ferrée n'est réparée que par le
    /// régiment de chemin de fer (G-06). Absent : tous.
    #[serde(default)]
    pub regiments: Vec<String>,
    /// Bâtisseurs présents au moins pour que le travail avance ; au-delà, chacun l'accélère, en
    /// proportion, jusqu'au double de ce minimum.
    #[schemars(range(min = 1))]
    pub batisseurs_min: u16,
    /// Ses éléments ne se portent pas : sans une grue, un engin parmi ses bâtisseurs, elle ne se bâtit ni ne se démonte.
    /// Ses engins sont alors ceux qui savent lever.
    #[serde(default)]
    pub levage: bool,
    /// Durée du travail (min) avec `batisseurs_min` bâtisseurs ; la moitié avec le double.
    #[schemars(range(min = 0.1, max = 10080.0))]
    pub duree: f64,
    /// Travail (s, d'un bâtisseur seul) de chaque mètre cube de terre à mettre sous elle, sur une pente : le chantier
    /// s'allonge d'autant. 240 s par défaut (hypothèse, D-06).
    #[serde(default = "remblai")]
    #[schemars(range(min = 0.0, max = 36000.0))]
    pub remblai: f64,
    /// Distance (m) sous laquelle le chantier prend ses matériaux à un dépôt, ou à un véhicule
    /// logistique à l'arrêt, même hors de son rayon : les bâtisseurs les portent. 300 m par défaut.
    #[serde(default = "portee_materiaux")]
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub portee_materiaux: f64,
    /// Modèle 3D (nom dans `modeles/constructions.p24v` ou `modeles/constructions-projet.p24v`
    /// de beta1-assets) : de l'affichage, hors du hash d'état.
    #[serde(default)]
    pub modele: Option<String>,
    /// Bâtie, elle ne ferme pas le passage et ne coupe pas la vue (filet de camouflage,
    /// emplacement d'avion).
    #[serde(default)]
    pub franchissable: bool,
    /// Fossé ou talus (B-05) : bâti, il change le relief au lieu de se dresser dessus ; `hauteur` est sa profondeur, ou la
    /// hauteur de sa crête. Un seul niveau, jamais franchissable.
    #[serde(default)]
    pub terrassement: Option<TerrassementConstruction>,
    /// Tronçon de piste sommaire (B-07) : bout à bout, ils font une piste ; `longueur` est dans son axe. Un seul niveau,
    /// franchissable.
    #[serde(default)]
    pub piste: Option<PisteBatie>,
    /// Emplacement d'avion : où stationne un avion, rattaché à une piste (bases aériennes).
    #[serde(default)]
    pub emplacement: Option<EmplacementAvion>,
    /// Hôpital de campagne : on y opère les blessés graves (A-18).
    #[serde(default)]
    pub hopital: Option<HopitalCampagne>,
    /// Tente, abri modulaire : des personnes s'y abritent du froid et de la chaleur (A-17).
    #[serde(default)]
    pub logement: Option<LogementBati>,
    /// Atelier de maintenance : on y répare les véhicules (SYSTEMES, véhicules).
    #[serde(default)]
    pub atelier: Option<AtelierBati>,
    /// Tour de guet : des unités à pied s'y postent. Un seul niveau, jamais franchissable.
    #[serde(default)]
    pub poste: Option<PosteBati>,
    /// Incinérateur : on y brûle les corps (A-16) ; un par commune au plus.
    #[serde(default)]
    pub incinerateur: Option<Incinerateur>,
    /// Fosse commune : elle reçoit les corps (A-16), jusqu'à être pleine ; on ne la démonte pas.
    #[serde(default)]
    pub fosse: Option<FosseCommune>,
    /// Dépôt de carburant ou de munitions : bâti, on y décharge et on y puise (D-05).
    #[serde(default)]
    pub depot: Option<DepotBati>,
    /// Groupe électrogène : il alimente les installations qui l'entourent (G-04).
    #[serde(default)]
    pub groupe: Option<GroupeBati>,
    /// Éclairage de périmètre : la nuit, on voit comme de jour ce qu'il éclaire (A-11).
    #[serde(default)]
    pub eclairage: Option<EclairageBati>,
    /// Point de traitement de l'eau : il fait de l'eau potable, rangée dans son dépôt.
    #[serde(default)]
    pub eau: Option<EauBatie>,
    /// Remise en état (B-05) : bâtie, elle comble les cratères dont le centre est sous son
    /// emprise, répare les ponts ou les voies ferrées qu'elle touche, en dégage les gravats ou relève la
    /// mairie en ruine dont elle couvre la porte, puis disparaît ; un seul niveau.
    #[serde(default)]
    pub remise: Option<RemiseConstruction>,
    /// Pont du génie (A-08) : il se pose par-dessus l'eau, et on le franchit (`franchissable`) ; un seul
    /// niveau.
    #[serde(default)]
    pub pont: Option<PontConstruction>,
    /// Barre de vie et démontage ; sans ce bloc, ceux d'un mur de sacs de sable.
    #[serde(default)]
    pub solidite: Option<SoliditeConstruction>,
    /// Ce qu'elle oppose aux zombies (A-05) ; sans ce bloc, elle les arrête.
    #[serde(default)]
    pub obstacle: Option<ObstacleConstruction>,
}

/// Ce qu'un fossé ou un talus a de plus qu'une autre construction (B-05).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TerrassementConstruction {
    /// Creusé ou levé.
    pub sens: SensTerrassement,
    /// Largeur de chacun de ses flancs (m), du sol intact au fond ou à la crête : au plus la moitié de sa
    /// largeur.
    #[schemars(range(min = 0.1, max = 50.0))]
    pub flanc: f64,
}

/// Sens d'un terrassement (B-05).
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SensTerrassement {
    /// Creusé : un fossé.
    Fosse,
    /// Levé : un talus.
    Talus,
}

impl TerrassementConstruction {
    fn compiler(&self) -> Terrassement {
        Terrassement { creuse: self.sens == SensTerrassement::Fosse, flanc: self.flanc as f32 }
    }

    fn verifier(&self, c: &Construction, erreurs: &mut Vec<String>) {
        borne("terrassement.flanc", self.flanc, 0.1, c.largeur / 2.0, erreurs);
        if c.niveaux != 1 || c.franchissable || c.remise.is_some() {
            erreurs.push("terrassement : un seul niveau, ni franchissable ni remise en état".to_owned());
        }
    }
}

/// Ce qu'une construction bâtie oppose aux zombies (A-05), si elle ferme le passage. Hypothèses, à
/// régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ObstacleConstruction {
    /// Coût de son franchissement dans leur chemin, en cases de rue (2 m) : quand le détour est plus
    /// long, ils viennent à elle au lieu de la contourner. 40 par défaut.
    #[serde(default = "cout_obstacle")]
    #[schemars(range(min = 0, max = 1000))]
    pub cout: u16,
    /// Facteur de vitesse d'un zombie qui la traverse (barbelés) ; sans lui, elle l'arrête tant que
    /// le tas de zombies et de corps à son pied est trop bas.
    #[serde(default)]
    #[schemars(range(min = 0.01, max = 1.0))]
    pub traversee: Option<f64>,
    /// Porte (point de contrôle) : elle arrête les zombies, mais les unités et les véhicules la passent, et elle ne
    /// coupe pas la route. Un seul niveau, sans `traversee` ; non par défaut.
    #[serde(default)]
    pub porte: bool,
}

impl ObstacleConstruction {
    fn verifier(&self, c: &Construction, erreurs: &mut Vec<String>) {
        if c.franchissable {
            erreurs.push("obstacle : une construction franchissable n'arrête personne".to_owned());
        }
        if self.cout > 1000 {
            erreurs.push(format!("obstacle.cout = {} : de 0 à 1000", self.cout));
        }
        if let Some(t) = self.traversee {
            borne("obstacle.traversee", t, 0.01, 1.0, erreurs);
        }
        if self.porte && (self.traversee.is_some() || c.niveaux != 1) {
            erreurs.push("obstacle.porte : un seul niveau, et sans traversee".to_owned());
        }
    }
}

/// Barre de vie d'une construction bâtie, et ce que rend son démontage (CONSTRUCTIONS.md).
/// Hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SoliditeConstruction {
    /// Points de sa barre de vie : les zombies en chasse qu'elle arrête lui enlèvent leurs `coups`.
    #[schemars(range(min = 1.0, max = 100000000.0))]
    pub points: f64,
    /// Surpression de crête (psi) qui lui enlève la moitié de sa barre de vie, puis le tout.
    pub seuils: [f64; 2],
    /// Durée du démontage, en part de celle du chantier. La moitié par défaut.
    #[serde(default = "demontage")]
    #[schemars(range(min = 0.01, max = 10.0))]
    pub demontage: f64,
    /// Part de ses matériaux que rend son démontage. Un quart par défaut.
    #[serde(default = "recuperation")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub recuperation: f64,
    /// Temps que le feu met à la détruire, bâtie et intacte (min) ; elle ne brûle pas par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 10000.0))]
    pub feu: f64,
}

impl SoliditeConstruction {
    /// Sans bloc `solidite` : un mur de sacs de sable.
    const DEFAUT: SoliditeConstruction =
        SoliditeConstruction { points: 3600.0, seuils: [5.0, 15.0], demontage: 0.5, recuperation: 0.25, feu: 0.0 };

    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("solidite.points", self.points, 1.0, 100_000_000.0, erreurs);
        let [s1, s2] = self.seuils;
        borne("solidite.seuils[0]", s1, 0.1, 10_000.0, erreurs);
        borne("solidite.seuils[1]", s2, 0.1, 10_000.0, erreurs);
        if s1 >= s2 {
            erreurs.push(format!("solidite.seuils = [{s1}, {s2}] : croissants"));
        }
        borne("solidite.demontage", self.demontage, 0.01, 10.0, erreurs);
        borne("solidite.recuperation", self.recuperation, 0.0, 1.0, erreurs);
        borne("solidite.feu", self.feu, 0.0, 10_000.0, erreurs);
    }

    fn compiler(&self) -> Solidite {
        Solidite {
            points: self.points as f32,
            seuils: self.seuils.map(|s| s as f32),
            demontage: self.demontage as f32,
            recuperation: self.recuperation as f32,
            feu: self.feu as f32,
        }
    }
}

/// Ce que remet en état une construction (B-05).
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RemiseConstruction {
    /// Comblement des cratères.
    Cratere,
    /// Réparation des ponts.
    Pont,
    /// Déblaiement des gravats d'un bâtiment effondré (B-02).
    Gravats,
    /// Reconstruction d'une mairie en ruine, devant sa porte.
    Mairie,
    /// Réparation des voies ferrées, cratères comblés.
    Voie,
    /// Déblaiement des épaves d'une route.
    Epaves,
}

/// Ce qui porte un pont du génie (A-08).
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PontConstruction {
    /// D'un seul tenant, posé sur la terre par ses deux bouts.
    Assaut,
    /// Des modules bout à bout, depuis la berge, sur l'eau douce.
    Flottant,
}

/// Ce qu'un incinérateur a de plus qu'une autre construction (A-16) : bâti, il est aussi un
/// dépôt, où les équipes sanitaires qui lui sont affectées portent les corps de sa commune.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Incinerateur {
    /// Corps brûlés par heure, au plus.
    #[schemars(range(min = 0.1, max = 10000.0))]
    pub debit: f64,
    /// Distance où ses équipes cherchent les corps, dans sa commune (m).
    #[schemars(range(min = 10.0, max = 50000.0))]
    pub portee: f64,
    /// Combustible brûlé par corps : quantité d'une ressource (identifiant d'un objet
    /// `ressource`), prise à son dépôt ; sans elle, il s'arrête. Vide : il brûle sans.
    #[serde(default)]
    pub combustible: std::collections::BTreeMap<String, f64>,
    /// Portée de sa fumée par temps calme, tant qu'il brûle (m) : elle attire les zombies.
    #[schemars(range(min = 0.0, max = 20000.0))]
    pub fumee: f64,
    /// Moral perdu par ses équipes, en multiple de `moral_corps_par_heure` (objet `sante`).
    #[schemars(range(min = 0.0, max = 100.0))]
    pub moral: f64,
}

/// Ce qu'une fosse commune a de plus qu'une autre construction (A-16) : un incinérateur sans feu ni
/// fumée, qui pèse moins sur le moral, mais se remplit.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FosseCommune {
    /// Corps qu'elle reçoit au plus.
    #[schemars(range(min = 1, max = 1000000))]
    pub capacite: u32,
    /// Corps mis en terre par heure, au plus.
    #[schemars(range(min = 0.1, max = 10000.0))]
    pub debit: f64,
    /// Distance où ses équipes cherchent les corps, dans sa commune (m).
    #[schemars(range(min = 10.0, max = 50000.0))]
    pub portee: f64,
    /// Moral perdu par ses équipes, en multiple de `moral_corps_par_heure` (objet `sante`).
    #[schemars(range(min = 0.0, max = 100.0))]
    pub moral: f64,
}

impl Incinerateur {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("incinerateur.debit", self.debit, 0.1, 10000.0, erreurs);
        borne("incinerateur.portee", self.portee, 10.0, 50000.0, erreurs);
        borne("incinerateur.fumee", self.fumee, 0.0, 20000.0, erreurs);
        borne("incinerateur.moral", self.moral, 0.0, 100.0, erreurs);
        if self.combustible.len() > 1 {
            erreurs.push("incinerateur.combustible : une ressource au plus".to_owned());
        }
        for (r, &q) in &self.combustible {
            if !(q > 0.0 && q.is_finite()) {
                erreurs.push(format!("incinerateur.combustible « {r} » = {q} : plus de 0"));
            }
        }
    }

    /// Site compilé, son `combustible` déjà résolu en indice.
    pub fn compiler(&self, combustible: Option<(IdRessource, f32)>) -> Traitement {
        Traitement {
            debit: self.debit as f32,
            portee: self.portee as f32,
            combustible,
            capacite: None,
            fumee: self.fumee as f32,
            moral: self.moral as f32,
        }
    }
}

impl FosseCommune {
    fn verifier(&self, erreurs: &mut Vec<String>) {
        if !(1..=1_000_000).contains(&self.capacite) {
            erreurs.push(format!("fosse.capacite = {} hors des bornes [1, 1000000]", self.capacite));
        }
        borne("fosse.debit", self.debit, 0.1, 10000.0, erreurs);
        borne("fosse.portee", self.portee, 10.0, 50000.0, erreurs);
        borne("fosse.moral", self.moral, 0.0, 100.0, erreurs);
    }

    /// Site compilé.
    pub fn compiler(&self) -> Traitement {
        Traitement {
            debit: self.debit as f32,
            portee: self.portee as f32,
            combustible: None,
            capacite: Some(self.capacite),
            fumee: 0.0,
            moral: self.moral as f32,
        }
    }
}

/// Ce qu'un dépôt de carburant ou de munitions a de plus qu'une autre construction (D-05) :
/// bâti, il ouvre un dépôt vide, sans limite de capacité, qui reste une fois vidé.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DepotBati {
    /// Rayon où l'on y puise et où l'on y décharge, depuis son centre (m).
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub rayon: f64,
}

/// Ce qu'un hôpital de campagne a de plus qu'une autre construction (A-18).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HopitalCampagne {
    /// Blessés opérés à la fois, au plus.
    #[schemars(range(min = 1, max = 1000))]
    pub lits: u16,
    /// Rayon où il prend les blessés (m).
    #[schemars(range(min = 1.0, max = 1000.0))]
    pub rayon: f64,
}

/// Ce qu'une tente ou un abri modulaire a de plus qu'une autre construction (A-17) : ceux qui se
/// tiennent autour, à l'arrêt, sont comptés dedans.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LogementBati {
    /// Personnes abritées à la fois, au plus.
    #[schemars(range(min = 1, max = 1000))]
    pub places: u16,
    /// Rayon où elle les prend, depuis son centre (m).
    #[schemars(range(min = 1.0, max = 100.0))]
    pub rayon: f64,
}

/// Atelier d'une construction, ou d'un type de lieu (SYSTEMES, véhicules) : les véhicules endommagés qui se tiennent
/// autour, à l'arrêt, y sont réparés avec les pièces d'un dépôt, à moins de `portee_materiaux` de la construction, ou de
/// `rayon` du lieu.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AtelierBati {
    /// Véhicules réparés à la fois, au plus.
    #[schemars(range(min = 1, max = 1000))]
    pub postes: u16,
    /// Rayon où il les prend, depuis son centre (m).
    #[schemars(range(min = 1.0, max = 1000.0))]
    pub rayon: f64,
}

impl AtelierBati {
    /// Contrôle l'atelier d'une construction ou d'un type de lieu.
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        if !(1..=1000).contains(&self.postes) {
            erreurs.push(format!("atelier.postes = {} : de 1 à 1000", self.postes));
        }
        borne("atelier.rayon", self.rayon, 1.0, 1000.0, erreurs);
    }

    /// Atelier compilé.
    pub fn compiler(&self) -> Atelier {
        Atelier { postes: self.postes, rayon: self.rayon as f32 }
    }
}

/// Ce qu'une tour de guet a de plus qu'une autre construction : on y monte, on y voit et on y tire
/// par-dessus ce qui est moins haut, et les zombies n'y mordent personne tant qu'elle tient.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PosteBati {
    /// Personnes à la fois, au plus.
    #[schemars(range(min = 1, max = 100))]
    pub places: u16,
    /// Hauteur de sa plateforme (m), au plus la sienne.
    #[schemars(range(min = 0.1, max = 30.0))]
    pub hauteur: f64,
}

/// Ce qu'un tronçon de piste sommaire a de plus qu'une autre construction (B-07).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PisteBatie {
    /// Dénivelé (m) du relief sous son emprise, au plus : au-delà, la pose est refusée.
    #[schemars(range(min = 0.1, max = 20.0))]
    pub denivele: f64,
}

/// Ce qu'un emplacement d'avion a de plus qu'une autre construction.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EmplacementAvion {
    /// Distance à l'axe d'une piste en dur sous laquelle il s'y rattache, à la pose (m) ; sans elle, un
    /// emplacement de gros porteur se rattache à une piste sommaire. Au-delà de toute piste, la pose est refusée.
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub portee: f64,
    /// Gabarit : il accueille les avions de ce gabarit et des plus petits (B-07).
    pub gabarit: GabaritAvion,
}

/// Gabarit d'un avion et d'un emplacement d'avion (B-07), du plus petit au plus grand : un
/// petit avion prend un grand emplacement, pas l'inverse.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GabaritAvion {
    /// Chasseur (Rafale).
    Chasseur,
    /// Gros porteur (A400M).
    GrosPorteur,
}

impl Construction {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        if self.remise.is_some() && self.niveaux != 1 {
            erreurs.push("remise : une remise en état ne s'empile pas (niveaux = 1)".to_owned());
        }
        if self.pont.is_some() && (self.niveaux != 1 || !self.franchissable || self.remise.is_some()) {
            erreurs.push("pont : un seul niveau, franchissable, et pas de remise en état".to_owned());
        }
        borne("longueur", self.longueur, 0.1, 100.0, erreurs);
        borne("largeur", self.largeur, 0.1, 100.0, erreurs);
        borne("hauteur", self.hauteur, 0.1, 30.0, erreurs);
        borne("duree", self.duree, 0.1, 10080.0, erreurs);
        borne("remblai", self.remblai, 0.0, 36000.0, erreurs);
        borne("portee_materiaux", self.portee_materiaux, 0.0, 5000.0, erreurs);
        if let Some(h) = &self.hopital {
            if !(1..=1000).contains(&h.lits) {
                erreurs.push(format!("hopital.lits = {} : de 1 à 1000", h.lits));
            }
            borne("hopital.rayon", h.rayon, 1.0, 1000.0, erreurs);
        }
        if let Some(l) = &self.logement {
            if !(1..=1000).contains(&l.places) {
                erreurs.push(format!("logement.places = {} : de 1 à 1000", l.places));
            }
            borne("logement.rayon", l.rayon, 1.0, 100.0, erreurs);
        }
        if let Some(a) = &self.atelier {
            a.verifier(erreurs);
        }
        if let Some(p) = &self.poste {
            if !(1..=100).contains(&p.places) {
                erreurs.push(format!("poste.places = {} : de 1 à 100", p.places));
            }
            borne("poste.hauteur", p.hauteur, 0.1, self.hauteur, erreurs);
            if self.niveaux != 1 || self.franchissable {
                erreurs.push("poste : un seul niveau, et pas franchissable".to_owned());
            }
        }
        if !(1..=beta1_common::catalogue::MAX_NIVEAUX).contains(&self.niveaux) {
            erreurs.push(format!("niveaux = {} : de 1 à {}", self.niveaux, beta1_common::catalogue::MAX_NIVEAUX));
        }
        for (r, &q) in &self.cout {
            if r.trim().is_empty() {
                erreurs.push("cout : ressource vide".to_owned());
            }
            if !(q > 0.0 && q.is_finite()) {
                erreurs.push(format!("cout « {r} » = {q} : plus de 0"));
            }
        }
        if self.batisseurs.is_empty() {
            erreurs.push("batisseurs vide : au moins un type d'unité".to_owned());
        }
        for (k, b) in self.batisseurs.iter().enumerate() {
            if self.batisseurs[..k].contains(b) {
                erreurs.push(format!("batisseurs : « {b} » deux fois"));
            }
        }
        if self.batisseurs_min == 0 {
            erreurs.push("batisseurs_min = 0 : au moins 1".to_owned());
        }
        if let Some(s) = &self.solidite {
            s.verifier(erreurs);
        }
        if let Some(o) = &self.obstacle {
            o.verifier(self, erreurs);
        }
        if let Some(x) = &self.terrassement {
            x.verifier(self, erreurs);
        }
        if let Some(p) = &self.piste {
            borne("piste.denivele", p.denivele, 0.1, 20.0, erreurs);
            if self.niveaux != 1 || !self.franchissable || self.remise.is_some() {
                erreurs.push("piste : un seul niveau, franchissable, et pas de remise en état".to_owned());
            }
        }
        if let Some(e) = &self.emplacement {
            borne("emplacement.portee", e.portee, 1.0, 5000.0, erreurs);
        }
        if let Some(d) = &self.depot {
            borne("depot.rayon", d.rayon, 1.0, 5000.0, erreurs);
            if self.incinerateur.is_some() || self.fosse.is_some() || self.remise.is_some() {
                erreurs.push(
                    "depot : ni avec incinerateur ou fosse (ils ont déjà le leur), ni avec remise (elle disparaît)"
                        .to_owned(),
                );
            }
        }
        if let Some(i) = &self.incinerateur {
            i.verifier(erreurs);
            if self.fosse.is_some() {
                erreurs.push("incinerateur et fosse : l'un ou l'autre".to_owned());
            }
        }
        if let Some(f) = &self.fosse {
            f.verifier(erreurs);
        }
        electriques::verifier(self, erreurs);
        verifier_modele(&self.modele, erreurs);
    }

    /// Type compilé : `batisseurs` et leurs `regiments`, `cout`, l'incinérateur et l'installation électrique déjà résolus
    /// en indices.
    pub fn compiler(
        &self,
        id: &str,
        (batisseurs, regiments): (Vec<IdUnite>, Vec<IdRegiment>),
        cout: Vec<(IdRessource, f32)>,
        (traitement, electrique): (Option<Traitement>, Option<Electrique>),
    ) -> TypeConstruction {
        TypeConstruction {
            id: id.to_owned(),
            categorie: match self.categorie {
                CategorieConstruction::Defenses => Categorie::Defenses,
                CategorieConstruction::Franchissement => Categorie::Franchissement,
                CategorieConstruction::Soutien => Categorie::Soutien,
            },
            longueur: self.longueur as f32,
            largeur: self.largeur as f32,
            hauteur: self.hauteur as f32,
            niveaux: self.niveaux,
            cout,
            batisseurs,
            regiments,
            batisseurs_min: self.batisseurs_min,
            levage: self.levage,
            duree: (self.duree * 60.0) as f32,
            remblai: self.remblai as f32,
            portee_materiaux: self.portee_materiaux as f32,
            franchissable: self.franchissable,
            terrassement: self.terrassement.as_ref().map(TerrassementConstruction::compiler),
            piste: self.piste.as_ref().map(|p| TronconDePiste { denivele: p.denivele as f32 }),
            emplacement: self.emplacement.as_ref().map(|e| Emplacement {
                portee: e.portee as f32,
                gabarit: match e.gabarit {
                    GabaritAvion::Chasseur => Gabarit::Chasseur,
                    GabaritAvion::GrosPorteur => Gabarit::GrosPorteur,
                },
            }),
            hopital: self.hopital.as_ref().map(|h| Hopital { lits: h.lits, rayon: h.rayon as f32 }),
            logement: self.logement.as_ref().map(|l| Logement { places: l.places, rayon: l.rayon as f32 }),
            atelier: self.atelier.as_ref().map(AtelierBati::compiler),
            poste: self.poste.as_ref().map(|p| Poste { places: p.places, hauteur: p.hauteur as f32 }),
            traitement: traitement.or(self.fosse.as_ref().map(FosseCommune::compiler)),
            remise: self.remise.map(|r| match r {
                RemiseConstruction::Cratere => Remise::Cratere,
                RemiseConstruction::Pont => Remise::Pont,
                RemiseConstruction::Gravats => Remise::Gravats,
                RemiseConstruction::Mairie => Remise::Mairie,
                RemiseConstruction::Voie => Remise::Voie,
                RemiseConstruction::Epaves => Remise::Epaves,
            }),
            pont: self.pont.map(|p| match p {
                PontConstruction::Assaut => PontDuGenie::Assaut,
                PontConstruction::Flottant => PontDuGenie::Flottant,
            }),
            solidite: self.solidite.as_ref().unwrap_or(&SoliditeConstruction::DEFAUT).compiler(),
            obstacle: Obstacle {
                cout: self.obstacle.as_ref().map_or_else(cout_obstacle, |o| o.cout),
                traversee: self.obstacle.as_ref().and_then(|o| o.traversee).map(|t| t as f32),
                porte: self.obstacle.as_ref().is_some_and(|o| o.porte),
            },
            depot: self.depot.as_ref().map(|d| d.rayon as f32),
            electrique,
        }
    }
}
