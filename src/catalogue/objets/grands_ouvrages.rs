//! Grands ouvrages célèbres du catalogue (C-09, B-03) : ponts à haubans, suspendus, levants ou en
//! arc, décrits en données (en mètres) et maillés par le client. De l'affichage, hors du hash
//! d'état ; seule leur charge limite, s'ils en donnent une, est dans l'état.

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::affichage::grands_ouvrages::{self as compile, DIMENSION_MAX, ECART_TRAVEES};

use super::{ZoneProjection, borne, teinte};

/// Plus petite dimension d'une pièce (m).
const MIN: f64 = 0.01;
/// Plus grande dimension d'une pièce ou d'une travée (m).
const MAX: f64 = DIMENSION_MAX as f64 / 100.0;
/// Plus haute altitude (m), et plus basse sous le niveau de la mer.
const ALTITUDE: f64 = 10.0 * MAX;
/// Plus grande coordonnée d'un point de l'axe (m).
const COORDONNEE: f64 = 2.0e7;

/// Grand ouvrage célèbre : ce que les ponts générés ne savent pas montrer. Le long de l'ouvrage,
/// un appui est une limite de travée : 0 au début de l'axe, le dernier à sa fin.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GrandOuvrage {
    /// Ponts de la BD TOPO qu'il habille : leurs piles générées ne sont pas dessinées.
    pub ponts: Vec<u64>,
    /// Zone de projection de l'axe.
    pub zone: ZoneProjection,
    /// Axe, au milieu des chaussées et à leur altitude : [x, y, altitude] (m).
    pub axe: Vec<[f64; 3]>,
    /// Travées dans le sens de l'axe (m) ; leur somme est sa longueur, à 2 % près.
    pub travees: Vec<f64>,
    /// Charge limite (t), quand une source la donne (B-03) ; absente : celle qu'estime la chaîne.
    #[schemars(range(min = 1, max = 1000))]
    pub charge: Option<u16>,
    /// Poutres sous la chaussée, une par partie de l'ouvrage.
    #[serde(default)]
    pub poutres: Vec<PoutreOuvrage>,
    /// Piles, une par partie de l'ouvrage.
    #[serde(default)]
    pub piles: Vec<PileOuvrage>,
    /// Pylônes et tours.
    #[serde(default)]
    pub pylones: Vec<Pylone>,
    /// Câbles porteurs d'un pont suspendu.
    pub suspension: Option<Suspension>,
    /// Arcs sous le tablier.
    #[serde(default)]
    pub arcs: Vec<ArcOuvrage>,
}

/// Poutre sous la chaussée, d'un appui à un autre (m).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PoutreOuvrage {
    /// Appuis de ses bouts.
    pub appuis: [u8; 2],
    /// Largeur.
    pub largeur: f64,
    /// Hauteur, sous la chaussée.
    pub hauteur: f64,
    /// En treillis, sinon pleine.
    #[serde(default)]
    pub treillis: bool,
    /// Teinte `#rrggbb`.
    pub teinte: String,
}

/// Piles d'une partie de l'ouvrage, à chacun de ses appuis qu'aucun pylône ni arc ne remplace :
/// sections [le long de l'axe, en travers] (m).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PileOuvrage {
    /// Premier et dernier appuis de la partie.
    pub appuis: [u8; 2],
    /// Section sous la poutre.
    pub haut: [f64; 2],
    /// Section en bas.
    pub bas: [f64; 2],
    /// Altitude du bas, sous le terrain le plus bas que l'ouvrage franchit, qui la cache.
    pub fond: f64,
    /// Hauteur, sous la poutre, où la pile est dédoublée le long de l'axe ; 0 : pile simple.
    #[serde(default)]
    pub fourche: f64,
    /// Écart à l'axe de deux piles côte à côte ; 0 : une seule, sur l'axe.
    #[serde(default)]
    pub ecart: f64,
    /// En treillis, sinon pleine.
    #[serde(default)]
    pub treillis: bool,
    /// Teinte `#rrggbb`.
    pub teinte: String,
}

/// Pylône, à un ou plusieurs appuis.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pylone {
    /// Appuis où il est posé, croissants.
    pub appuis: Vec<u8>,
    /// Posé sur la pile de l'appui, qui reste ; sinon ses barres descendent au sol.
    #[serde(default)]
    pub sur_pile: bool,
    /// Barres.
    pub barres: Vec<BarrePylone>,
    /// Haubans.
    pub haubans: Option<Haubans>,
}

/// Barre droite d'un pylône, dans le repère de son appui (m) : [le long de l'axe, vers le milieu
/// de l'ouvrage ; en travers, vers la gauche du sens de l'axe ; au-dessus de la chaussée].
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BarrePylone {
    /// Début.
    pub de: [f64; 3],
    /// Fin.
    pub a: [f64; 3],
    /// Sections au début et à la fin : ses dimensions dans les deux directions du repère autres
    /// que celle où elle s'étend le plus.
    pub sections: [[f64; 2]; 2],
    /// Doublée par symétrie : [en travers, le long de l'axe].
    #[serde(default)]
    pub miroir: [bool; 2],
    /// Section ronde, sinon rectangulaire.
    #[serde(default)]
    pub ronde: bool,
    /// Teinte `#rrggbb`.
    pub teinte: String,
}

/// Haubans d'un pylône (m) : un éventail de chaque côté, le long de l'axe.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Haubans {
    /// Nombre par nappe : [côté rive, côté milieu de l'ouvrage].
    pub nombre: [u8; 2],
    /// Distance du pylône au premier ancrage sur le tablier.
    pub premier: f64,
    /// Distance entre deux ancrages : [côté rive, côté milieu].
    pub pas: [f64; 2],
    /// Hauteurs des ancrages sur le pylône, au-dessus de la chaussée : [premier, dernier hauban].
    pub tete: [f64; 2],
    /// Écart des nappes à l'axe : [sur le tablier (0 : une seule nappe, axiale), en tête].
    pub ecart: [f64; 2],
    /// Décalage en travers des ancrages sur le pylône : [premier, dernier hauban].
    #[serde(default)]
    pub decalage: [f64; 2],
    /// Diamètre.
    pub diametre: f64,
    /// Teinte `#rrggbb`.
    pub teinte: String,
}

/// Câbles porteurs d'un pont suspendu et leurs suspentes, une nappe de chaque côté (m).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Suspension {
    /// Appuis des deux pylônes.
    pub pylones: [u8; 2],
    /// Appuis où les câbles rejoignent le tablier, avant et après les pylônes.
    pub ancrages: [u8; 2],
    /// Altitude des câbles en tête des pylônes.
    pub tete: f64,
    /// Hauteur des câbles au milieu de la travée centrale, au-dessus de la chaussée.
    pub milieu: f64,
    /// Écart des câbles à l'axe.
    pub ecart: f64,
    /// Distance entre deux suspentes.
    pub pas: f64,
    /// Diamètres : [du câble, d'une suspente].
    pub diametres: [f64; 2],
    /// Teinte `#rrggbb`.
    pub teinte: String,
}

/// Arc sous le tablier, entre deux appuis (m) ; chaque couple : [aux naissances, à la clé].
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ArcOuvrage {
    /// Appuis de ses naissances ; entre eux, pas de piles.
    pub appuis: [u8; 2],
    /// Altitudes de sa ligne moyenne.
    pub altitudes: [f64; 2],
    /// Épaisseurs.
    pub epaisseurs: [f64; 2],
    /// Largeurs.
    pub largeurs: [f64; 2],
    /// Distance entre deux montants de l'arc au tablier ; 0 : aucun.
    #[serde(default)]
    pub montants: f64,
    /// En treillis, sinon plein.
    #[serde(default)]
    pub treillis: bool,
    /// Teinte `#rrggbb`.
    pub teinte: String,
}

/// Centimètres d'une dimension en mètres.
fn cm(v: f64) -> u32 {
    (v * 100.0).round() as u32
}

/// Centimètres d'une position ou d'une altitude en mètres.
fn signes(v: f64) -> i32 {
    (v * 100.0).round() as i32
}

/// Octets d'une teinte, que [`GrandOuvrage::verifier`] a contrôlée.
fn octets(t: &str) -> [u8; 3] {
    teinte(t).unwrap_or_default()
}

/// Bornes de plusieurs nombres d'un même champ.
fn bornes(champ: &str, v: &[f64], min: f64, max: f64, erreurs: &mut Vec<String>) {
    for x in v {
        borne(champ, *x, min, max, erreurs);
    }
}

impl GrandOuvrage {
    /// Teinte de chaque pièce, avec son champ.
    fn teintes(&self) -> impl Iterator<Item = (&'static str, &String)> {
        let pylones = self.pylones.iter();
        let poutres = self.poutres.iter().map(|p| ("poutres.teinte", &p.teinte));
        poutres
            .chain(self.piles.iter().map(|p| ("piles.teinte", &p.teinte)))
            .chain(pylones.clone().flat_map(|p| &p.barres).map(|b| ("pylones.barres.teinte", &b.teinte)))
            .chain(pylones.filter_map(|p| p.haubans.as_ref()).map(|h| ("pylones.haubans.teinte", &h.teinte)))
            .chain(self.suspension.iter().map(|s| ("suspension.teinte", &s.teinte)))
            .chain(self.arcs.iter().map(|a| ("arcs.teinte", &a.teinte)))
    }

    /// Bornes de chaque nombre, puis cohérence de l'ouvrage entier (celle que le client exige).
    pub fn verifier(&self, erreurs: &mut Vec<String>) {
        let avant = erreurs.len();
        for p in &self.axe {
            bornes("axe", &p[..2], -COORDONNEE, COORDONNEE, erreurs);
            borne("axe", p[2], -ALTITUDE, ALTITUDE, erreurs);
        }
        bornes("travees", &self.travees, MIN, MAX, erreurs);
        borne("charge", self.charge.map_or(1.0, f64::from), 1.0, 1000.0, erreurs);
        for p in &self.poutres {
            bornes("poutres", &[p.largeur, p.hauteur], MIN, MAX, erreurs);
        }
        for p in &self.piles {
            bornes("piles", &[p.haut, p.bas].concat(), MIN, MAX, erreurs);
            borne("piles.fond", p.fond, -ALTITUDE, ALTITUDE, erreurs);
            bornes("piles", &[p.fourche, p.ecart], 0.0, MAX, erreurs);
        }
        for p in &self.pylones {
            for b in &p.barres {
                bornes("pylones.barres", &[b.de, b.a].concat(), -MAX, MAX, erreurs);
                bornes("pylones.barres.sections", b.sections.as_flattened(), MIN, MAX, erreurs);
            }
            if let Some(h) = &p.haubans {
                bornes("pylones.haubans", &[h.premier, h.diametre], MIN, MAX, erreurs);
                bornes("pylones.haubans", &[h.pas, h.tete].concat(), MIN, MAX, erreurs);
                bornes("pylones.haubans.ecart", &h.ecart, 0.0, MAX, erreurs);
                bornes("pylones.haubans.decalage", &h.decalage, -MAX, MAX, erreurs);
            }
        }
        if let Some(s) = &self.suspension {
            borne("suspension.tete", s.tete, -ALTITUDE, ALTITUDE, erreurs);
            bornes("suspension", &[s.milieu, s.ecart, s.pas, s.diametres[0], s.diametres[1]], MIN, MAX, erreurs);
        }
        for a in &self.arcs {
            bornes("arcs.altitudes", &a.altitudes, -ALTITUDE, ALTITUDE, erreurs);
            bornes("arcs", &[a.epaisseurs, a.largeurs].concat(), MIN, MAX, erreurs);
            borne("arcs.montants", a.montants, 0.0, MAX, erreurs);
        }
        for (champ, t) in self.teintes() {
            if teinte(t).is_none() {
                erreurs.push(format!("{champ} : « {t} » n'est pas une couleur #rrggbb"));
            }
        }
        if erreurs.len() > avant {
            return;
        }
        let o = self.compiler("ouvrage");
        let (axe, travees) = (o.longueur() / 100.0, self.travees.iter().sum::<f64>());
        if (travees - axe).abs() > ECART_TRAVEES * axe {
            erreurs.push(format!("travees : {travees:.0} m en tout, pour un axe de {axe:.0} m"));
        } else if !o.valide() {
            erreurs.push(
                "appuis hors de l'ouvrage ou en désordre, pont en double, pylône sans barre, ou arc à l'envers".into(),
            );
        }
    }

    /// Ouvrage de l'affichage, en centimètres.
    pub fn compiler(&self, id: &str) -> compile::GrandOuvrage {
        let mut ponts = self.ponts.clone();
        ponts.sort_unstable();
        compile::GrandOuvrage {
            id: id.to_owned(),
            ponts,
            zone: self.zone.indice(),
            axe: self.axe.iter().map(|p| p.map(signes)).collect(),
            travees: self.travees.iter().map(|&t| cm(t)).collect(),
            poutres: self.poutres.iter().map(PoutreOuvrage::compiler).collect(),
            piles: self.piles.iter().map(PileOuvrage::compiler).collect(),
            pylones: self.pylones.iter().map(Pylone::compiler).collect(),
            suspension: self.suspension.as_ref().map(Suspension::compiler),
            arcs: self.arcs.iter().map(ArcOuvrage::compiler).collect(),
        }
    }
}

impl PoutreOuvrage {
    fn compiler(&self) -> compile::Poutre {
        compile::Poutre {
            appuis: self.appuis,
            largeur: cm(self.largeur),
            hauteur: cm(self.hauteur),
            treillis: self.treillis,
            teinte: octets(&self.teinte),
        }
    }
}

impl PileOuvrage {
    fn compiler(&self) -> compile::Pile {
        compile::Pile {
            appuis: self.appuis,
            haut: self.haut.map(cm),
            bas: self.bas.map(cm),
            fond: signes(self.fond),
            fourche: cm(self.fourche),
            ecart: cm(self.ecart),
            treillis: self.treillis,
            teinte: octets(&self.teinte),
        }
    }
}

impl Pylone {
    fn compiler(&self) -> compile::Pylone {
        compile::Pylone {
            appuis: self.appuis.clone(),
            sur_pile: self.sur_pile,
            barres: self
                .barres
                .iter()
                .map(|b| compile::Barre {
                    de: b.de.map(signes),
                    a: b.a.map(signes),
                    sections: b.sections.map(|s| s.map(cm)),
                    miroir: b.miroir,
                    ronde: b.ronde,
                    teinte: octets(&b.teinte),
                })
                .collect(),
            haubans: self.haubans.as_ref().map(|h| compile::Haubans {
                nombre: h.nombre,
                premier: cm(h.premier),
                pas: h.pas.map(cm),
                tete: h.tete.map(cm),
                ecart: h.ecart.map(cm),
                decalage: h.decalage.map(signes),
                diametre: cm(h.diametre),
                teinte: octets(&h.teinte),
            }),
        }
    }
}

impl Suspension {
    fn compiler(&self) -> compile::Suspension {
        compile::Suspension {
            pylones: self.pylones,
            ancrages: self.ancrages,
            tete: signes(self.tete),
            milieu: cm(self.milieu),
            ecart: cm(self.ecart),
            pas: cm(self.pas),
            diametres: self.diametres.map(cm),
            teinte: octets(&self.teinte),
        }
    }
}

impl ArcOuvrage {
    fn compiler(&self) -> compile::Arc {
        compile::Arc {
            appuis: self.appuis,
            altitudes: self.altitudes.map(signes),
            epaisseurs: self.epaisseurs.map(cm),
            largeurs: self.largeurs.map(cm),
            montants: cm(self.montants),
            treillis: self.treillis,
            teinte: octets(&self.teinte),
        }
    }
}
