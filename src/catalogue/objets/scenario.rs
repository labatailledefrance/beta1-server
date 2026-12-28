//! Scénario (G-06) : ce qu'il pose au départ, et les ordres qu'il donne.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;

use super::{
    Batiments, LieuPose, MAX_TILES_ACTIVES, PochePosee, Rectangle, Refugies, SitePose, ZoneProjection, borne, poches,
    verifier_rectangles,
};

/// Scénario : ce qui existe au démarrage du monde.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    /// Graine du monde : placement des zombies, hasard de la simulation.
    #[schemars(range(min = 0))]
    pub graine: i64,
    /// Zombies par habitant de 2030 dans les zones peuplées (A-10 : métropole zombifiée).
    #[schemars(range(min = 0.0, max = 10.0))]
    pub densite_zombies: f64,
    /// Type de zombie placé au départ (identifiant d'un objet `zombie`).
    pub type_zombie: String,
    /// Zones de projection où l'on place des zombies (l'outre-mer est humain, A-10).
    pub zones_peuplees: Vec<ZoneProjection>,
    /// Tiles actives au démarrage, en attendant que les unités les activent.
    pub tiles_actives: Vec<Rectangle>,
    /// Tiles sans zombie au départ (FOB Ouessant, G-06), quelle que soit leur population.
    #[serde(default)]
    pub sans_zombie: Vec<Rectangle>,
    /// Groupes ad hoc placés au départ.
    #[serde(default)]
    pub groupes: Vec<Groupe>,
    /// Formations placées au départ (D-01) : un modèle, avec toutes ses subordonnées.
    #[serde(default)]
    pub formations: Vec<FormationPosee>,
    /// Aéronefs posés au départ.
    #[serde(default)]
    pub aeronefs: Vec<AeronefPose>,
    /// Navires au départ, à flot ou à bord d'un autre ; un porteur avant ce qu'il porte.
    #[serde(default)]
    pub navires: Vec<NavirePose>,
    /// Régiment et ordre de départ des groupes navals et des patrouilles d'aéronefs, par leur nom.
    #[serde(default)]
    pub constitues: Vec<ConstituePose>,
    /// Dépôts au départ (sans modèle : un point, un rayon, des stocks).
    #[serde(default)]
    pub depots: Vec<Depot>,
    /// Constructions déjà bâties au départ (G-06), sans coût ni chantier, dans l'ordre :
    /// un élément empilé vient après celui du dessous.
    #[serde(default)]
    pub constructions: Vec<ConstructionPosee>,
    /// Stocks partiels des lieux d'une catégorie de `lieux.bin` (G-06) : un dépôt par lieu.
    #[serde(default)]
    pub stocks_lieux: Vec<StocksLieux>,
    /// SNLE en patrouille (G-05) : invisibles, ils ne font que tirer leurs missiles.
    #[serde(default)]
    pub snle: Vec<SnlePose>,
    /// Réfugiés de l'outre-mer au départ (A-14), par territoire : les colons qu'un navire peut aller chercher.
    #[serde(default)]
    pub refugies: Vec<Refugies>,
    /// Bases avancées montrées sur la carte (C-02).
    #[serde(default)]
    pub fob: Vec<SitePose>,
    /// Poches de survivants (A-10), montrées sur la carte.
    #[serde(default)]
    pub poches: Vec<PochePosee>,
    /// Lieux qu'il ajoute à ceux de la carte (C-02), d'une catégorie de la chaîne ou d'un mod.
    #[serde(default)]
    pub lieux: Vec<LieuPose>,
    /// Ce qu'il change aux bâtiments (B-02) : ceux qu'il pose, ceux qu'il retire, les dégâts de départ.
    #[serde(default)]
    pub batiments: Batiments,
}

/// SNLE en patrouille au départ : invisible, sans besoins logistiques.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SnlePose {
    /// Nom affiché : un nom propre (« Le Triomphant »).
    #[schemars(length(min = 1, max = 64))]
    pub nom: String,
    /// Missile (identifiant d'un objet `bombe` balistique).
    pub missile: String,
    /// Missiles à bord.
    #[schemars(range(min = 0, max = 64))]
    pub nombre: u16,
}

/// Stocks partiels des lieux d'une catégorie (bases et dépôts militaires, dépôts pétroliers,
/// hôpitaux…) : le serveur pose un dépôt sur chaque lieu de la catégorie au démarrage.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StocksLieux {
    /// Catégorie de lieux (`militaire`, `raffineries`, `hopitaux`… ou celle d'un mod), une fois par scénario et par
    /// `lieu`.
    pub categorie: String,
    /// Un seul type de lieu de cette catégorie (identifiant d'un objet `lieu`) ; absent : tous ses lieux, sauf ceux
    /// d'un type qui a ses propres stocks.
    #[serde(default)]
    pub lieu: Option<String>,
    /// Rayon où l'on y puise (m).
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub rayon: f64,
    /// Stock de chaque lieu, par ressource (identifiant d'un objet `ressource`).
    pub stocks: BTreeMap<String, f64>,
}

/// Navire au départ : à flot au point, ou à bord d'un autre navire (`a_bord`), position
/// du porteur alors.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NavirePose {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Type (identifiant d'un objet `navire`).
    #[serde(rename = "type")]
    pub genre: String,
    /// Cap (degrés, 0 = nord, sens horaire) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Nom dans le scénario, unique : les groupes et les embarcations à bord y renvoient.
    #[serde(default)]
    pub nom: Option<String>,
    /// À bord de ce navire (son `nom`), qui le précède : une embarcation sur son radier.
    #[serde(default)]
    pub a_bord: Option<String>,
    /// Nom affiché : un nom propre, sans traduction (« Tonnerre ») ; par défaut, celui du type.
    #[serde(default)]
    #[schemars(length(max = 64))]
    pub nom_affiche: Option<String>,
    /// Stocks en cale (G-06), par ressource : une navette de débarquement les met à terre une
    /// fois les unités du navire débarquées.
    #[serde(default)]
    pub stocks: BTreeMap<String, f64>,
    /// Soute d'aviation, par ressource : le carburant et les munitions des hélicoptères posés
    /// sur son pont d'envol ; les navettes ne la débarquent pas.
    #[serde(default)]
    pub aviation: BTreeMap<String, f64>,
    /// Colons à bord (A-15), dans la limite de ceux que prend son type : ils débarquent par un port repris.
    #[serde(default)]
    pub colons: u16,
    /// Groupe naval : les navires qui portent le même naviguent ensemble, et un ordre se donne à tous ; le premier
    /// du fichier commande.
    #[serde(default)]
    pub groupe: Option<String>,
}

/// Aéronef posé au départ, sur la case libre la plus proche du point.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AeronefPose {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Type (identifiant d'un objet `aeronef`).
    #[serde(rename = "type")]
    pub genre: String,
    /// Cap (degrés, 0 = nord, sens horaire) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Remplissage du réservoir, de 0 à 1 ; plein par défaut.
    #[serde(default = "plein")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub carburant: f64,
    /// Fret à bord au départ, par ressource (identifiant d'un objet `ressource`), dans la
    /// limite de son fret ; aucun par défaut.
    #[serde(default)]
    pub cargaison: BTreeMap<String, f64>,
    /// Chargement d'armement au départ (identifiant d'un de ses `chargements`), armé ; le
    /// premier par défaut.
    #[serde(default)]
    pub chargement: Option<String>,
    /// Posé sur le pont d'envol de ce navire (son `nom`), qui le précède, au premier spot libre ;
    /// sa position est alors celle du navire.
    #[serde(default)]
    pub pont: Option<String>,
    /// Patrouille : les aéronefs qui portent la même reçoivent leurs ordres ensemble ; le premier du fichier commande.
    #[serde(default)]
    pub patrouille: Option<String>,
}

/// Ce qu'est un groupe naval ou une patrouille d'aéronefs, et ce qu'il fait au départ.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConstituePose {
    /// Son nom : le `groupe` de ses navires, ou la `patrouille` de ses aéronefs.
    pub nom: String,
    /// Régiment, ou unité de ce rang (identifiant d'un objet `regiment`) : il le nomme et le range dans l'organigramme.
    #[serde(default)]
    pub regiment: Option<String>,
    /// Ordre du départ, dans la zone de projection de son premier membre.
    #[serde(default)]
    pub ordre: Option<OrdreDepart>,
}

/// Ordre donné au départ (G-06), comme un joueur le donnerait. Les points sont dans la projection de la zone de qui le
/// reçoit.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum OrdreDepart {
    /// Rejoindre ce point.
    Rejoindre(PointOrdre),
    /// Suivre des points de passage.
    Parcourir(ParcoursOrdre),
    /// Patrouiller en cercle : un aéronef, un navire.
    Patrouiller(PatrouilleOrdre),
    /// Bâtir les chantiers qu'on posera autour de ce point.
    Batir(PointOrdre),
    /// Approvisionner les chantiers qu'on posera autour de ce point : un véhicule de fret.
    Approvisionner(PointOrdre),
    /// Monter à la tour de guet la plus proche de ce point.
    Poster(PointOrdre),
    /// Traiter les corps, affecté au site le plus proche de ce point.
    TraiterCorps(PointOrdre),
    /// Navette de fret sans fin, d'un dépôt à un autre.
    Navette(NavetteOrdre),
}

/// Point d'un [`OrdreDepart`].
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PointOrdre {
    /// Abscisse (m vers l'est).
    pub x: f64,
    /// Ordonnée (m vers le nord).
    pub y: f64,
}

/// Points de passage d'un [`OrdreDepart`].
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ParcoursOrdre {
    /// Points, dans l'ordre : de deux à seize.
    pub points: Vec<PointOrdre>,
    /// Revenir au premier et recommencer sans fin ; non par défaut.
    #[serde(default)]
    pub boucle: bool,
}

/// Circuit d'un [`OrdreDepart`].
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PatrouilleOrdre {
    /// Abscisse du centre (m vers l'est).
    pub x: f64,
    /// Ordonnée du centre (m vers le nord).
    pub y: f64,
    /// Rayon du cercle (m).
    #[schemars(range(min = 200, max = 20000))]
    pub rayon: u16,
}

/// Navette d'un [`OrdreDepart`].
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NavetteOrdre {
    /// Où charger : le dépôt le plus proche de ce point.
    pub de: PointOrdre,
    /// Ce qu'on y charge (identifiant d'un objet `ressource`).
    pub ressource: String,
    /// Où décharger : le dépôt le plus proche de ce point.
    pub vers: PointOrdre,
}

fn plein() -> f64 {
    1.0
}

/// Construction déjà bâtie au départ (G-06) : le serveur la refuse au démarrage si son
/// emprise tombe sur une case occupée (bâtiment, eau, autre construction) ou, empilée,
/// sans l'élément du dessous ; il ne la décale jamais.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConstructionPosee {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse du centre de l'emprise dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée du centre de l'emprise (m vers le nord).
    pub y: f64,
    /// Type (identifiant d'un objet `construction`).
    #[serde(rename = "type")]
    pub genre: String,
    /// Cap de son axe (degrés, 0 = nord, sens horaire) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Niveau : 0 au sol (par défaut), 1 sur un élément du même type, au même centre et au même cap.
    #[serde(default)]
    pub niveau: u8,
}

/// Dépôt sans modèle au départ (SYSTEMES, logistique) : un point, un rayon où l'on y puise,
/// des stocks ; un dépôt avec modèle est une construction bâtie au départ (D-05).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Depot {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Rayon où l'on y puise (m).
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub rayon: f64,
    /// Stock par ressource (identifiant d'un objet `ressource`), dans son unité de compte.
    pub stocks: BTreeMap<String, f64>,
}

/// Formation placée au départ (D-01) : un modèle, déployé avec toutes ses subordonnées en
/// dispositif autour de sa position, ou à bord d'un navire.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FormationPosee {
    /// Modèle (identifiant d'un objet `formation`).
    pub formation: String,
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est) : le centre du dispositif.
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Cap (degrés, 0 = nord, sens horaire) : le dispositif tourne avec lui, ses membres le
    /// prennent ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Aucun zombie placé à moins de cette distance au départ (m) ; 50 par défaut.
    #[serde(default = "rayon_degage")]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub rayon_degage: f64,
    /// Régiment (identifiant d'un objet `regiment`), dont les traits s'appliquent à tous ses
    /// membres.
    #[serde(default)]
    pub regiment: Option<String>,
    /// À bord de ce navire au départ (son `nom` dans `navires`).
    #[serde(default)]
    pub a_bord: Option<String>,
    /// Place de chacun des groupes qu'elle pose, en profondeur d'abord ; ceux qui n'y sont pas gardent celle du dispositif.
    #[serde(default)]
    pub places: Vec<PlaceGroupe>,
    /// Ordre du départ.
    #[serde(default)]
    pub ordre: Option<OrdreDepart>,
}

/// Place d'un groupe d'une [`FormationPosee`].
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PlaceGroupe {
    /// Depuis la position de la formation (m vers l'est).
    pub x: f64,
    /// Depuis la position de la formation (m vers le nord).
    pub y: f64,
    /// Cap (degrés, 0 = nord, sens horaire) ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Ordre du départ de ce seul groupe.
    #[serde(default)]
    pub ordre: Option<OrdreDepart>,
}

/// Groupe ad hoc placé au départ (D-01) : le premier membre commande ; une organisation réelle
/// se pose plutôt en formation.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Groupe {
    /// Zone de projection.
    pub zone: ZoneProjection,
    /// Abscisse dans la projection de la zone (m vers l'est).
    pub x: f64,
    /// Ordonnée dans la projection de la zone (m vers le nord).
    pub y: f64,
    /// Types des membres (identifiants d'objets `unite`), dans l'ordre de commandement.
    pub membres: Vec<String>,
    /// Cap du groupe (degrés, 0 = nord, sens horaire) : sa formation tourne avec lui, ses
    /// membres le prennent ; 0 par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 360.0))]
    pub cap: f64,
    /// Aucun zombie placé à moins de cette distance au départ (m) ; 50 par défaut.
    #[serde(default = "rayon_degage")]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub rayon_degage: f64,
    /// Régiment (identifiant d'un objet `regiment`), dont les traits s'appliquent à ses membres.
    #[serde(default)]
    pub regiment: Option<String>,
    /// À bord de ce navire au départ (son `nom` dans `navires`) : sa position est alors
    /// celle du navire.
    #[serde(default)]
    pub a_bord: Option<String>,
    /// Ordre du départ.
    #[serde(default)]
    pub ordre: Option<OrdreDepart>,
}

fn rayon_degage() -> f64 {
    50.0
}

impl Scenario {
    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        if self.graine < 0 {
            erreurs.push(format!("graine = {} négative", self.graine));
        }
        borne("densite_zombies", self.densite_zombies, 0.0, 10.0, erreurs);
        for (nom, liste) in [("tiles_actives", &self.tiles_actives), ("sans_zombie", &self.sans_zombie)] {
            let total = verifier_rectangles(nom, liste, erreurs);
            if total > MAX_TILES_ACTIVES {
                erreurs.push(format!("{nom} : {total} tiles, plus de {MAX_TILES_ACTIVES}"));
            }
        }
        self.groupes.iter().enumerate().for_each(|(k, g)| g.verifier(&format!("groupes[{k}]"), erreurs));
        self.formations.iter().enumerate().for_each(|(k, f)| f.verifier(&format!("formations[{k}]"), erreurs));
        for (k, a) in self.aeronefs.iter().enumerate() {
            let ou = format!("aeronefs[{k}]");
            verifier_pose(&ou, (a.x, a.y), a.cap, erreurs);
            borne(&format!("{ou}.carburant"), a.carburant, 0.0, 1.0, erreurs);
        }
        for (k, c) in self.constructions.iter().enumerate() {
            verifier_pose(&format!("constructions[{k}]"), (c.x, c.y), c.cap, erreurs);
        }
        for (k, d) in self.depots.iter().enumerate() {
            let ou = format!("depots[{k}]");
            verifier_pose(&ou, (d.x, d.y), 0.0, erreurs);
            borne(&format!("{ou}.rayon"), d.rayon, 0.0, 5000.0, erreurs);
            verifier_stocks(&ou, &d.stocks, erreurs);
        }
        for (k, x) in self.stocks_lieux.iter().enumerate() {
            if self.stocks_lieux[..k].iter().any(|y| y.categorie == x.categorie && y.lieu == x.lieu) {
                erreurs.push(format!("stocks_lieux[{k}] : catégorie « {} » deux fois", x.categorie));
            }
            borne(&format!("stocks_lieux[{k}].rayon"), x.rayon, 0.0, 5000.0, erreurs);
            verifier_stocks(&format!("stocks_lieux[{k}]"), &x.stocks, erreurs);
        }
        poches::verifier((&self.fob, &self.poches, &self.lieux), erreurs);
        self.batiments.verifier("batiments.", erreurs);
    }
}

impl Groupe {
    fn verifier(&self, ou: &str, erreurs: &mut Vec<String>) {
        verifier_pose(ou, (self.x, self.y), self.cap, erreurs);
        if self.membres.is_empty() {
            erreurs.push(format!("{ou} : aucun membre"));
        }
        borne(&format!("{ou}.rayon_degage"), self.rayon_degage, 0.0, 1000.0, erreurs);
    }
}

impl FormationPosee {
    fn verifier(&self, ou: &str, erreurs: &mut Vec<String>) {
        verifier_pose(ou, (self.x, self.y), self.cap, erreurs);
        borne(&format!("{ou}.rayon_degage"), self.rayon_degage, 0.0, 1000.0, erreurs);
        for (i, p) in self.places.iter().enumerate() {
            verifier_pose(&format!("{ou}.places[{i}]"), (self.x + p.x, self.y + p.y), p.cap, erreurs);
        }
    }
}

/// Ce que pose le scénario est dans sa zone, et son cap (degrés) dans un tour.
fn verifier_pose(ou: &str, (x, y): (f64, f64), cap: f64, erreurs: &mut Vec<String>) {
    if hors_zone(x, y) {
        erreurs.push(format!("{ou} : position hors de la zone"));
    }
    borne(&format!("{ou}.cap"), cap, 0.0, 360.0, erreurs);
}

/// Un point (m vers l'est, m vers le nord) est hors de la projection d'une zone.
pub(super) fn hors_zone(x: f64, y: f64) -> bool {
    !(0.0..f64::from(beta1_common::geo::ZONE_STRIDE) * 1000.0).contains(&x) || !(-2.0e7..=2.0e7).contains(&y)
}

/// Stocks d'un dépôt : ressources nommées, quantités dans [0, 1e9].
pub(super) fn verifier_stocks(ou: &str, stocks: &BTreeMap<String, f64>, erreurs: &mut Vec<String>) {
    for (ressource, &q) in stocks {
        if ressource.trim().is_empty() {
            erreurs.push(format!("{ou} : ressource sans nom"));
        }
        if !(0.0..=1.0e9).contains(&q) {
            erreurs.push(format!("{ou}.stocks.{ressource} = {q} hors des bornes [0, 1e9]"));
        }
    }
}
