//! Marquage des routes (C-09) : les nombres de l'Instruction interministérielle sur la
//! signalisation routière, 7e partie (« Marques sur chaussées »), en mètres, et ceux des
//! ouvrages (profil en long, ponts générés, têtes de tunnel, voies ferrées). Les règles sont
//! dans le client, comme celles des façades ; ces nombres sont de l'affichage, hors du hash
//! d'état.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::affichage::{MARQUAGE_MAX, Marquage as Compile, Ouvrages as OuvragesCompiles};

use super::borne;

/// Plus petit nombre du marquage (m).
const MIN: f64 = 0.001;

/// Marquage des routes : un objet de ce genre au plus ; sans lui, les valeurs de P-28.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Marquage {
    /// Unité u des lignes (m, art. 113-1 C).
    pub unites: Unites,
    /// Modulations des lignes : [trait, vide] (m, art. 113-1 B).
    pub modulations: Modulations,
    /// Largeur de chaussée par nature de route quand la BD TOPO ne la donne pas (m).
    pub largeurs: Largeurs,
    /// Largeur de chaussée minimale, quand la BD TOPO la donne (m).
    pub largeur_min: f64,
    /// Accotement de part et d'autre de la chaussée (m).
    pub accotement: f64,
    /// Pas de ligne axiale sous cette largeur de chaussée (m, art. 114).
    pub axe_min: f64,
    /// Largeur d'une voie, pour compter celles d'une chaussée séparée (m).
    pub voie: f64,
    /// Retrait d'une ligne de rive depuis le bord de la chaussée (m ; le texte ne le fixe pas).
    pub retrait_rive: f64,
    /// Largeur des lignes de STOP, de cédez-le-passage et d'effet des feux (m, art. 117).
    pub transversales: Transversales,
    /// Passage piéton (m, art. 118).
    pub passage: Passage,
    /// Ligne axiale continue en amont d'un STOP ou d'un cédez-le-passage (m, art. 117-4).
    pub amont: f64,
    /// Profil en long, ponts générés, têtes de tunnel et voies ferrées.
    pub ouvrages: OuvragesRoute,
}

/// Profil en long, ponts générés, têtes de tunnel et voies ferrées (m).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OuvragesRoute {
    /// Demi-fenêtre du lissage du profil en long d'une route au sol.
    pub lissage: f64,
    /// Longueur du raccord d'une route au sol à un tablier.
    pub rampe: f64,
    /// Épaisseur d'un tablier.
    pub tablier: f64,
    /// Portée visée entre deux piles.
    pub portee: f64,
    /// Garde-corps.
    pub garde_corps: GardeCorps,
    /// Piles.
    pub pile: Pile,
    /// Têtes de tunnel.
    pub tunnel: TeteTunnel,
    /// Voies ferrées.
    pub rails: Rails,
}

/// Garde-corps d'un pont : hauteur au-dessus du tablier, épaisseur.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GardeCorps {
    pub hauteur: f64,
    pub epaisseur: f64,
}

/// Pile d'un pont : épaisseur le long du pont ; largeur, une part (0 à 1) de celle du tablier,
/// entre deux bornes.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pile {
    pub epaisseur: f64,
    pub part: f64,
    pub largeur_min: f64,
    pub largeur_max: f64,
}

/// Tête de tunnel : hauteur au-dessus de la chaussée, épaisseur le long de la route, débord de
/// part et d'autre de la chaussée, hauteur du linteau.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TeteTunnel {
    pub hauteur: f64,
    pub epaisseur: f64,
    pub debord: f64,
    pub linteau: f64,
}

/// Voies ferrées : largeur du ballast d'une voie seule, entraxe de deux voies.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rails {
    pub ballast: f64,
    pub entraxe: f64,
}

/// Millimètres d'un nombre en mètres (et millièmes d'une part).
fn mm(v: f64) -> u32 {
    (v * 1000.0).round() as u32
}

impl OuvragesRoute {
    /// Bornes : de 1 mm à 100 m, une part d'au plus 1 ; largeurs de pile ordonnées, linteau
    /// pas plus haut que sa tête de tunnel.
    fn verifier(&self, max: f64, erreurs: &mut Vec<String>) {
        let (g, p, t, r) = (&self.garde_corps, &self.pile, &self.tunnel, &self.rails);
        for (nom, v) in [
            ("ouvrages.lissage", self.lissage),
            ("ouvrages.rampe", self.rampe),
            ("ouvrages.tablier", self.tablier),
            ("ouvrages.portee", self.portee),
            ("ouvrages.garde_corps.hauteur", g.hauteur),
            ("ouvrages.garde_corps.epaisseur", g.epaisseur),
            ("ouvrages.pile.epaisseur", p.epaisseur),
            ("ouvrages.pile.largeur_min", p.largeur_min),
            ("ouvrages.pile.largeur_max", p.largeur_max),
            ("ouvrages.tunnel.hauteur", t.hauteur),
            ("ouvrages.tunnel.epaisseur", t.epaisseur),
            ("ouvrages.tunnel.debord", t.debord),
            ("ouvrages.tunnel.linteau", t.linteau),
            ("ouvrages.rails.ballast", r.ballast),
            ("ouvrages.rails.entraxe", r.entraxe),
        ] {
            borne(nom, v, MIN, max, erreurs);
        }
        borne("ouvrages.pile.part", p.part, MIN, 1.0, erreurs);
        if p.largeur_min > p.largeur_max {
            erreurs.push("ouvrages.pile : largeur_min dépasse largeur_max".into());
        }
        if t.linteau > t.hauteur {
            erreurs.push("ouvrages.tunnel : linteau plus haut que la tête".into());
        }
    }

    /// Ouvrages de l'affichage, en millimètres.
    fn compiler(&self) -> OuvragesCompiles {
        let (g, p, t, r) = (&self.garde_corps, &self.pile, &self.tunnel, &self.rails);
        OuvragesCompiles {
            lissage: mm(self.lissage),
            rampe: mm(self.rampe),
            tablier: mm(self.tablier),
            garde_corps: [g.hauteur, g.epaisseur].map(mm),
            portee: mm(self.portee),
            pile: mm(p.epaisseur),
            pile_part: mm(p.part),
            pile_bornes: [p.largeur_min, p.largeur_max].map(mm),
            tunnel: [t.hauteur, t.epaisseur, t.debord, t.linteau].map(mm),
            rails: [r.ballast, r.entraxe].map(mm),
        }
    }
}

/// Unité u par catégorie de route.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Unites {
    /// Autoroutes, chaussées séparées, bretelles.
    pub autoroute: f64,
    /// Routes importantes (importance 1 et 2 de la BD TOPO).
    pub importante: f64,
    /// Autres routes.
    pub autre: f64,
    /// Pistes cyclables.
    pub cyclable: f64,
}

/// Modulations (trait, vide).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Modulations {
    pub t1: [f64; 2],
    pub t1p: [f64; 2],
    pub t2: [f64; 2],
    pub t3: [f64; 2],
    pub t3p: [f64; 2],
    pub t4: [f64; 2],
    pub t2p: [f64; 2],
}

/// Largeurs par nature de route, dans l'ordre des natures de la BD TOPO.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Largeurs {
    pub type_autoroutier: f64,
    pub route_a_2_chaussees: f64,
    pub route_a_1_chaussee: f64,
    pub bretelle: f64,
    pub rond_point: f64,
    pub route_empierree: f64,
    pub chemin: f64,
    pub sentier: f64,
    pub escalier: f64,
    pub bac_ou_liaison_maritime: f64,
    pub piste_cyclable: f64,
    pub bac_ou_liaison_fluviale: f64,
}

/// Lignes transversales.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Transversales {
    pub stop: f64,
    pub cedez: f64,
    pub feux: f64,
}

/// Passage piéton : longueur le long de la route, largeur d'une bande, vide entre deux.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Passage {
    pub longueur: f64,
    pub bande: f64,
    pub vide: f64,
}

impl Marquage {
    /// Chaque nombre nommé, dans l'ordre de l'affichage compilé.
    fn nombres(&self) -> Vec<(&'static str, f64)> {
        let (u, m, l, t, p) = (&self.unites, &self.modulations, &self.largeurs, &self.transversales, &self.passage);
        let mut v = vec![
            ("unites.autoroute", u.autoroute),
            ("unites.importante", u.importante),
            ("unites.autre", u.autre),
            ("unites.cyclable", u.cyclable),
        ];
        for (nom, x) in
            [("t1", m.t1), ("t1p", m.t1p), ("t2", m.t2), ("t3", m.t3), ("t3p", m.t3p), ("t4", m.t4), ("t2p", m.t2p)]
        {
            v.extend([(nom, x[0]), (nom, x[1])]);
        }
        v.extend([
            ("largeurs.type_autoroutier", l.type_autoroutier),
            ("largeurs.route_a_2_chaussees", l.route_a_2_chaussees),
            ("largeurs.route_a_1_chaussee", l.route_a_1_chaussee),
            ("largeurs.bretelle", l.bretelle),
            ("largeurs.rond_point", l.rond_point),
            ("largeurs.route_empierree", l.route_empierree),
            ("largeurs.chemin", l.chemin),
            ("largeurs.sentier", l.sentier),
            ("largeurs.escalier", l.escalier),
            ("largeurs.bac_ou_liaison_maritime", l.bac_ou_liaison_maritime),
            ("largeurs.piste_cyclable", l.piste_cyclable),
            ("largeurs.bac_ou_liaison_fluviale", l.bac_ou_liaison_fluviale),
            ("largeur_min", self.largeur_min),
            ("accotement", self.accotement),
            ("axe_min", self.axe_min),
            ("voie", self.voie),
            ("transversales.stop", t.stop),
            ("transversales.cedez", t.cedez),
            ("transversales.feux", t.feux),
            ("passage.longueur", p.longueur),
            ("passage.bande", p.bande),
            ("passage.vide", p.vide),
            ("amont", self.amont),
        ]);
        v
    }

    /// Bornes : de 1 mm à 100 m ; le retrait des rives peut être nul.
    pub fn verifier(&self, erreurs: &mut Vec<String>) {
        let max = f64::from(MARQUAGE_MAX) / 1000.0;
        for (nom, v) in self.nombres() {
            borne(nom, v, MIN, max, erreurs);
        }
        borne("retrait_rive", self.retrait_rive, 0.0, max, erreurs);
        self.ouvrages.verifier(max, erreurs);
    }

    /// Marquage de l'affichage, en millimètres.
    pub fn compiler(&self) -> Compile {
        let n: Vec<u32> = self.nombres().into_iter().map(|(_, v)| mm(v)).collect();
        let tableau = |de: usize| -> [u32; 2] { [n[de], n[de + 1]] };
        Compile {
            unites: [n[0], n[1], n[2], n[3]],
            modulations: [tableau(4), tableau(6), tableau(8), tableau(10), tableau(12), tableau(14), tableau(16)],
            largeurs: std::array::from_fn(|k| n[18 + k]),
            largeur_min: n[30],
            accotement: n[31],
            axe_min: n[32],
            voie: n[33],
            retrait_rive: mm(self.retrait_rive),
            transversales: [n[34], n[35], n[36]],
            passage: [n[37], n[38], n[39]],
            amont: n[40],
            ouvrages: self.ouvrages.compiler(),
        }
    }
}
